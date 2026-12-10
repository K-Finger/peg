//! [`Prompt`] draws the floating text field or yes/no question used by [`Board`](super::Board)
//! for task creation and deletion. The board routes key presses to the prompt until the user
//! accepts or cancels.

use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Width of the modal as a percentage of the board, within the bounds below.
const MODAL_PERCENT: u16 = 50;
const MODAL_MIN_WIDTH: u16 = 30;
const MODAL_MAX_WIDTH: u16 = 72;

/// [`Edit`] is what a key did to a prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// The prompt stays open.
    Editing,
    /// Enter submitted this text, trimmed and never empty, or `y` answered a confirmation
    /// with empty text.
    Submit(String),
    /// Esc, or `n` on a confirmation, closed the prompt.
    Cancel,
}

/// Body of a confirmation prompt, which takes no text.
const CONFIRM_HINT: &str = "y: yes   n: no";

/// [`Prompt`] is a label and the text typed after it, or a yes/no question.
pub struct Prompt {
    label: String,
    color: Color,
    text: String,
    /// Answers with `y` or `n` instead of taking text.
    confirm: bool,
}

impl Prompt {
    /// Opens an empty text prompt with the supplied label and border color.
    pub fn new(label: String, color: Color) -> Self {
        Self {
            label,
            color,
            text: String::new(),
            confirm: false,
        }
    }

    /// Opens a yes/no question with the supplied label and border color.
    pub fn confirm(label: String, color: Color) -> Self {
        Self {
            confirm: true,
            ..Self::new(label, color)
        }
    }

    /// Types, deletes, submits, or cancels. Enter on blank text keeps the prompt open. A
    /// confirmation submits on `y`, cancels on `n` or Esc, and ignores other keys.
    pub fn handle_key(&mut self, code: KeyCode) -> Edit {
        if self.confirm {
            return match code {
                KeyCode::Char('y' | 'Y') => Edit::Submit(String::new()),
                KeyCode::Char('n' | 'N') | KeyCode::Esc => Edit::Cancel,
                _ => Edit::Editing,
            };
        }
        match code {
            KeyCode::Esc => return Edit::Cancel,
            KeyCode::Enter => {
                let text = self.text.trim();
                if !text.is_empty() {
                    return Edit::Submit(text.to_owned());
                }
            }
            KeyCode::Backspace => {
                self.text.pop();
            }
            KeyCode::Char(c) => self.text.push(c),
            _ => {}
        }
        Edit::Editing
    }

    /// Draws the prompt as a floating box centered over `area`, titled by the label, with
    /// the terminal cursor after the text. Text wider than the box shows its end. A
    /// confirmation shows its answer keys and no cursor.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let width = ((u32::from(area.width) * u32::from(MODAL_PERCENT) / 100) as u16)
            .clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH)
            .min(area.width);
        let height = 3.min(area.height);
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
        if self.confirm {
            frame.render_widget(Paragraph::new(CONFIRM_HINT).block(block), modal);
            return;
        }
        let body = block.inner(modal);
        let room = body.width.saturating_sub(1) as usize;
        let shown = tail_columns(&self.text, room);
        frame.render_widget(Paragraph::new(shown).block(block), modal);
        frame.set_cursor_position(Position::new(body.x + shown.width() as u16, body.y));
    }
}

/// Returns the longest suffix of `text` that fits in `width` columns.
fn tail_columns(text: &str, width: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices().rev() {
        used += c.width().unwrap_or(0);
        if used > width {
            return &text[i + c.len_utf8()..];
        }
    }
    text
}
