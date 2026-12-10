//! [`Prompt`] draws the floating text field or single-key question used by
//! [`Board`](super::Board) to create, rename, reprioritize, move, and delete tasks. The board
//! routes key presses to the prompt until the user accepts or cancels.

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
    text: String,
    /// Byte offset of the cursor in `text`, always on a character boundary.
    cursor: usize,
    question: Option<Question>,
}

impl Prompt {
    /// Opens an empty text prompt with the supplied label and border color.
    pub fn new(label: String, color: Color) -> Self {
        Self::edit(label, color, String::new())
    }

    /// Opens a text prompt holding `text`, with the cursor at its end.
    pub fn edit(label: String, color: Color, text: String) -> Self {
        Self {
            label,
            color,
            cursor: text.len(),
            text,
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

    /// Types at the cursor, moves it, deletes around it, submits, or cancels. Enter on blank
    /// text keeps the prompt open. A question submits on one of its keys, cancels on Esc,
    /// and ignores other keys.
    pub fn handle_key(&mut self, code: KeyCode) -> Edit {
        if let Some(question) = &self.question {
            return match code {
                KeyCode::Esc => Edit::Cancel,
                KeyCode::Char(c) if question.keys.contains(c.to_ascii_lowercase()) => {
                    Edit::Submit(c.to_ascii_lowercase().to_string())
                }
                KeyCode::Char('n' | 'N') if question.confirm => Edit::Cancel,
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
                if let Some(start) = self.previous_boundary() {
                    self.text.drain(start..self.cursor);
                    self.cursor = start;
                }
            }
            KeyCode::Delete => {
                if let Some(end) = self.next_boundary() {
                    self.text.drain(self.cursor..end);
                }
            }
            KeyCode::Left => self.cursor = self.previous_boundary().unwrap_or(self.cursor),
            KeyCode::Right => self.cursor = self.next_boundary().unwrap_or(self.cursor),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Char(c) => {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            _ => {}
        }
        Edit::Editing
    }

    /// Returns the start of the character before the cursor.
    fn previous_boundary(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
    }

    /// Returns the end of the character after the cursor.
    fn next_boundary(&self) -> Option<usize> {
        let c = self.text[self.cursor..].chars().next()?;
        Some(self.cursor + c.len_utf8())
    }

    /// Draws the prompt as a floating box centered over `area`, titled by the label, with
    /// the terminal cursor at the text cursor. Text wider than the box scrolls to keep the
    /// cursor in view. A question shows its answer keys, one line each, in a box sized to
    /// them, and no cursor.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let (width, height) = match &self.question {
            Some(question) => {
                let widest = question.hint.lines().map(str::width).max().unwrap_or(0);
                // Borders and padding take two columns on each side.
                let width = (widest.max(self.label.width() + 2) + 4) as u16;
                (width, question.hint.lines().count() as u16 + 2)
            }
            None => {
                let width = (u32::from(area.width) * u32::from(MODAL_PERCENT) / 100) as u16;
                (width.clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH), 3)
            }
        };
        let (width, height) = (width.min(area.width), height.min(area.height));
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
        let room = body.width.saturating_sub(1) as usize;
        let before = tail_columns(&self.text[..self.cursor], room);
        let after = head_columns(&self.text[self.cursor..], room - before.width());
        let shown = format!("{before}{after}");
        frame.render_widget(Paragraph::new(shown).block(block), modal);
        frame.set_cursor_position(Position::new(body.x + before.width() as u16, body.y));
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

/// Returns the longest prefix of `text` that fits in `width` columns.
fn head_columns(text: &str, width: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += c.width().unwrap_or(0);
        if used > width {
            return &text[..i];
        }
    }
    text
}
