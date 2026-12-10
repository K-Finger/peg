//! [`Board`] draws the task list, details, and active prompt for `peg board`. [`run`] sends edits
//! to a [`Source`] and reloads the board when its data changes.

mod header;
mod prompt;
pub mod task_details;
pub mod task_list;
pub mod view;
mod widgets;

use std::fmt::Display;
use std::io;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;
use ratatui::{DefaultTerminal, Frame};

use crate::task::model::{BoardStatus, Priority};
use prompt::{Edit, Prompt};
use task_details::{Field, TaskDetail, TaskDetails};
use task_list::TaskList;
use widgets::{status_color, status_label};

/// Idle time before the loop calls `reload`.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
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
}

/// [`TaskEdit`] is the new value of one task field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEdit {
    Title(String),
    Priority(Priority),
    /// `None` clears the description.
    Description(Option<String>),
    /// `None` clears the acceptance criteria.
    Criteria(Option<String>),
}

/// [`Source`] loads the board's data and applies its commands. `cli::board` implements it over
/// the database.
pub trait Source {
    /// Reports source failures and terminal I/O failures from the board loop.
    type Error: From<io::Error> + Display;

    /// Returns the latest data, or `None` when nothing changed since the last call.
    fn reload(&mut self) -> Result<Option<Vec<TaskDetail>>, Self::Error>;

    /// Makes the change `command` asks for and returns the key of the task it created, if
    /// any. The next `reload` returns fresh data.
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

/// Answer keys of the prompt asking which field to edit, in [`FIELDS`] order.
const FIELD_KEYS: &str = "tpdc";
const FIELD_HINT: &str = "t: title   p: priority   d: description   c: criteria";
const FIELDS: [Field; 4] = [
    Field::Title,
    Field::Priority,
    Field::Description,
    Field::Criteria,
];
/// Answer keys of the priority prompt, each the rank of [`Priority::ALL`] it picks.
const PRIORITY_KEYS: &str = "0123";
const PRIORITY_HINT: &str = "0: urgent   1: high   2: medium   3: low";

/// [`Purpose`] is what an open prompt's text becomes once submitted.
enum Purpose {
    NewTask(BoardStatus),
    /// Deletes the task with this key once confirmed.
    DeleteTask(String),
    /// Asks which field of the task with this key to edit.
    ChooseField(String),
    /// Sets this field of the task with this key.
    EditTask(String, Field),
}

impl Purpose {
    /// Converts submitted prompt text into the corresponding board command.
    fn command(self, text: String) -> Option<Command> {
        let command = match self {
            Self::NewTask(status) => Command::CreateTask {
                title: text,
                status,
            },
            Self::DeleteTask(key) => Command::DeleteTask { key },
            Self::ChooseField(_) => return None,
            Self::EditTask(key, field) => {
                let clearable = || Some(text.clone()).filter(|t| !t.is_empty());
                let edit = match field {
                    Field::Title => TaskEdit::Title(text.clone()),
                    Field::Priority => {
                        let rank = PRIORITY_KEYS.find(text.as_str())?;
                        TaskEdit::Priority(Priority::ALL[rank])
                    }
                    Field::Description => TaskEdit::Description(clearable()),
                    Field::Criteria => TaskEdit::Criteria(clearable()),
                };
                Command::EditTask { key, edit }
            }
        };
        Some(command)
    }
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
        self.tasks.render(frame, left, self.focus == Focus::Tasks);
        let detail = find_detail(&self.data, &self.tasks);
        self.details
            .render(frame, right, detail, self.focus == Focus::Details);
        if let Some((prompt, _)) = &self.input {
            prompt.render(frame, frame.area());
        }
    }

    /// Applies one key press and returns the change it asks for, if any. An open prompt takes
    /// every key. Otherwise `1`/`2` switch focus, motions move the cursor, `za` or Enter
    /// toggles a task section, `n` opens a prompt for a new task in the section under the
    /// cursor, `d` asks to delete the task under the cursor, and Enter on a details row jumps to that task.
    /// `e` edits the field under the details cursor, or asks which field of the selected task
    /// to edit.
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
            if let Purpose::ChooseField(key) = &purpose {
                let field = FIELD_KEYS.find(text.as_str()).map(|i| FIELDS[i]);
                if let Some(field) = field {
                    self.open_edit(key.clone(), field);
                }
                return None;
            }
            return purpose.command(text);
        }
        let chord = self.pending.take();
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('1') => self.focus = Focus::Tasks,
            KeyCode::Char('2') => self.focus = Focus::Details,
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
                    (_, KeyCode::Char('e')) => self.open_choose_field(),
                    _ => {}
                },
                (Focus::Details, None) => match code {
                    KeyCode::Enter => self.jump_to_target(),
                    KeyCode::Char('e') => self.open_edit_at_cursor(),
                    _ => {}
                },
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

    /// Asks which field of the selected task to edit. A section header has no task to edit.
    fn open_choose_field(&mut self) {
        let Some(row) = self.tasks.selected() else {
            return;
        };
        let label = format!("Edit {}", row.label);
        let prompt = Prompt::choose(label, status_color(row.status), FIELD_HINT, FIELD_KEYS);
        self.input = Some((prompt, Purpose::ChooseField(row.key.clone())));
    }

    /// Edits the field under the details cursor, or asks which field to edit when the cursor
    /// line shows none.
    fn open_edit_at_cursor(&mut self) {
        let Some(detail) = find_detail(&self.data, &self.tasks) else {
            return;
        };
        match self.details.field(detail) {
            Some(field) => self.open_edit(detail.row.key.clone(), field),
            None => self.open_choose_field(),
        }
    }

    /// Opens a prompt holding the current value of `field` of the task with key `key`.
    fn open_edit(&mut self, key: String, field: Field) {
        let Some(detail) = self.data.iter().find(|d| d.row.key == key) else {
            return;
        };
        let color = status_color(detail.row.status);
        let label = |name: &str| format!("Edit {} {name}", detail.row.label);
        let current = |text: &Option<String>| text.clone().unwrap_or_default();
        let prompt = match field {
            Field::Title => Prompt::edit(label("title"), color, detail.row.title.clone()),
            Field::Priority => {
                Prompt::choose(label("priority"), color, PRIORITY_HINT, PRIORITY_KEYS)
            }
            Field::Description => {
                Prompt::multiline(label("description"), color, current(&detail.description))
            }
            Field::Criteria => Prompt::multiline(
                label("acceptance criteria"),
                color,
                current(&detail.acceptance_criteria),
            ),
        };
        self.input = Some((prompt, Purpose::EditTask(key, field)));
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
pub fn run<S: Source>(board: Board, source: S) -> Result<(), S::Error> {
    let terminal = ratatui::init();
    let result = event_loop(terminal, board, source);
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
    // The task a command created, selected once a reload shows it.
    let mut created: Option<String> = None;
    while !board.should_quit() {
        terminal.draw(|frame| board.draw(frame))?;
        if event::poll(next_reload.saturating_duration_since(Instant::now()))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            if !reload_failed {
                board.clear_error();
            }
            if let Some(command) = board.handle_key(key) {
                match source.apply(command) {
                    Ok(key) => {
                        created = key;
                        next_reload = Instant::now();
                    }
                    Err(e) => board.show_error(e.to_string()),
                }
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
                        if let Some(key) = created.take() {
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
