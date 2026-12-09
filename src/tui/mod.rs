// `tui/mod.rs` defines `Board`, the TUI that `peg board` opens. `Board` routes keys to the
// focused panel, and `run` owns the terminal loop. Panels render the plain view data in
// `view.rs`, so tests draw them without a terminal.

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

use task_details::{TaskDetail, TaskDetails};
use task_list::TaskList;

/// Idle time before the loop calls `reload`.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
/// Width percentage of the tasks panel. The details panel takes the rest.
const TASKS_PERCENT: u16 = 58;

/// `Motion` is a cursor movement both panels support.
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

/// `Focus` names the panel that receives navigation keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tasks,
    Details,
}

/// `Board` is the whole TUI state.
pub struct Board {
    pub tasks: TaskList,
    details: TaskDetails,
    data: Vec<TaskDetail>,
    focus: Focus,
    /// The first key of a two-key chord such as `za`.
    pending: Option<char>,
    /// Why the last reload failed, shown under the panels until a reload succeeds.
    error: Option<String>,
    quit: bool,
}

impl Board {
    pub fn new(data: Vec<TaskDetail>) -> Self {
        let mut board = Self {
            tasks: TaskList::new(data.iter().map(|d| d.row.clone()).collect()),
            details: TaskDetails::new(),
            data,
            focus: Focus::Tasks,
            pending: None,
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

    /// Shows why a reload failed until `clear_error`. The board keeps its last data.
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

    pub fn draw(&mut self, frame: &mut Frame) {
        let error_height = u16::from(self.error.is_some());
        let [panels, status] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(error_height)])
                .areas(frame.area());
        if let Some(error) = &self.error {
            let line = Line::from(format!("reload failed: {error}")).fg(Color::Red);
            frame.render_widget(line, status);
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
    }

    /// Applies one key press: `1`/`2` switch focus, motions move the cursor, `za` or Enter
    /// toggles a task section, and Enter on a details row jumps to that task.
    pub fn handle_key(&mut self, key: KeyEvent) {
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
    }

    /// Selects the task named by the details row under the cursor, if any.
    fn jump_to_target(&mut self) {
        let target = find_detail(&self.data, &self.tasks).and_then(|d| self.details.target(d));
        if let Some(key) = target {
            self.tasks.select(&key);
        }
    }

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

/// Runs `board` until the user quits, calling `reload` after each idle `RELOAD_INTERVAL`.
/// `reload` returns `None` when nothing changed. A failed reload shows its error and keeps
/// the last data, so a briefly locked or unreachable database never closes the board; only
/// terminal errors end it. Ratatui restores the terminal on return and on panic.
pub fn run<E: From<io::Error> + Display>(
    board: Board,
    reload: impl FnMut() -> Result<Option<Vec<TaskDetail>>, E>,
) -> Result<(), E> {
    let terminal = ratatui::init();
    let result = event_loop(terminal, board, reload);
    ratatui::restore();
    result
}

fn event_loop<E: From<io::Error> + Display>(
    mut terminal: DefaultTerminal,
    mut board: Board,
    mut reload: impl FnMut() -> Result<Option<Vec<TaskDetail>>, E>,
) -> Result<(), E> {
    // A deadline, not the poll timeout, paces reloads: every event restarts a poll's wait,
    // so steady input would otherwise keep the board from ever reloading.
    let mut next_reload = Instant::now() + RELOAD_INTERVAL;
    while !board.should_quit() {
        terminal.draw(|frame| board.draw(frame))?;
        if event::poll(next_reload.saturating_duration_since(Instant::now()))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            board.handle_key(key);
        }
        if Instant::now() >= next_reload {
            match reload() {
                Ok(data) => {
                    board.clear_error();
                    if let Some(data) = data {
                        board.update(data);
                    }
                }
                Err(e) => board.show_error(e.to_string()),
            }
            next_reload = Instant::now() + RELOAD_INTERVAL;
        }
    }
    Ok(())
}
