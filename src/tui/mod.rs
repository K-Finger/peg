//! [`Board`] draws the task list, details, activity, and active prompt for `peg board`. [`run`]
//! sends edits to a [`Source`] and reloads the board when its data changes.

mod activity;
mod dependencies;
mod header;
mod prompt;
mod runtime;
pub mod task_details;
pub mod task_list;
pub mod text_area;
pub mod view;
mod widgets;

pub use runtime::run;

use std::collections::HashMap;
use std::fmt::Display;
use std::io;

use ratatui::Frame;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;

use crate::editor::TaskText;
use crate::task::model::{BoardStatus, Priority, TaskStatus};
use activity::Activity;
use prompt::{Answer, Prompt};
use task_details::{Editing, Field, TaskDetail, TaskDetails};
use task_list::TaskList;
use text_area::TextArea;
use view::{ActivityEntry, BoardData};
use widgets::status_label;

/// Width percentage of the tasks panel. The details panel takes the rest.
const TASKS_PERCENT: u16 = 58;
/// Rows the Activity panel takes under the tasks panel, borders included.
const ACTIVITY_HEIGHT: u16 = 7;

/// [`Command`] is a change the user asked for, which [`Source::apply`] makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Create a task titled `title` in Backlog.
    CreateTask { title: String },
    /// Delete the task with key `key`.
    DeleteTask { key: String },
    /// Change one field of the task with key `key`.
    EditTask { key: String, edit: TaskEdit },
    /// Open the text of the task with key `key` in the user's editor. [`run`] handles it,
    /// since the editor takes over the terminal, and sends the result as a
    /// [`TaskEdit::Text`].
    OpenEditor { key: String },
    /// Make the task with key `key` depend on the task with key `depends_on`.
    Link { key: String, depends_on: String },
    /// Stop the task with key `key` depending on the task with key `depends_on`.
    Unlink { key: String, depends_on: String },
}

/// [`TaskEdit`] is the new value of one task field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEdit {
    Title(String),
    Priority(Priority),
    /// A status a person may set: anything but `Active`, which only a claim sets.
    Status(TaskStatus),
    /// Text edited from `started`, which the task must still have, so an edit never
    /// overwrites a change made meanwhile.
    Text {
        started: TaskText,
        edited: TaskText,
    },
}

/// [`Source`] loads the board's data and applies its commands. `cli::board` implements it over
/// the database.
pub trait Source {
    /// Reports source failures and terminal I/O failures from the board loop.
    type Error: From<io::Error> + Display;

    /// Returns the latest data, or `None` when nothing changed since the last call.
    fn reload(&mut self) -> Result<Option<BoardData>, Self::Error>;

    /// Makes the change `command` asks for and returns the key of the task to select once
    /// the next `reload` shows it: one it created or moved to another section, if any.
    fn apply(&mut self, command: Command) -> Result<Option<String>, Self::Error>;
}

/// [`Motion`] is a cursor movement both panels support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Next,
    Previous,
    First,
    Last,
}

impl Motion {
    /// Maps a Vim key, arrow, or Home/End to its motion.
    fn from_key(code: KeyCode) -> Option<Self> {
        match code {
            KeyCode::Char('j') | KeyCode::Down => Some(Self::Next),
            KeyCode::Char('k') | KeyCode::Up => Some(Self::Previous),
            KeyCode::Char('g') | KeyCode::Home => Some(Self::First),
            KeyCode::Char('G') | KeyCode::End => Some(Self::Last),
            _ => None,
        }
    }
}

/// [`Focus`] names a panel: the one that receives navigation keys, or the one under the
/// mouse wheel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tasks,
    Details,
    Activity,
}

/// Keys the details panel shows while editing the description and criteria.
const EDIT_HINT: &str = " Tab: box  Ctrl+S: save  Esc: cancel ";
/// Keys the details panel shows while renaming.
const RENAME_HINT: &str = " Enter: save  Esc: cancel ";

/// [`InPlace`] is text being edited in the details panel, where it is shown.
enum InPlace {
    /// The title of the task with key `key`, which `started` held when renaming began.
    Title {
        key: String,
        started: String,
        title: TextArea,
    },
    Text(TextEdit),
}

impl InPlace {
    /// Returns the key of the task being edited.
    fn key(&self) -> &str {
        match self {
            Self::Title { key, .. } => key,
            Self::Text(edit) => &edit.key,
        }
    }
}

/// [`TextEdit`] is a task's description and criteria being edited in the details panel.
struct TextEdit {
    key: String,
    /// The text when editing began, which the task must still have when saved.
    started: TaskText,
    boxes: [TextArea; 2],
    /// Index in `boxes` of the box taking keys.
    focused: usize,
}

impl TextEdit {
    fn new(key: String, started: TaskText) -> Self {
        let boxes = [&started.description, &started.acceptance_criteria]
            .map(|text| TextArea::new(text.as_deref().unwrap_or_default()));
        Self {
            key,
            started,
            boxes,
            focused: 0,
        }
    }

    /// Returns the text as saving would store it: each box trimmed, and empty as `None`.
    fn edited(&self) -> TaskText {
        let field = |area: &TextArea| {
            let text = area.text().trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        TaskText {
            title: self.started.title.clone(),
            description: field(&self.boxes[0]),
            acceptance_criteria: field(&self.boxes[1]),
        }
    }

    /// Returns whether saving would change anything, ignoring surrounding whitespace.
    fn changed(&self) -> bool {
        [&self.started.description, &self.started.acceptance_criteria]
            .into_iter()
            .zip(&self.boxes)
            .any(|(before, area)| {
                before.as_deref().unwrap_or_default().trim() != area.text().trim()
            })
    }
}

/// [`Link`] is the task whose links are being edited, by picking tasks in the tasks panel.
struct Link {
    key: String,
    /// Whether the picked tasks are the ones this task is blocking, rather than depends on.
    blocking: bool,
    /// The panel focused before editing began, which Esc returns to.
    return_to: Focus,
}

impl Link {
    /// Returns the keys of the tasks on the edited side of `detail`, this task's details.
    fn linked(&self, detail: &TaskDetail) -> Vec<String> {
        let side = if self.blocking {
            &detail.blocking
        } else {
            &detail.dependencies
        };
        side.iter().map(|row| row.key.clone()).collect()
    }

    /// Returns the command adding the link to the task with key `picked`, or removing it
    /// when `linked`.
    fn toggle(&self, picked: String, linked: bool) -> Command {
        let (key, depends_on) = if self.blocking {
            (picked, self.key.clone())
        } else {
            (self.key.clone(), picked)
        };
        if linked {
            Command::Unlink { key, depends_on }
        } else {
            Command::Link { key, depends_on }
        }
    }
}

/// [`Board`] is the whole TUI state.
pub struct Board {
    pub tasks: TaskList,
    details: TaskDetails,
    activity: Activity,
    data: HashMap<String, TaskDetail>,
    focus: Focus,
    /// The first key of a two-key chord such as `za`.
    pending: Option<char>,
    /// The open prompt, which takes every key until submitted or canceled.
    input: Option<Prompt>,
    /// Text being edited in the details panel, which takes every key the prompt does not.
    editing: Option<InPlace>,
    /// The task whose links are being edited, which the details panel keeps showing while
    /// the tasks panel picks the tasks to link.
    link: Option<Link>,
    /// Bounds of each panel from the last draw, which route wheel events. A hidden panel's
    /// bounds are empty.
    panes: Vec<(Focus, Rect)>,
    /// A failure shown under the panels until `clear_error`.
    error: Option<String>,
    quit: bool,
}

impl Board {
    /// Opens the tasks panel with the first available task selected.
    pub fn new(data: Vec<TaskDetail>) -> Self {
        let mut board = Self {
            tasks: TaskList::new(data.iter().map(|d| d.row.clone()).collect()),
            details: TaskDetails::new(),
            activity: Activity::new(),
            data: index_details(data),
            focus: Focus::Tasks,
            pending: None,
            input: None,
            editing: None,
            link: None,
            panes: Vec::new(),
            error: None,
            quit: false,
        };
        board.sync_details();
        board
    }

    /// Swaps in reloaded data, keeping the selection, collapsed sections, and details cursor.
    /// A details cursor on a task row follows that row if the reload moved it.
    pub fn update(&mut self, data: Vec<TaskDetail>) {
        let before = shown_detail(&self.data, &self.tasks, self.link.as_ref());
        self.tasks
            .set_rows(data.iter().map(|d| d.row.clone()).collect());
        let data = index_details(data);
        let after = shown_detail(&data, &self.tasks, self.link.as_ref());
        if let (Some(before), Some(after)) = (before, after)
            && before.row.key == after.row.key
        {
            self.details.reanchor(before, after);
        }
        self.data = data;
        self.sync_details();
    }

    /// Replaces the events the Activity panel lists, oldest first.
    pub fn set_activity(&mut self, entries: Vec<ActivityEntry>) {
        self.activity.set_entries(entries);
    }

    /// Swaps in a reload's tasks, as [`Board::update`] does, and its activity.
    pub fn load(&mut self, data: BoardData) {
        self.update(data.tasks);
        self.set_activity(data.activity);
    }

    /// Selects the task with key `key`, as after creating it. Returns false when no row has it.
    pub fn select(&mut self, key: &str) -> bool {
        let found = self.tasks.select(key);
        self.sync_details();
        found
    }

    /// Shows `message` under the panels until `clear_error`. The board keeps its data.
    pub fn show_error(&mut self, message: String) {
        self.error = Some(message);
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Applies a mouse event and returns the change it asks for, if any. A left click goes to
    /// [`Board::click`]. With the wheel, the panel under the pointer, or the tasks panel when
    /// the pointer is over no panel, scrolls one line without taking focus. The tasks panel
    /// moves its cursor as `j` and `k` do; the details and Activity panels move their view.
    /// While text is edited the wheel moves the text cursor, and an open prompt ignores it.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> Option<Command> {
        let pointer = Position::new(mouse.column, mouse.row);
        let (motion, key) = match mouse.kind {
            MouseEventKind::ScrollDown => (Motion::Next, KeyCode::Down),
            MouseEventKind::ScrollUp => (Motion::Previous, KeyCode::Up),
            MouseEventKind::Down(MouseButton::Left) => return self.click(pointer),
            _ => return None,
        };
        if self.input.is_some() {
            return None;
        }
        if let Some(editing) = &mut self.editing {
            let text = match editing {
                InPlace::Title { title, .. } => title,
                InPlace::Text(edit) => &mut edit.boxes[edit.focused],
            };
            text.handle_key(KeyEvent::from(key));
            return None;
        }
        let pane = self
            .panes
            .iter()
            .find(|(_, area)| area.contains(pointer))
            .map_or(Focus::Tasks, |&(pane, _)| pane);
        self.scroll(pane, motion);
        self.sync_details();
        None
    }

    /// Moves the cursor of `panel` by `motion`, as the motion keys do. The Activity panel has
    /// no cursor and scrolls, and the details panel moves only while it shows a task.
    fn move_cursor(&mut self, panel: Focus, motion: Motion) {
        match panel {
            Focus::Tasks => self.tasks.move_cursor(motion),
            Focus::Details => {
                let detail = shown_detail(&self.data, &self.tasks, self.link.as_ref());
                if let Some(detail) = detail {
                    self.details.move_cursor(motion, detail);
                }
            }
            Focus::Activity => self.activity.scroll(motion),
        }
    }

    /// Scrolls `panel` by `motion`, as the mouse wheel does. The details panel scrolls its
    /// view a line at a time, even where its cursor would stay put; the others move as
    /// [`Board::move_cursor`] does.
    fn scroll(&mut self, panel: Focus, motion: Motion) {
        match panel {
            Focus::Details => {
                let detail = shown_detail(&self.data, &self.tasks, self.link.as_ref());
                if let Some(detail) = detail {
                    self.details.scroll(motion, detail);
                }
            }
            panel => self.move_cursor(panel, motion),
        }
    }

    /// Returns whether the last draw showed `panel`, with room inside its border.
    fn shows(&self, panel: Focus) -> bool {
        self.panes
            .iter()
            .any(|&(shown, area)| shown == panel && !area.is_empty())
    }

    /// Returns the details of the selected task.
    pub fn selected_detail(&self) -> Option<&TaskDetail> {
        find_detail(&self.data, &self.tasks)
    }

    /// Draws the panels, the keyboard hints, and any open prompt or error. The Activity panel
    /// sits under the tasks panel, at its width, once there are events and room for it.
    pub fn draw(&mut self, frame: &mut Frame) {
        let status_height = u16::from(self.error.is_some());
        let [top, panels, status] = Layout::vertical([
            Constraint::Length(header::HEIGHT),
            Constraint::Min(0),
            Constraint::Length(status_height),
        ])
        .areas(frame.area());
        header::render(frame, top);
        if let Some(error) = &self.error {
            frame.render_widget(Line::from(error.as_str()).fg(Color::Red), status);
        }
        let [left, right] = Layout::horizontal([
            Constraint::Percentage(TASKS_PERCENT),
            Constraint::Percentage(100 - TASKS_PERCENT),
        ])
        .areas(panels);
        // The tasks panel keeps at least as many rows as the Activity panel would take.
        let activity_height =
            if self.activity.is_empty() || left.height < 2 * ACTIVITY_HEIGHT {
                0
            } else {
                ACTIVITY_HEIGHT
            };
        let [left, activity] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(activity_height),
        ])
        .areas(left);
        self.panes = vec![
            (Focus::Tasks, left),
            (Focus::Details, right),
            (Focus::Activity, activity),
        ];
        if activity_height > 0 {
            self.activity
                .render(frame, activity, self.focus == Focus::Activity);
        } else if self.focus == Focus::Activity {
            // The panel hid, so its keys go back to the tasks panel.
            self.focus = Focus::Tasks;
        }
        let editing = self.editing.is_some();
        let linked = self.linked_keys();
        self.tasks.mark(linked);
        self.tasks
            .render(frame, left, self.focus == Focus::Tasks && !editing);
        if editing {
            self.draw_editing(frame, right);
        } else {
            let detail = shown_detail(&self.data, &self.tasks, self.link.as_ref());
            self.details.edit_links(self.link.as_ref().map(|link| link.blocking));
            self.details
                .render(frame, right, detail, self.focus == Focus::Details);
        }
        if let Some(prompt) = &mut self.input {
            prompt.render(frame, frame.area());
        }
    }

    /// Draws the details panel while its text is edited, looking as it does otherwise: the
    /// same header, boxes, and rows, with the edited text in the focus color and the keys in
    /// the border.
    fn draw_editing(&mut self, frame: &mut Frame, area: Rect) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let Some(detail) = self.data.get(editing.key()) else {
            // A reload dropped the task; saving will report it.
            self.details.render(frame, area, None, true);
            return;
        };
        let (editing, hint) = match editing {
            InPlace::Title { title, .. } => (Editing::Title(title), RENAME_HINT),
            InPlace::Text(edit) => (
                Editing::Text {
                    boxes: &mut edit.boxes,
                    focused: edit.focused,
                },
                EDIT_HINT,
            ),
        };
        self.details
            .render_editing(frame, area, detail, editing, hint);
    }

    /// Applies one key press and returns the change it asks for, if any. An open prompt takes
    /// every key. Otherwise `1`/`2`/`3` switch focus, `3` only while the Activity panel shows,
    /// motions move the focused panel's cursor or scroll the Activity panel, `za` or Enter
    /// toggles a task section, and `d` asks to delete the task under the cursor. The details
    /// panel is a grid: `h`/`l` move between its Depends on and Blocking lists, `e` edits the
    /// field under the cursor, and Enter does too, or on a related task jumps to it. In either
    /// panel, `n` opens a prompt for a new Backlog task, `r` renames the selected task, `p`
    /// asks for its new priority, `s` for its new status, `e` edits its description and
    /// criteria, and `b` starts editing its dependencies, which then takes every key.
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Command> {
        if let Some(prompt) = &mut self.input {
            let answer = prompt.handle_key(key)?;
            self.input = None;
            return match answer {
                Answer::Cancel => None,
                Answer::SaveEdit => self.save_text_edit(),
                Answer::DiscardEdit => {
                    self.editing = None;
                    None
                }
                Answer::Apply(command) => Some(command),
                Answer::Move { key, status } => self.request_move(key, status),
            };
        }
        match &self.editing {
            Some(InPlace::Title { .. }) => return self.handle_rename_key(key),
            Some(InPlace::Text(_)) => return self.handle_editing_key(key),
            None => {}
        }
        if self.link.is_some() {
            return self.handle_link_key(key);
        }
        let chord = self.pending.take();
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('1') => self.focus = Focus::Tasks,
            KeyCode::Char('2') => self.focus = Focus::Details,
            KeyCode::Char('3') if self.shows(Focus::Activity) => self.focus = Focus::Activity,
            KeyCode::Char('n') => self.open_new_task(),
            KeyCode::Char('r') => self.open_rename(),
            KeyCode::Char('e') => self.edit_here(),
            KeyCode::Char('E') => {
                let row = self.tasks.selected()?;
                return Some(Command::OpenEditor {
                    key: row.key.clone(),
                });
            }
            KeyCode::Char('p') => self.input = self.tasks.selected().map(Prompt::priority),
            KeyCode::Char('s') => self.input = self.tasks.selected().map(Prompt::status),
            KeyCode::Char('b') => self.open_link(false),
            code => match (self.focus, Motion::from_key(code)) {
                (focus, Some(motion)) => self.move_cursor(focus, motion),
                (Focus::Tasks, None) => match (chord, code) {
                    (Some('z'), KeyCode::Char('a')) | (_, KeyCode::Enter) => {
                        self.tasks.toggle_section()
                    }
                    (_, KeyCode::Char('z')) => self.pending = Some('z'),
                    (_, KeyCode::Char('d')) => self.open_delete_task(),
                    _ => {}
                },
                (Focus::Details, None) => match code {
                    KeyCode::Enter => self.open_here(),
                    KeyCode::Char('h') | KeyCode::Left => self.move_column(false),
                    KeyCode::Char('l') | KeyCode::Right => self.move_column(true),
                    _ => {}
                },
                (Focus::Activity, None) => {}
            },
        }
        self.sync_details();
        None
    }

    /// Opens the prompt for a new task. New tasks always start in Backlog, whichever section
    /// the cursor is in, so a task reaches Ready or Review only by being moved there.
    fn open_new_task(&mut self) {
        self.input = Some(Prompt::new_task());
    }

    /// Starts editing the selected task's description and criteria in the details panel, in
    /// box `focused`, `0` for the description. A section header has no task to edit.
    fn open_text_edit(&mut self, focused: usize) {
        let Some(detail) = find_detail(&self.data, &self.tasks) else {
            return;
        };
        let mut edit = TextEdit::new(detail.row.key.clone(), task_text(detail));
        edit.focused = focused;
        self.editing = Some(InPlace::Text(edit));
    }

    /// Returns the field under the details cursor while the details panel has focus.
    fn field_here(&self) -> Option<Field> {
        let detail = find_detail(&self.data, &self.tasks)?;
        (self.focus == Focus::Details)
            .then(|| self.details.field(detail))
            .flatten()
    }

    /// Edits the field under the details cursor: the title in place, the description or
    /// criteria in their boxes, or what the task depends on or blocks. Anywhere else `e`
    /// edits the description and criteria.
    fn edit_here(&mut self) {
        match self.field_here() {
            Some(Field::Title) => self.open_rename(),
            Some(Field::Criteria) => self.open_text_edit(1),
            Some(Field::DependsOn) => self.open_link(false),
            Some(Field::Blocking) => self.open_link(true),
            Some(Field::Description) | None => self.open_text_edit(0),
        }
    }

    /// Opens the field under the details cursor: Enter on a related task jumps to it, and on
    /// the title, description, or criteria edits it.
    fn open_here(&mut self) {
        match self.field_here() {
            Some(Field::DependsOn | Field::Blocking) => self.jump_to_target(),
            Some(_) => self.edit_here(),
            None => {}
        }
    }

    /// Moves the details cursor to the other list of a Dependencies row.
    fn move_column(&mut self, right: bool) {
        if let Some(detail) = find_detail(&self.data, &self.tasks) {
            self.details.move_column(right, detail);
        }
    }

    /// Applies a key to the text being edited. Ctrl+S saves both boxes, Esc leaves and first
    /// asks whether to save when there are changes, Tab and Shift+Tab switch boxes, and the
    /// focused box takes every other key.
    fn handle_editing_key(&mut self, key: KeyEvent) -> Option<Command> {
        let Some(InPlace::Text(editing)) = &mut self.editing else {
            return None;
        };
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('s') if control => return self.save_text_edit(),
            KeyCode::Esc if editing.changed() => {
                let label = self
                    .data
                    .get(&editing.key)
                    .map_or_else(|| "this task".to_owned(), |d| d.row.label.clone());
                self.input = Some(Prompt::save_changes(format!("Save changes to {label}?")));
            }
            KeyCode::Esc => self.editing = None,
            KeyCode::Tab | KeyCode::BackTab => editing.focused = 1 - editing.focused,
            _ => {
                editing.boxes[editing.focused].handle_key(key);
            }
        }
        None
    }

    /// Stops editing the description and criteria and returns the command saving them, or
    /// `None` when nothing changed.
    fn save_text_edit(&mut self) -> Option<Command> {
        let Some(InPlace::Text(editing)) = self.editing.take() else {
            return None;
        };
        if !editing.changed() {
            return None;
        }
        Some(Command::EditTask {
            edit: TaskEdit::Text {
                edited: editing.edited(),
                started: editing.started,
            },
            key: editing.key,
        })
    }

    /// Starts editing the selected task's title where the details panel shows it, with the
    /// cursor at its end. A section header has no task to rename.
    fn open_rename(&mut self) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        self.editing = Some(InPlace::Title {
            key: row.key.clone(),
            started: row.title.clone(),
            title: TextArea::new(&row.title),
        });
    }

    /// Applies a key to the title being edited. Enter saves it trimmed, unless it is blank,
    /// which keeps editing; Esc cancels; the title takes every other key.
    fn handle_rename_key(&mut self, key: KeyEvent) -> Option<Command> {
        let Some(InPlace::Title { title, .. }) = &mut self.editing else {
            return None;
        };
        match key.code {
            KeyCode::Enter => {
                let text = title.text().trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                let Some(InPlace::Title { key, started, .. }) = self.editing.take() else {
                    return None;
                };
                return (text != started).then_some(Command::EditTask {
                    key,
                    edit: TaskEdit::Title(text),
                });
            }
            KeyCode::Esc => self.editing = None,
            _ => {
                title.handle_key(key);
            }
        }
        None
    }

    /// Requests the move immediately or asks for confirmation if it would end a live lease.
    fn request_move(&mut self, key: String, status: TaskStatus) -> Option<Command> {
        let row = self.data.get(&key).map(|detail| &detail.row);
        let command = Command::EditTask {
            key,
            edit: TaskEdit::Status(status),
        };
        if let Some(row) = row.filter(|row| row.status == BoardStatus::Active) {
            let holder = row.assignee.as_deref().unwrap_or("the agent");
            let target = status_label(status.into());
            let label = format!("End {holder}'s lease and move {} to {target}?", row.label);
            self.input = Some(Prompt::confirm(label, Answer::Apply(command)));
            None
        } else {
            Some(command)
        }
    }

    /// Asks to delete the task under the cursor. A section header has no task to delete.
    fn open_delete_task(&mut self) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        let label = format!("Delete {} {}?", row.label, row.title);
        let command = Command::DeleteTask {
            key: row.key.clone(),
        };
        self.input = Some(Prompt::confirm(label, Answer::Apply(command)));
    }

    /// Starts editing what the selected task depends on, or with `blocking` what it blocks, by
    /// picking tasks in the tasks panel. A section header has no task to link.
    fn open_link(&mut self, blocking: bool) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        self.link = Some(Link {
            key: row.key.clone(),
            blocking,
            return_to: self.focus,
        });
        self.focus = Focus::Tasks;
    }

    /// Applies a key while editing links: motions move the tasks cursor, Enter or Space
    /// links or unlinks the task under it, Tab switches between depends on and blocking, and
    /// Esc stops, returning to the edited task and the panel focused before editing began.
    fn handle_link_key(&mut self, key: KeyEvent) -> Option<Command> {
        let link = self.link.as_mut()?;
        let mut command = None;
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => link.blocking = !link.blocking,
            KeyCode::Enter | KeyCode::Char(' ') => command = self.toggle_link(),
            KeyCode::Esc => {
                let link = self.link.take()?;
                self.tasks.select(&link.key);
                self.focus = link.return_to;
            }
            code => {
                if let Some(motion) = Motion::from_key(code) {
                    self.tasks.move_cursor(motion);
                }
            }
        }
        self.sync_details();
        command
    }

    /// Returns the command linking the edited task to the task under the tasks cursor, or
    /// unlinking it when already linked. The edited task itself and headers are no pick.
    fn toggle_link(&self) -> Option<Command> {
        let link = self.link.as_ref()?;
        let picked = self.tasks.selected().filter(|row| row.key != link.key)?;
        let linked = self
            .data
            .get(&link.key)
            .is_some_and(|detail| link.linked(detail).contains(&picked.key));
        Some(link.toggle(picked.key.clone(), linked))
    }

    /// Returns the keys of the tasks linked on the side being edited, which the tasks panel
    /// draws blue, or none while no links are edited.
    fn linked_keys(&self) -> Vec<String> {
        self.link
            .as_ref()
            .and_then(|link| Some(link.linked(self.data.get(&link.key)?)))
            .unwrap_or_default()
    }

    /// Clicks at `pointer`. A task row takes the tasks cursor, and while dependencies are
    /// edited is linked or unlinked. While they are edited, a click on the details panel's
    /// Depends on or Blocking list chooses which of the two task clicks edit; otherwise a
    /// click on a task in either list jumps to it.
    fn click(&mut self, pointer: Position) -> Option<Command> {
        if self.input.is_some() || self.editing.is_some() {
            return None;
        }
        let mut command = None;
        if self.tasks.click(pointer) {
            if self.link.is_some() {
                command = self.toggle_link();
            } else {
                self.focus = Focus::Tasks;
            }
        } else {
            let detail = shown_detail(&self.data, &self.tasks, self.link.as_ref());
            let side = detail.and_then(|d| self.details.dependency_side_at(d, pointer));
            let task = detail.and_then(|d| self.details.dependency_task_at(d, pointer));
            match (self.link.as_mut(), side, task) {
                (Some(link), Some(blocking), _) => link.blocking = blocking,
                (None, _, Some(key)) => {
                    self.tasks.select(&key);
                }
                _ => {}
            }
        }
        self.sync_details();
        command
    }

    /// Selects the task named by the details row under the cursor, if any.
    fn jump_to_target(&mut self) {
        let target = find_detail(&self.data, &self.tasks).and_then(|d| self.details.target(d));
        if let Some(key) = target {
            self.tasks.select(&key);
        }
    }

    /// Updates the details cursor to match the task the details panel shows.
    fn sync_details(&mut self) {
        let detail = shown_detail(&self.data, &self.tasks, self.link.as_ref());
        self.details.show(detail);
    }
}

/// Returns the details the details panel shows: the task whose links are being edited, else
/// the task under `tasks`' cursor.
fn shown_detail<'a>(
    data: &'a HashMap<String, TaskDetail>,
    tasks: &TaskList,
    link: Option<&Link>,
) -> Option<&'a TaskDetail> {
    match link {
        Some(link) => data.get(&link.key),
        None => find_detail(data, tasks),
    }
}

/// Returns the details of the task under `tasks`' cursor.
fn find_detail<'a>(
    data: &'a HashMap<String, TaskDetail>,
    tasks: &TaskList,
) -> Option<&'a TaskDetail> {
    data.get(&tasks.selected()?.key)
}

/// Indexes details by task key for navigation and edits between reloads.
fn index_details(data: Vec<TaskDetail>) -> HashMap<String, TaskDetail> {
    data.into_iter().map(|d| (d.row.key.clone(), d)).collect()
}

/// Captures the original task text for both in-place and external edits.
fn task_text(detail: &TaskDetail) -> TaskText {
    TaskText {
        title: detail.row.title.clone(),
        description: detail.description.clone(),
        acceptance_criteria: detail.acceptance_criteria.clone(),
    }
}
