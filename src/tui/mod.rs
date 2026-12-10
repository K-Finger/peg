//! [`Board`] draws the task list, details, and active prompt for `peg board`. [`run`] sends edits
//! to a [`Source`] and reloads the board when its data changes.

mod header;
mod prompt;
pub mod task_details;
pub mod task_list;
pub mod text_area;
pub mod view;
mod widgets;

use std::fmt::Display;
use std::io;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::{execute, terminal};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;
use ratatui::{DefaultTerminal, Frame};

use crate::editor::{self, TaskText};
use crate::task::model::{BoardStatus, Priority, TaskStatus};
use prompt::{Edit, Prompt};
use task_details::{Editing, TaskDetail, TaskDetails};
use task_list::TaskList;
use text_area::TextArea;
use widgets::{status_color, status_label};

/// Idle time before the loop calls `reload`.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
/// Most queued keys the loop handles between draws, so a huge paste still shows progress.
const MAX_KEYS_PER_DRAW: usize = 1000;
/// Width percentage of the tasks panel. The details panel takes the rest.
const TASKS_PERCENT: u16 = 58;

/// [`Command`] is a change the user asked for, which [`Source::apply`] makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Create a task titled `title` in the `status` section.
    CreateTask { title: String, status: BoardStatus },
    /// Delete the task with key `key`.
    DeleteTask { key: String },
    /// Change one field of the task with key `key`.
    EditTask { key: String, edit: TaskEdit },
    /// Open the text of the task with key `key` in the user's editor. [`run`] handles it,
    /// since the editor takes over the terminal, and sends the result as a
    /// [`TaskEdit::Text`].
    OpenEditor { key: String },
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
    fn reload(&mut self) -> Result<Option<Vec<TaskDetail>>, Self::Error>;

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

/// [`Focus`] names the panel that receives navigation keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tasks,
    Details,
}

/// Answer keys of the priority question, in [`Priority::ALL`] order. They start at 1, which
/// sits next to the other digits, rather than at the stored rank 0.
const PRIORITY_KEYS: &str = "1234";
const PRIORITY_HINT: &str = "1  Urgent\n2  High\n3  Medium\n4  Low";
/// Answer keys of the status question, in [`STATUSES`] order. Backlog takes `b` because a
/// task usually shows Blocked on its own, from its unfinished prerequisites.
const STATUS_KEYS: &str = "brlvdx";
const STATUS_HINT: &str = "b  Backlog\nr  Ready\nl  Blocked\nv  Review\nd  Done\nx  Canceled";
const STATUSES: [TaskStatus; 6] = [
    TaskStatus::Backlog,
    TaskStatus::Ready,
    TaskStatus::Blocked,
    TaskStatus::InReview,
    TaskStatus::Done,
    TaskStatus::Canceled,
];

/// [`Purpose`] is what an open prompt's text becomes once submitted. Each but `NewTask`
/// names its task by key.
enum Purpose {
    NewTask(BoardStatus),
    /// Deletes the task once confirmed.
    DeleteTask(String),
    /// Sets the priority whose rank key was pressed.
    Reprioritize(String),
    /// Sets the status whose key was pressed.
    Move(String),
    /// Sets this status once confirmed, ending an agent's lease.
    ConfirmMove(String, TaskStatus),
    /// Throws away the text being edited in the details panel once confirmed.
    DiscardEdit,
}

impl Purpose {
    /// Converts submitted prompt text into the corresponding board command.
    fn command(self, text: String) -> Option<Command> {
        let (key, edit) = match self {
            Self::NewTask(status) => {
                return Some(Command::CreateTask {
                    title: text,
                    status,
                });
            }
            Self::DeleteTask(key) => return Some(Command::DeleteTask { key }),
            Self::Reprioritize(key) => {
                let rank = PRIORITY_KEYS.find(text.as_str())?;
                (key, TaskEdit::Priority(Priority::ALL[rank]))
            }
            Self::Move(key) => (key, TaskEdit::Status(chosen_status(&text)?)),
            Self::ConfirmMove(key, status) => (key, TaskEdit::Status(status)),
            Self::DiscardEdit => return None,
        };
        Some(Command::EditTask { key, edit })
    }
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
        let field = |area: &TextArea| Some(area.text().trim().to_owned()).filter(|t| !t.is_empty());
        TaskText {
            title: self.started.title.clone(),
            description: field(&self.boxes[0]),
            acceptance_criteria: field(&self.boxes[1]),
        }
    }

    /// Returns whether saving would change anything, ignoring surrounding whitespace.
    fn changed(&self) -> bool {
        let trimmed = |text: &Option<String>| {
            text.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        let edited = self.edited();
        edited.description != trimmed(&self.started.description)
            || edited.acceptance_criteria != trimmed(&self.started.acceptance_criteria)
    }
}

/// Returns the status whose answer key is `text`.
fn chosen_status(text: &str) -> Option<TaskStatus> {
    STATUS_KEYS.find(text).map(|i| STATUSES[i])
}

/// [`Board`] is the whole TUI state.
pub struct Board {
    pub tasks: TaskList,
    details: TaskDetails,
    data: Vec<TaskDetail>,
    focus: Focus,
    /// The first key of a two-key chord such as `za`.
    pending: Option<char>,
    /// The open prompt, which takes every key until submitted or canceled.
    input: Option<(Prompt, Purpose)>,
    /// Text being edited in the details panel, which takes every key the prompt does not.
    editing: Option<InPlace>,
    /// Where the last draw put the tasks panel, so the scroll wheel knows which panel it is
    /// over.
    tasks_area: Rect,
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
            data,
            focus: Focus::Tasks,
            pending: None,
            input: None,
            editing: None,
            tasks_area: Rect::default(),
            error: None,
            quit: false,
        };
        board.sync_details();
        board
    }

    /// Swaps in reloaded data, keeping the selection, collapsed sections, and details cursor.
    /// A details cursor on a task row follows that row if the reload moved it.
    pub fn update(&mut self, data: Vec<TaskDetail>) {
        let before = self.selected_detail().cloned();
        self.tasks
            .set_rows(data.iter().map(|d| d.row.clone()).collect());
        self.data = data;
        if let (Some(before), Some(after)) = (before, find_detail(&self.data, &self.tasks))
            && before.row.key == after.row.key
        {
            self.details.reanchor(&before, after);
        }
        self.sync_details();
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

    /// Scrolls with the mouse wheel: the panel under the pointer moves its cursor one line,
    /// as `j` and `k` do, without taking focus. While text is edited the wheel moves the text
    /// cursor, and an open prompt ignores it.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let (motion, key) = match mouse.kind {
            MouseEventKind::ScrollDown => (Motion::Next, KeyCode::Down),
            MouseEventKind::ScrollUp => (Motion::Previous, KeyCode::Up),
            _ => return,
        };
        if self.input.is_some() {
            return;
        }
        if let Some(editing) = &mut self.editing {
            let text = match editing {
                InPlace::Title { title, .. } => title,
                InPlace::Text(edit) => &mut edit.boxes[edit.focused],
            };
            text.handle_key(KeyEvent::from(key));
            return;
        }
        let pointer = Position::new(mouse.column, mouse.row);
        if self.tasks_area.contains(pointer) {
            self.tasks.move_cursor(motion);
        } else if let Some(detail) = find_detail(&self.data, &self.tasks) {
            self.details.move_cursor(motion, detail);
        }
        self.sync_details();
    }

    /// Returns the details of the selected task.
    pub fn selected_detail(&self) -> Option<&TaskDetail> {
        find_detail(&self.data, &self.tasks)
    }

    /// Draws both panels, the keyboard hints, and any open prompt or error.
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
            frame.render_widget(Line::from(error.clone()).fg(Color::Red), status);
        }
        let [left, right] = Layout::horizontal([
            Constraint::Percentage(TASKS_PERCENT),
            Constraint::Percentage(100 - TASKS_PERCENT),
        ])
        .areas(panels);
        self.tasks_area = left;
        let editing = self.editing.is_some();
        self.tasks
            .render(frame, left, self.focus == Focus::Tasks && !editing);
        if editing {
            self.draw_editing(frame, right);
        } else {
            let detail = find_detail(&self.data, &self.tasks);
            self.details
                .render(frame, right, detail, self.focus == Focus::Details);
        }
        if let Some((prompt, _)) = &mut self.input {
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
        let Some(detail) = self.data.iter().find(|d| d.row.key == editing.key()) else {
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
    /// every key. Otherwise `1`/`2` switch focus, motions move the cursor, `za` or Enter
    /// toggles a task section, `n` opens a prompt for a new task in the section under the
    /// cursor, `d` asks to delete the task under the cursor, and Enter on a details row jumps to that task.
    /// In either panel, `r` renames the selected task, `p` asks for its new priority, and `s`
    /// for its new status.
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Command> {
        if let Some((prompt, _)) = &mut self.input {
            let edit = prompt.handle_key(key);
            if edit == Edit::Editing {
                return None;
            }
            let (_, purpose) = self.input.take().expect("prompt is open");
            let Edit::Submit(text) = edit else {
                return None;
            };
            if let Purpose::DiscardEdit = purpose {
                self.editing = None;
                return None;
            }
            if let Purpose::Move(key) = &purpose
                && let Some(status) = chosen_status(&text)
                && self.confirm_lease_end(key, status)
            {
                return None;
            }
            return purpose.command(text);
        }
        match &self.editing {
            Some(InPlace::Title { .. }) => return self.handle_rename_key(key),
            Some(InPlace::Text(_)) => return self.handle_editing_key(key),
            None => {}
        }
        let chord = self.pending.take();
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('1') => self.focus = Focus::Tasks,
            KeyCode::Char('2') => self.focus = Focus::Details,
            KeyCode::Char('r') => self.open_rename(),
            KeyCode::Char('e') => self.open_text_edit(),
            KeyCode::Char('E') => {
                let row = self.tasks.selected()?;
                return Some(Command::OpenEditor {
                    key: row.key.clone(),
                });
            }
            KeyCode::Char('p') => self.open_question(
                "Priority of",
                PRIORITY_HINT,
                PRIORITY_KEYS,
                Purpose::Reprioritize,
            ),
            KeyCode::Char('s') => {
                self.open_question("Move", STATUS_HINT, STATUS_KEYS, Purpose::Move)
            }
            code => match (self.focus, Motion::from_key(code)) {
                (Focus::Tasks, Some(motion)) => self.tasks.move_cursor(motion),
                (Focus::Details, Some(motion)) => {
                    if let Some(detail) = find_detail(&self.data, &self.tasks) {
                        self.details.move_cursor(motion, detail);
                    }
                }
                (Focus::Tasks, None) => match (chord, code) {
                    (Some('z'), KeyCode::Char('a')) | (_, KeyCode::Enter) => {
                        self.tasks.toggle_section()
                    }
                    (_, KeyCode::Char('z')) => self.pending = Some('z'),
                    (_, KeyCode::Char('n')) => self.open_new_task(),
                    (_, KeyCode::Char('d')) => self.open_delete_task(),
                    _ => {}
                },
                (Focus::Details, None) => {
                    if code == KeyCode::Enter {
                        self.jump_to_target();
                    }
                }
            },
        }
        self.sync_details();
        None
    }

    /// Opens the prompt for a new task in the section under the cursor, or Ready on an empty
    /// board. Only an agent's claim starts a task, so In Progress refuses.
    fn open_new_task(&mut self) {
        let status = self.tasks.selected_status().unwrap_or(BoardStatus::Ready);
        if status == BoardStatus::Active {
            self.error = Some("tasks enter In Progress only when an agent claims them".into());
            return;
        }
        let label = format!("New task in {}", status_label(status));
        let prompt = Prompt::new(label, status_color(status));
        self.input = Some((prompt, Purpose::NewTask(status)));
    }

    /// Starts editing the selected task's description and criteria in the details panel. A
    /// section header has no task to edit.
    fn open_text_edit(&mut self) {
        let Some(detail) = find_detail(&self.data, &self.tasks) else {
            return;
        };
        let started = TaskText {
            title: detail.row.title.clone(),
            description: detail.description.clone(),
            acceptance_criteria: detail.acceptance_criteria.clone(),
        };
        self.editing = Some(InPlace::Text(TextEdit::new(
            detail.row.key.clone(),
            started,
        )));
    }

    /// Applies a key to the text being edited. Ctrl+S saves both boxes, Esc cancels and asks
    /// first when that would lose changes, Tab and Shift+Tab switch boxes, and the focused box
    /// takes every other key.
    fn handle_editing_key(&mut self, key: KeyEvent) -> Option<Command> {
        let Some(InPlace::Text(editing)) = &mut self.editing else {
            return None;
        };
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('s') if control => {
                let Some(InPlace::Text(editing)) = self.editing.take() else {
                    return None;
                };
                if !editing.changed() {
                    return None;
                }
                return Some(Command::EditTask {
                    edit: TaskEdit::Text {
                        edited: editing.edited(),
                        started: editing.started,
                    },
                    key: editing.key,
                });
            }
            KeyCode::Esc if editing.changed() => {
                let label = self
                    .data
                    .iter()
                    .find(|d| d.row.key == editing.key)
                    .map_or_else(|| "this task".to_owned(), |d| d.row.label.clone());
                let prompt = Prompt::confirm(format!("Discard changes to {label}?"), Color::Red);
                self.input = Some((prompt, Purpose::DiscardEdit));
            }
            KeyCode::Esc => self.editing = None,
            KeyCode::Tab | KeyCode::BackTab => editing.focused = 1 - editing.focused,
            _ => {
                editing.boxes[editing.focused].handle_key(key);
            }
        }
        None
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

    /// Asks a single-key question about the selected task, labeled `verb` and its ID, with
    /// answers `keys` listed by `hint`. A section header has no task to ask about.
    fn open_question(
        &mut self,
        verb: &str,
        hint: &'static str,
        keys: &'static str,
        purpose: fn(String) -> Purpose,
    ) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        let label = format!("{verb} {}", row.label);
        let prompt = Prompt::choose(label, status_color(row.status), hint, keys);
        self.input = Some((prompt, purpose(row.key.clone())));
    }

    /// Asks before moving the task with key `key` to `status` when that ends an agent's
    /// lease. Returns whether it asked.
    fn confirm_lease_end(&mut self, key: &str, status: TaskStatus) -> bool {
        let Some(row) = self.data.iter().map(|d| &d.row).find(|r| r.key == key) else {
            return false;
        };
        if row.status != BoardStatus::Active {
            return false;
        }
        let holder = row.assignee.as_deref().unwrap_or("the agent");
        let target = status_label(status.into());
        let label = format!("End {holder}'s lease and move {} to {target}?", row.label);
        let prompt = Prompt::confirm(label, Color::Red);
        self.input = Some((prompt, Purpose::ConfirmMove(key.to_owned(), status)));
        true
    }

    /// Asks to delete the task under the cursor. A section header has no task to delete.
    fn open_delete_task(&mut self) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        let label = format!("Delete {} {}?", row.label, row.title);
        let prompt = Prompt::confirm(label, Color::Red);
        self.input = Some((prompt, Purpose::DeleteTask(row.key.clone())));
    }

    /// Selects the task named by the details row under the cursor, if any.
    fn jump_to_target(&mut self) {
        let target = find_detail(&self.data, &self.tasks).and_then(|d| self.details.target(d));
        if let Some(key) = target {
            self.tasks.select(&key);
        }
    }

    /// Updates the details cursor to match the current task selection.
    fn sync_details(&mut self) {
        let detail = find_detail(&self.data, &self.tasks);
        self.details.show(detail);
    }
}

/// Returns the details of the task under `tasks`' cursor.
fn find_detail<'a>(data: &'a [TaskDetail], tasks: &TaskList) -> Option<&'a TaskDetail> {
    let key = &tasks.selected()?.key;
    data.iter().find(|d| d.row.key == *key)
}

/// Runs `board` until the user quits, applying its commands to `source` and reloading after
/// each idle `RELOAD_INTERVAL` and after each command. A failed reload or command shows its
/// error and keeps the last data, so a briefly locked or unreachable database never closes
/// the board; only terminal errors end it. Ratatui restores the terminal on return and on
/// panic.
///
/// The board captures the mouse so the scroll wheel reaches it. Without that, terminals
/// turn the wheel into arrow keys only until a program such as an editor turns mouse input
/// on, after which the wheel did nothing.
pub fn run<S: Source>(board: Board, source: S) -> Result<(), S::Error> {
    let terminal = ratatui::init();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        previous(info);
    }));
    let result = execute!(io::stdout(), EnableMouseCapture)
        .map_err(S::Error::from)
        .and_then(|()| event_loop(terminal, board, source));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// Dispatches terminal input and reloads board data when the refresh deadline expires.
fn event_loop<S: Source>(
    mut terminal: DefaultTerminal,
    mut board: Board,
    mut source: S,
) -> Result<(), S::Error> {
    // A fixed reload deadline keeps continuous keyboard input from delaying database updates.
    let mut next_reload = Instant::now() + RELOAD_INTERVAL;
    // A reload error stays until a reload succeeds; any other error until the next key.
    let mut reload_failed = false;
    // The task a command created or moved, selected once a reload shows it.
    let mut follow: Option<String> = None;
    while !board.should_quit() {
        terminal.draw(|frame| board.draw(frame))?;
        // Handles every key already queued before drawing again. On Windows a paste arrives
        // as one key per character, and a draw for each would make large pastes crawl.
        let mut wait = next_reload.saturating_duration_since(Instant::now());
        for _ in 0..MAX_KEYS_PER_DRAW {
            if board.should_quit() || !event::poll(wait)? {
                break;
            }
            wait = Duration::ZERO;
            let key = match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => key,
                Event::Mouse(mouse) => {
                    board.handle_mouse(mouse);
                    continue;
                }
                _ => continue,
            };
            if !reload_failed {
                board.clear_error();
            }
            match board.handle_key(key) {
                Some(Command::OpenEditor { key }) => {
                    edit_text(&mut terminal, &mut board, &mut source, &key)?;
                    next_reload = Instant::now();
                }
                Some(command) => match source.apply(command) {
                    Ok(key) => {
                        follow = key;
                        next_reload = Instant::now();
                    }
                    Err(e) => board.show_error(e.to_string()),
                },
                None => {}
            }
        }
        if Instant::now() >= next_reload {
            match source.reload() {
                Ok(data) => {
                    if reload_failed {
                        board.clear_error();
                        reload_failed = false;
                    }
                    if let Some(data) = data {
                        board.update(data);
                        if let Some(key) = follow.take() {
                            board.select(&key);
                        }
                    }
                }
                Err(e) => {
                    board.show_error(format!("reload failed: {e}"));
                    reload_failed = true;
                }
            }
            next_reload = Instant::now() + RELOAD_INTERVAL;
        }
    }
    Ok(())
}

/// Hands the terminal to the user's editor on the text of the task with key `key`, then
/// takes it back and saves what changed through `source`. The edited file is deleted once
/// saved. A failed edit or save shows its error on the board, naming the kept file, so only
/// terminal errors end the board.
fn edit_text<S: Source>(
    terminal: &mut DefaultTerminal,
    board: &mut Board,
    source: &mut S,
    key: &str,
) -> Result<(), S::Error> {
    let Some(detail) = board.data.iter().find(|d| d.row.key == key) else {
        return Ok(());
    };
    let started = TaskText {
        title: detail.row.title.clone(),
        description: detail.description.clone(),
        acceptance_criteria: detail.acceptance_criteria.clone(),
    };
    let label = detail.row.label.clone();

    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    let edited = editor::edit(&label, &started);
    resume(terminal)?;

    match edited {
        Err(e) => board.show_error(format!("edit failed: {e}")),
        Ok(None) => {}
        Ok(Some(edited)) => {
            let command = Command::EditTask {
                key: key.to_owned(),
                edit: TaskEdit::Text {
                    started,
                    edited: edited.text,
                },
            };
            match source.apply(command) {
                Ok(_) => {
                    // The text is stored, so a leftover file would only be clutter.
                    let _ = std::fs::remove_file(&edited.file);
                }
                Err(e) => {
                    board.show_error(format!("{e}; your text is in {}", edited.file.display()))
                }
            }
        }
    }
    Ok(())
}

/// Takes the terminal back after an editor ran in it: raw mode, the alternate screen, mouse
/// capture, and a full redraw, since the editor drew over the board and may have changed
/// the terminal's mouse settings.
fn resume(terminal: &mut DefaultTerminal) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    execute!(
        io::stdout(),
        terminal::EnterAlternateScreen,
        EnableMouseCapture
    )?;
    terminal.clear()
}
