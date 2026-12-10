//! [`TextArea`] is the plain multi-line text the board edits a task's description and
//! criteria as. It wraps to a width, moves by the rows the user sees, and hands its rows and
//! cursor to the details panel, which draws them in the same boxes it always does. Anything
//! fancier is what `E` and the user's own editor are for.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// [`Layout`] is the text wrapped for drawing: its rows and the cursor's row and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub rows: Vec<String>,
    pub cursor: (usize, usize),
}

/// [`Row`] is one wrapped line on screen: the bytes `start..end` of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    start: usize,
    end: usize,
    /// Whether the row ends its line of text, so the cursor may sit at `end`.
    last: bool,
}

/// [`TextArea`] is editable text with a cursor.
#[derive(Debug, Clone, Default)]
pub struct TextArea {
    text: String,
    /// Byte offset of the cursor in `text`, always on a character boundary.
    cursor: usize,
    /// Column that Up and Down aim for, kept across a run of vertical moves.
    goal: Option<usize>,
    /// Width from the last layout, which moves wrap to.
    width: usize,
    /// Rows PgUp and PgDn move, from the last layout.
    page: usize,
}

impl TextArea {
    /// Holds `text` with the cursor at its end.
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            cursor: text.len(),
            width: 80,
            page: 10,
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
            KeyCode::Home => self.cursor = self.current_row().start,
            KeyCode::End => self.cursor = self.row_end(self.current_row()),
            KeyCode::Up => self.move_rows(-1),
            KeyCode::Down => self.move_rows(1),
            KeyCode::PageUp => self.move_rows(-(self.page as isize)),
            KeyCode::PageDown => self.move_rows(self.page as isize),
            _ => return false,
        }
        true
    }

    /// Wraps the text to `width` columns, which later moves keep to, and returns its rows
    /// with the cursor's row and column. The cursor can sit one column past a full row, so
    /// the caller leaves that column free. `page` is how many rows PgUp and PgDn move.
    pub fn layout(&mut self, width: usize, page: usize) -> Layout {
        self.width = width.max(1);
        self.page = page.max(1);
        let rows = self.rows();
        let row = self.row_in(&rows);
        Layout {
            cursor: (row, self.text[rows[row].start..self.cursor].width()),
            rows: rows
                .iter()
                .map(|r| self.text[r.start..r.end].to_owned())
                .collect(),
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

    /// Returns the wrapped row holding the cursor.
    fn current_row(&self) -> Row {
        let rows = self.rows();
        rows[self.row_in(&rows)]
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
