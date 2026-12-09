// TUI module: the terminal board launched by `peg board`. `Board` holds the panels and
// maps key presses to the focused one; `run` owns the terminal and the draw/input loop,
// reloading data when the caller reports a change. Panels live in their own files and
// render from plain view data, so they can be tested off-terminal.

pub mod task_details;
pub mod task_list;
mod widgets;

use std::io;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::{DefaultTerminal, Frame};

use task_details::{TaskDetail, TaskDetails};
use task_list::TaskList;

/// How long the loop waits for a key before asking the caller for fresh data.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
/// Share of the width given to the tasks panel; the details panel takes the rest.
const TASKS_PERCENT: u16 = 58;

/// A cursor movement that both panels understand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Next,
    Previous,
    First,
    Last,
}

impl Motion {
    /// The Vim key, or its arrow or Home/End twin, for each motion.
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

/// The panel that receives navigation keys.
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
            quit: false,
        };
        board.sync_details();
        board
    }

    /// Swaps in freshly loaded data, keeping the selected task, the collapsed sections,
    /// and, when the same task is still shown, the details cursor.
    pub fn update(&mut self, data: Vec<TaskDetail>) {
        self.tasks
            .set_rows(data.iter().map(|d| d.row.clone()).collect());
        self.data = data;
        self.sync_details();
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// The details of the task under the tasks cursor.
    pub fn selected_detail(&self) -> Option<&TaskDetail> {
        find_detail(&self.data, &self.tasks)
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [left, right] = Layout::horizontal([
            Constraint::Percentage(TASKS_PERCENT),
            Constraint::Percentage(100 - TASKS_PERCENT),
        ])
        .areas(frame.area());
        self.tasks.render(frame, left, self.focus == Focus::Tasks);
        let detail = find_detail(&self.data, &self.tasks);
        self.details
            .render(frame, right, detail, self.focus == Focus::Details);
    }

    /// Applies one key press. `1` and `2` pick the focused panel and Vim motions move its
    /// cursor. In the tasks panel `za` or Enter toggles a section; in the details panel
    /// Enter on a dependency or blocking row jumps to that task.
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

    /// Selects the task named by the details line under the cursor, if any.
    fn jump_to_target(&mut self) {
        let target = find_detail(&self.data, &self.tasks).and_then(|d| self.details.target(d));
        if let Some(id) = target {
            self.tasks.select(&id);
        }
    }

    fn sync_details(&mut self) {
        let detail = find_detail(&self.data, &self.tasks);
        self.details.show(detail);
    }
}

/// The details of the task under `tasks`' cursor.
fn find_detail<'a>(data: &'a [TaskDetail], tasks: &TaskList) -> Option<&'a TaskDetail> {
    let id = &tasks.selected()?.id;
    data.iter().find(|d| d.row.id == *id)
}

/// Takes over the terminal and runs `board` until the user quits. Whenever no key
/// arrives for `RELOAD_INTERVAL`, `reload` is asked for fresh data and returns `None`
/// when nothing changed. The terminal is restored on return and, through ratatui's
/// panic hook, on panic.
pub fn run<E: From<io::Error>>(
    board: Board,
    reload: impl FnMut() -> Result<Option<Vec<TaskDetail>>, E>,
) -> Result<(), E> {
    let terminal = ratatui::init();
    let result = event_loop(terminal, board, reload);
    ratatui::restore();
    result
}

fn event_loop<E: From<io::Error>>(
    mut terminal: DefaultTerminal,
    mut board: Board,
    mut reload: impl FnMut() -> Result<Option<Vec<TaskDetail>>, E>,
) -> Result<(), E> {
    while !board.should_quit() {
        terminal.draw(|frame| board.draw(frame))?;
        if !event::poll(RELOAD_INTERVAL)? {
            if let Some(data) = reload()? {
                board.update(data);
            }
            continue;
        }
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            board.handle_key(key);
        }
    }
    Ok(())
}
