//! [`run`] drives the board from terminal events and a [`Source`]. It also hands the terminal
//! to the external editor and restores it when the editor returns.

use std::io;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, MouseButton, MouseEventKind,
};
use ratatui::crossterm::{execute, terminal};

use super::{Board, Command, Source, TaskEdit, task_text};
use crate::editor;

/// Time between checks for data changes, including while the user is typing.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
/// Most queued keys the loop handles between draws, so a huge paste still shows progress.
const MAX_KEYS_PER_DRAW: usize = 1000;

/// Runs `board` until the user quits, applying its commands to `source` and reloading after
/// each refresh interval and after each successful command. A failed reload or command shows its
/// error and keeps the last data, so a briefly locked or unreachable database never closes
/// the board; only terminal errors end it. Ratatui restores the terminal on return and on
/// panic.
///
/// The board captures the mouse so the scroll wheel and clicks reach it. Without that, terminals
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
    let mut redraw = true;
    while !board.should_quit() {
        if redraw {
            terminal.draw(|frame| board.draw(frame))?;
            redraw = false;
        }
        // Handles every key already queued before drawing again. On Windows a paste arrives
        // as one key per character, and a draw for each would make large pastes crawl.
        // An animation, such as a flash, may need a frame before the next reload.
        let deadline = board
            .redraw_at()
            .map_or(next_reload, |at| at.min(next_reload));
        let mut wait = deadline.saturating_duration_since(Instant::now());
        for _ in 0..MAX_KEYS_PER_DRAW {
            if board.should_quit() || !event::poll(wait)? {
                break;
            }
            wait = Duration::ZERO;
            let command = match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if !reload_failed {
                        board.clear_error();
                    }
                    board.handle_key(key)
                }
                // Pointer motion is ignored, so it neither redraws nor clears an error.
                Event::Mouse(mouse)
                    if matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp
                            | MouseEventKind::ScrollDown
                            | MouseEventKind::Down(MouseButton::Left)
                    ) =>
                {
                    board.handle_mouse(mouse)
                }
                Event::Resize(..) | Event::FocusGained => {
                    redraw = true;
                    continue;
                }
                _ => continue,
            };
            redraw = true;
            match command {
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
        if board.redraw_at().is_some_and(|at| Instant::now() >= at) {
            redraw = true;
        }
        if Instant::now() >= next_reload {
            match source.reload() {
                Ok(data) => {
                    if reload_failed {
                        board.clear_error();
                        reload_failed = false;
                        redraw = true;
                    }
                    if let Some(data) = data {
                        redraw = true;
                        board.load(data);
                        if let Some(key) = follow.take() {
                            board.select(&key);
                        }
                    }
                }
                Err(e) => {
                    let message = format!("reload failed: {e}");
                    redraw |= board.error.as_ref() != Some(&message);
                    board.show_error(message);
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
    let Some(detail) = board.data.get(key) else {
        return Ok(());
    };
    let started = task_text(detail);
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
