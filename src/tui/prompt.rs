//! [`Prompt`] draws the floating text field or single-key question used by
//! [`Board`](super::Board) for task creation, editing, and deletion. The board routes key presses
//! to the prompt until the user accepts or cancels.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Width of the modal as a percentage of the board, within the bounds below.
const MODAL_PERCENT: u16 = 50;
const MODAL_MIN_WIDTH: u16 = 30;
const MODAL_MAX_WIDTH: u16 = 72;
/// Most text lines a multi-line prompt shows before scrolling to its end.
const MAX_LINES: u16 = 8;

/// [`Edit`] is what a key did to a prompt.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// The prompt stays open.
    Editing,
    /// Enter submitted this text, trimmed and empty only when the prompt allows it, or a key
    /// answered a question with that key as lowercase text.
    Submit(String),
    /// Esc, or `n` on a confirmation, closed the prompt.
    Cancel,
}

/// Body of a confirmation prompt, which takes no text.
const CONFIRM_HINT: &str = "y: yes   n: no";
/// Bottom border of a multi-line prompt.
const MULTILINE_HINT: &str = " Enter: save   Alt+Enter: new line   Esc: cancel ";

/// [`Mode`] is what a prompt accepts.
enum Mode {
    /// Typed text. `required` keeps blank text from submitting; `multiline` lets Alt+Enter
    /// and Ctrl+J start a new line.
    Text { required: bool, multiline: bool },
    /// One of `keys`, listed by `hint`. A confirmation also cancels on `n`.
    Keys {
        hint: &'static str,
        keys: &'static str,
        confirm: bool,
    },
}

/// [`Prompt`] is a label and the text typed after it, or a single-key question.
pub struct Prompt {
    label: String,
    color: Color,
    text: String,
    mode: Mode,
}

impl Prompt {
    /// Opens an empty one-line text prompt with the supplied label and border color.
    pub fn new(label: String, color: Color) -> Self {
        Self::edit(label, color, String::new())
    }

    /// Opens a one-line text prompt holding `text`, which blank text cannot replace.
    pub fn edit(label: String, color: Color, text: String) -> Self {
        Self {
            label,
            color,
            text,
            mode: Mode::Text {
                required: true,
                multiline: false,
            },
        }
    }

    /// Opens a multi-line text prompt holding `text`. Submitting blank text clears it.
    pub fn multiline(label: String, color: Color, text: String) -> Self {
        Self {
            mode: Mode::Text {
                required: false,
                multiline: true,
            },
            ..Self::edit(label, color, text)
        }
    }

    /// Opens a yes/no question with the supplied label and border color.
    pub fn confirm(label: String, color: Color) -> Self {
        Self::keys(label, color, CONFIRM_HINT, "y", true)
    }

    /// Opens a question answered by one of `keys`, which `hint` lists.
    pub fn choose(label: String, color: Color, hint: &'static str, keys: &'static str) -> Self {
        Self::keys(label, color, hint, keys, false)
    }

    fn keys(
        label: String,
        color: Color,
        hint: &'static str,
        keys: &'static str,
        confirm: bool,
    ) -> Self {
        Self {
            mode: Mode::Keys {
                hint,
                keys,
                confirm,
            },
            ..Self::new(label, color)
        }
    }

    /// Types, deletes, submits, or cancels. Enter on blank text keeps a required prompt open.
    /// A question submits on one of its keys, cancels on Esc, and ignores other keys.
    pub fn handle_key(&mut self, key: KeyEvent) -> Edit {
        let (required, multiline) = match self.mode {
            Mode::Text {
                required,
                multiline,
            } => (required, multiline),
            Mode::Keys { keys, confirm, .. } => {
                return match key.code {
                    KeyCode::Esc => Edit::Cancel,
                    KeyCode::Char(c) if keys.contains(c.to_ascii_lowercase()) => {
                        Edit::Submit(c.to_ascii_lowercase().to_string())
                    }
                    KeyCode::Char('n' | 'N') if confirm => Edit::Cancel,
                    _ => Edit::Editing,
                };
            }
        };
        // Terminals send Ctrl+J for a newline where they cannot report Alt+Enter.
        let newline = (key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::ALT))
            || (key.code == KeyCode::Char('j') && key.modifiers.contains(KeyModifiers::CONTROL));
        match key.code {
            _ if newline => {
                if multiline {
                    self.text.push('\n');
                }
            }
            KeyCode::Esc => return Edit::Cancel,
            KeyCode::Enter => {
                let text = self.text.trim();
                if !(required && text.is_empty()) {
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
    /// the terminal cursor after the text. Text wider or taller than the box shows its end.
    /// A question shows its answer keys and no cursor.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let width = ((u32::from(area.width) * u32::from(MODAL_PERCENT) / 100) as u16)
            .clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH)
            .min(area.width);
        let rows: Vec<&str> = self.text.split('\n').collect();
        let multiline = matches!(
            self.mode,
            Mode::Text {
                multiline: true,
                ..
            }
        );
        let text_height = if multiline {
            (rows.len() as u16).clamp(1, MAX_LINES)
        } else {
            1
        };
        let height = (text_height + 2).min(area.height);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(self.color))
            .padding(Padding::horizontal(1))
            .title(
                Line::from(format!(" {} ", self.label))
                    .fg(self.color)
                    .bold(),
            );
        if multiline {
            block = block.title_bottom(Line::from(MULTILINE_HINT).fg(Color::DarkGray));
        }
        frame.render_widget(Clear, modal);
        if let Mode::Keys { hint, .. } = self.mode {
            frame.render_widget(Paragraph::new(hint).block(block), modal);
            return;
        }
        let body = block.inner(modal);
        let room = body.width.saturating_sub(1) as usize;
        let skip = rows.len().saturating_sub(body.height.max(1) as usize);
        let shown: Vec<&str> = rows[skip..]
            .iter()
            .map(|row| tail_columns(row, room))
            .collect();
        let last = shown.last().copied().unwrap_or_default();
        let cursor_y = body.y + (shown.len() as u16).saturating_sub(1);
        let lines: Vec<Line> = shown.into_iter().map(Line::from).collect();
        frame.render_widget(Paragraph::new(lines).block(block), modal);
        frame.set_cursor_position(Position::new(body.x + last.width() as u16, cursor_y));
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
