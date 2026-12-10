//! [`Prompt`] draws the floating text field or single-key question used by
//! [`Board`](super::Board) to create, reprioritize, move, and delete tasks. The board routes key
//! presses to the prompt until the user accepts or cancels.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::text_area::TextArea;

/// Width of the modal as a percentage of the board, within the bounds below.
const MODAL_PERCENT: u16 = 50;
const MODAL_MIN_WIDTH: u16 = 30;
const MODAL_MAX_WIDTH: u16 = 72;

/// [`Edit`] is what a key did to a prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// The prompt stays open.
    Editing,
    /// Enter submitted this text, trimmed and never empty, or a key answered a question with
    /// that key as lowercase text.
    Submit(String),
    /// Esc, or `n` on a confirmation, closed the prompt.
    Cancel,
}

/// Body of a confirmation prompt, which takes no text.
const CONFIRM_HINT: &str = "y: yes   n: no";

/// [`Question`] is a prompt answered by a single key instead of text.
struct Question {
    /// The answer keys and what each does, shown as the body.
    hint: &'static str,
    /// Keys that submit, matched without case.
    keys: &'static str,
    /// Also cancels on `n`.
    confirm: bool,
}

/// [`Prompt`] is a label and the text typed after it, or a single-key question.
pub struct Prompt {
    label: String,
    color: Color,
    text: TextArea,
    question: Option<Question>,
}

impl Prompt {
    /// Opens an empty text prompt with the supplied label and border color.
    pub fn new(label: String, color: Color) -> Self {
        Self {
            label,
            color,
            text: TextArea::new(""),
            question: None,
        }
    }

    /// Opens a yes/no question with the supplied label and border color.
    pub fn confirm(label: String, color: Color) -> Self {
        Self::question(label, color, CONFIRM_HINT, "y", true)
    }

    /// Opens a question answered by one of `keys`, which `hint` lists.
    pub fn choose(label: String, color: Color, hint: &'static str, keys: &'static str) -> Self {
        Self::question(label, color, hint, keys, false)
    }

    fn question(
        label: String,
        color: Color,
        hint: &'static str,
        keys: &'static str,
        confirm: bool,
    ) -> Self {
        Self {
            question: Some(Question {
                hint,
                keys,
                confirm,
            }),
            ..Self::new(label, color)
        }
    }

    /// Submits on Enter, cancels on Esc, and hands the text every other key. Enter on blank
    /// text keeps the prompt open. A question submits on one of its keys, cancels on Esc,
    /// and ignores other keys.
    pub fn handle_key(&mut self, key: KeyEvent) -> Edit {
        if let Some(question) = &self.question {
            return match key.code {
                KeyCode::Esc => Edit::Cancel,
                KeyCode::Char(c) if question.keys.contains(c.to_ascii_lowercase()) => {
                    Edit::Submit(c.to_ascii_lowercase().to_string())
                }
                KeyCode::Char('n' | 'N') if question.confirm => Edit::Cancel,
                _ => Edit::Editing,
            };
        }
        match key.code {
            KeyCode::Esc => return Edit::Cancel,
            KeyCode::Enter => {
                let text = self.text.text().trim();
                if !text.is_empty() {
                    return Edit::Submit(text.to_owned());
                }
            }
            _ => {
                self.text.handle_key(key);
            }
        }
        Edit::Editing
    }

    /// Draws the prompt as a floating box centered over `area`, titled by the label, with
    /// the terminal cursor at the text cursor. Text wider than the box wraps, and the box
    /// grows to show all of it. A question shows its answer keys, one line each, in a box
    /// sized to them, and no cursor.
    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let width = match &self.question {
            Some(question) => {
                let widest = question.hint.lines().map(str::width).max().unwrap_or(0);
                // Borders and padding take two columns on each side.
                (widest.max(self.label.width() + 2) + 4) as u16
            }
            None => {
                let width = (u32::from(area.width) * u32::from(MODAL_PERCENT) / 100) as u16;
                width.clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH)
            }
        };
        let width = width.min(area.width);
        // The text leaves its last column free for the cursor past a full row.
        let layout = self
            .text
            .layout(width.saturating_sub(5) as usize, area.height as usize);
        let rows = match &self.question {
            Some(question) => question.hint.lines().count(),
            None => layout.rows.len(),
        };
        let height = (rows as u16 + 2).min(area.height);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(self.color))
            .padding(Padding::horizontal(1))
            .title(
                Line::from(format!(" {} ", self.label))
                    .fg(self.color)
                    .bold(),
            );
        frame.render_widget(Clear, modal);
        if let Some(question) = &self.question {
            frame.render_widget(Paragraph::new(question.hint).block(block), modal);
            return;
        }
        let body = block.inner(modal);
        // Rows past the bottom of a box taller than the board scroll up to keep the cursor.
        let (row, column) = layout.cursor;
        let skip = (row + 1).saturating_sub(body.height as usize);
        let lines: Vec<Line> = layout.rows.into_iter().skip(skip).map(Line::from).collect();
        frame.render_widget(Paragraph::new(lines).block(block), modal);
        let y = body.y + (row - skip) as u16;
        frame.set_cursor_position(Position::new(body.x + column as u16, y));
    }
}
