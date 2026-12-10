//! [`TextArea`] is the plain multi-line text box the board edits a task's description and
//! criteria in. It wraps text to its width, keeps the cursor in view, and moves by the rows
//! the user sees. Anything fancier is what `E` and the user's own editor are for.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::widgets::FOCUS;

/// Background inside the box: a dark grey that sets the text apart from the panel.
const FILL: Color = Color::Indexed(236);

/// [`Row`] is one wrapped line on screen: the bytes `start..end` of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    start: usize,
    end: usize,
    /// Whether the row ends its line of text, so the cursor may sit at `end`.
    last: bool,
}

/// [`TextArea`] is editable text with a cursor and a scroll position.
#[derive(Debug, Clone, Default)]
pub struct TextArea {
    text: String,
    /// Byte offset of the cursor in `text`, always on a character boundary.
    cursor: usize,
    /// Column that Up and Down aim for, kept across a run of vertical moves.
    goal: Option<usize>,
    /// First row drawn.
    scroll: usize,
    /// Text width from the last draw, which moves wrap to.
    width: usize,
    /// Text height from the last draw, which PgUp and PgDn move by.
    height: usize,
}

impl TextArea {
    /// Holds `text` with the cursor at its end.
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
            width: 80,
            height: 10,
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Edits the text or moves the cursor. Returns false for a key it does not use, such as
    /// Tab or Esc, so the caller can.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let vertical = matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
        );
        if !vertical {
            self.goal = None;
        }
        match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.insert(c),
            KeyCode::Enter => self.insert('\n'),
            KeyCode::Backspace => {
                if let Some(start) = self.previous() {
                    self.text.drain(start..self.cursor);
                    self.cursor = start;
                }
            }
            KeyCode::Delete => {
                if let Some(end) = self.next() {
                    self.text.drain(self.cursor..end);
                }
            }
            KeyCode::Left => self.cursor = self.previous().unwrap_or(self.cursor),
            KeyCode::Right => self.cursor = self.next().unwrap_or(self.cursor),
            KeyCode::Home => self.cursor = self.rows()[self.row()].start,
            KeyCode::End => self.cursor = self.row_end(self.rows()[self.row()]),
            KeyCode::Up => self.move_rows(-1),
            KeyCode::Down => self.move_rows(1),
            KeyCode::PageUp => self.move_rows(-(self.height.max(1) as isize)),
            KeyCode::PageDown => self.move_rows(self.height.max(1) as isize),
            _ => return false,
        }
        true
    }

    /// Draws the text in a box titled `title` into `area`, filled grey inside its border, with
    /// the terminal cursor at the text cursor while `focused`.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, title: &str, focused: bool) {
        let color = if focused { FOCUS } else { Color::DarkGray };
        let border = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(color))
            .title(Line::from(format!(" {title} ")).fg(color).bold());
        let inside = border.inner(area);
        frame.render_widget(border, area);
        let fill = Block::new()
            .style(Style::new().bg(FILL))
            .padding(Padding::horizontal(1));
        let body = fill.inner(inside);
        // One column stays free so the cursor fits after a full row.
        self.width = body.width.saturating_sub(1).max(1) as usize;
        self.height = body.height.max(1) as usize;
        let rows = self.rows();
        let row = self.row_in(&rows);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + self.height {
            self.scroll = row + 1 - self.height;
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(1));
        let lines: Vec<Line> = rows[self.scroll..]
            .iter()
            .take(self.height)
            .map(|r| Line::from(self.text[r.start..r.end].to_owned()))
            .collect();
        frame.render_widget(Paragraph::new(lines).block(fill), inside);
        if focused && body.height > 0 {
            let column = self.text[rows[row].start..self.cursor].width() as u16;
            let y = body.y + (row - self.scroll) as u16;
            frame.set_cursor_position(Position::new(body.x + column, y));
        }
    }

    fn insert(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    /// Returns the start of the character before the cursor.
    fn previous(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
    }

    /// Returns the end of the character after the cursor.
    fn next(&self) -> Option<usize> {
        let c = self.text[self.cursor..].chars().next()?;
        Some(self.cursor + c.len_utf8())
    }

    /// Moves the cursor `by` rows, keeping the column it started a run of moves at.
    fn move_rows(&mut self, by: isize) {
        let rows = self.rows();
        let row = self.row_in(&rows);
        let goal = *self
            .goal
            .get_or_insert_with(|| self.text[rows[row].start..self.cursor].width());
        let target = row.saturating_add_signed(by).min(rows.len() - 1);
        let target = rows[target];
        let mut cursor = target.start;
        let mut used = 0;
        for (i, c) in self.text[target.start..self.row_end(target)].char_indices() {
            let width = c.width().unwrap_or(0);
            if used + width > goal {
                break;
            }
            used += width;
            cursor = target.start + i + c.len_utf8();
        }
        self.cursor = cursor;
    }

    /// Returns the furthest the cursor can go on `row`: its end on the last row of a line,
    /// otherwise before its last character, since the end belongs to the next row.
    fn row_end(&self, row: Row) -> usize {
        if row.last {
            row.end
        } else {
            self.text[row.start..row.end]
                .char_indices()
                .next_back()
                .map_or(row.start, |(i, _)| row.start + i)
        }
    }

    /// Returns the index of the row holding the cursor.
    fn row(&self) -> usize {
        self.row_in(&self.rows())
    }

    fn row_in(&self, rows: &[Row]) -> usize {
        rows.iter()
            .rposition(|r| r.start <= self.cursor && (self.cursor < r.end || r.last))
            .unwrap_or(0)
    }

    /// Wraps the text into rows of at most `width` columns, breaking after the last space
    /// that fits, or mid-word when a word is wider than a row.
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut line_start = 0;
        for line in self.text.split('\n') {
            let line_end = line_start + line.len();
            let mut start = line_start;
            loop {
                let mut end = start;
                let mut used = 0;
                for (i, c) in self.text[start..line_end].char_indices() {
                    let width = c.width().unwrap_or(0);
                    if used + width > self.width && end > start {
                        break;
                    }
                    used += width;
                    end = start + i + c.len_utf8();
                }
                if end >= line_end {
                    rows.push(Row {
                        start,
                        end: line_end,
                        last: true,
                    });
                    break;
                }
                // Break after the last space that fits, keeping words whole.
                if let Some(space) = self.text[start..end].rfind(' ')
                    && space > 0
                {
                    end = start + space + 1;
                }
                rows.push(Row {
                    start,
                    end,
                    last: false,
                });
                start = end;
            }
            line_start = line_end + 1;
        }
        rows
    }
}
