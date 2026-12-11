//! [`Prompt`] draws the floating text field or single-key question used by
//! [`Board`](super::Board) to create, reprioritize, move, and delete tasks. The board routes key
//! presses to the prompt until the user accepts or cancels.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::task_list::SECTIONS;
use super::text_area::TextArea;
use super::view::TaskRow;
use super::widgets::{priority_name, status_color, status_label};
use super::{Command, TaskEdit};
use crate::task::model::{BoardStatus, Priority, TaskStatus};

/// Width of the modal as a percentage of the board, within the bounds below.
const MODAL_PERCENT: u16 = 50;
const MODAL_MIN_WIDTH: u16 = 30;
const MODAL_MAX_WIDTH: u16 = 72;

/// [`Answer`] tells the board how to finish a prompt. A move still needs a lease check.
pub(super) enum Answer {
    Cancel,
    Apply(Command),
    Move {
        key: String,
        status: TaskStatus,
    },
    /// Save the text being edited in the details panel and stop editing.
    SaveEdit,
    /// Drop the text being edited in the details panel and stop editing.
    DiscardEdit,
}

enum Field {
    Title {
        text: TextArea,
    },
    Question {
        /// The lines listing the answers, as drawn.
        hint: Vec<Line<'static>>,
        answers: Vec<(char, Answer)>,
    },
}

/// [`Choice`] is one answer a menu question offers.
struct Choice {
    /// The key that picks it.
    key: char,
    name: &'static str,
    /// Color of `name`, or `None` for the terminal's default.
    color: Option<Color>,
    answer: Answer,
}

/// [`Prompt`] owns the input and outcome of one interaction until the user answers it.
pub(super) struct Prompt {
    label: String,
    color: Color,
    field: Field,
}

impl Prompt {
    /// Opens a title field for a new task, which always starts in Backlog.
    pub(super) fn new_task() -> Self {
        let status = BoardStatus::Backlog;
        Self {
            label: format!("New task in {}", status_label(status)),
            color: status_color(status),
            field: Field::Title {
                text: TextArea::new(""),
            },
        }
    }

    /// Asks for the priority of `row` using the digits one through four.
    pub(super) fn priority(row: &TaskRow) -> Self {
        let options = Priority::ALL.map(|priority| {
            let key = char::from(b'1' + priority as u8);
            let command = Command::EditTask {
                key: row.key.clone(),
                edit: TaskEdit::Priority(priority),
            };
            Choice {
                key,
                name: priority_name(priority),
                color: None,
                answer: Answer::Apply(command),
            }
        });
        Self::choices(format!("Priority of {}", row.label), row.status, options)
    }

    /// Asks for a status a person can set, listed in the order of the tasks panel's sections
    /// and named in their colors.
    pub(super) fn status(row: &TaskRow) -> Self {
        let options = SECTIONS.iter().filter_map(|&(status, _)| {
            Some(Choice {
                key: move_key(status)?,
                name: status_label(status),
                color: Some(status_color(status)),
                answer: Answer::Move {
                    key: row.key.clone(),
                    status: status.into(),
                },
            })
        });
        Self::choices(format!("Move {}", row.label), row.status, options)
    }

    /// Builds the visible menu, one choice per line, and its accepted answers from the same
    /// options.
    fn choices(
        label: String,
        status: BoardStatus,
        options: impl IntoIterator<Item = Choice>,
    ) -> Self {
        let (hint, answers) = options
            .into_iter()
            .map(|choice| {
                let name = Span::raw(choice.name);
                let name = match choice.color {
                    Some(color) => name.fg(color),
                    None => name,
                };
                let line = Line::from(vec![Span::raw(format!("{}  ", choice.key)), name]);
                (line, (choice.key, choice.answer))
            })
            .unzip();
        Self {
            label,
            color: status_color(status),
            field: Field::Question { hint, answers },
        }
    }

    /// Asks for confirmation and returns `yes` when accepted.
    pub(super) fn confirm(label: String, yes: Answer) -> Self {
        Self {
            label,
            color: Color::Red,
            field: Field::Question {
                hint: vec![Line::from("y: yes   n: no")],
                answers: vec![('y', yes), ('n', Answer::Cancel)],
            },
        }
    }

    /// Asks whether to save edits before leaving them: `y` saves, `n` discards, and Esc
    /// keeps editing.
    pub(super) fn save_changes(label: String) -> Self {
        Self {
            label,
            color: Color::Yellow,
            field: Field::Question {
                hint: vec![Line::from("y: yes   n: no")],
                answers: vec![('y', Answer::SaveEdit), ('n', Answer::DiscardEdit)],
            },
        }
    }

    /// Returns whether keys type into the prompt's text rather than answer it.
    pub(super) fn takes_text(&self) -> bool {
        matches!(self.field, Field::Title { .. })
    }

    /// Returns the answer that closes the prompt, or `None` while input continues.
    pub(super) fn handle_key(&mut self, key: KeyEvent) -> Option<Answer> {
        if key.code == KeyCode::Esc {
            return Some(Answer::Cancel);
        }
        match &mut self.field {
            Field::Question { answers, .. } => {
                let KeyCode::Char(c) = key.code else {
                    return None;
                };
                let index = answers
                    .iter()
                    .position(|(key, _)| key.eq_ignore_ascii_case(&c))?;
                Some(answers.swap_remove(index).1)
            }
            Field::Title { text } if key.code == KeyCode::Enter => {
                let title = text.text().trim();
                (!title.is_empty()).then(|| {
                    Answer::Apply(Command::CreateTask {
                        title: title.to_owned(),
                    })
                })
            }
            Field::Title { text, .. } => {
                text.handle_key(key);
                None
            }
        }
    }

    /// Draws the centered prompt and scrolls its title field to keep the cursor visible.
    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect) {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(self.color))
            .padding(Padding::horizontal(1))
            .title(
                Line::from(format!(" {} ", self.label))
                    .fg(self.color)
                    .bold(),
            );
        match &mut self.field {
            Field::Question { hint, .. } => {
                let widest = hint.iter().map(Line::width).max().unwrap_or(0);
                let width = widest.max(self.label.width() + 2) + 4;
                let body = draw_box(frame, area, block, width, hint.len());
                frame.render_widget(Paragraph::new(hint.clone()), body);
            }
            Field::Title { text, .. } => {
                let width = (u32::from(area.width) * u32::from(MODAL_PERCENT) / 100) as u16;
                let width = width
                    .clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH)
                    .min(area.width);
                // Borders, padding and the cursor past a full line take five columns.
                let layout = text.layout(
                    usize::from(width.saturating_sub(5)),
                    usize::from(area.height),
                );
                let body = draw_box(frame, area, block, usize::from(width), layout.rows.len());
                if body.is_empty() {
                    return;
                }
                let (row, column) = layout.cursor;
                let skip = (row + 1).saturating_sub(usize::from(body.height));
                let lines: Vec<Line> = layout
                    .rows
                    .into_iter()
                    .skip(skip)
                    .take(usize::from(body.height))
                    .map(Line::from)
                    .collect();
                frame.render_widget(Paragraph::new(lines), body);
                let column = column.min(usize::from(body.width - 1)) as u16;
                frame.set_cursor_position(Position::new(
                    body.x + column,
                    body.y + (row - skip) as u16,
                ));
            }
        }
    }
}

/// Returns the key that moves a task to `status`, or `None` for active, which only claiming a
/// task sets.
fn move_key(status: BoardStatus) -> Option<char> {
    match status {
        BoardStatus::InReview => Some('v'),
        BoardStatus::Active => None,
        BoardStatus::Ready => Some('r'),
        BoardStatus::Blocked => Some('l'),
        BoardStatus::Backlog => Some('b'),
        BoardStatus::Done => Some('d'),
        BoardStatus::Canceled => Some('x'),
    }
}

/// Clears and draws the centered border, returning the area available for its contents.
fn draw_box(frame: &mut Frame, area: Rect, block: Block<'_>, width: usize, rows: usize) -> Rect {
    let width = width.min(usize::from(area.width)) as u16;
    let height = (rows + 2).min(usize::from(area.height)) as u16;
    let modal = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let body = block.inner(modal);
    frame.render_widget(Clear, modal);
    frame.render_widget(block, modal);
    body
}
