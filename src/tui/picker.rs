//! [`Picker`] is the checklist the details panel opens to choose what a task depends on or
//! blocks. Typing filters it by ID or title, the arrows move through it, Enter links or
//! unlinks the highlighted task at once, Tab switches between the two lists, and Esc closes
//! it. A task that would close a loop of dependencies shows but cannot be picked.

use std::collections::{HashMap, HashSet};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};

use super::Command;
use super::prompt::draw_box;
use super::text_area::TextArea;
use super::view::{TaskDetail, TaskRow};
use super::widgets::{FOCUS, MUTED, SELECTED, task_row};

/// Keys the picker shows in its bottom border.
const HINT: &str = " ↑↓: move  Enter: toggle  Tab: switch  Esc: done ";
/// Width of the picker as a percentage of the board, within the bounds below.
const WIDTH_PERCENT: u16 = 60;
const MIN_WIDTH: u16 = 40;
const MAX_WIDTH: u16 = 90;
/// Columns the check mark and its space take before each task.
const MARK_WIDTH: usize = 4;

/// [`Step`] is what a key or click in the picker asks of the board.
pub(super) enum Step {
    /// Keep the picker open.
    Stay,
    /// Close the picker.
    Done,
    /// Make this change and keep the picker open.
    Apply(Command),
}

/// [`Choice`] is a task the picker lists, whether it is linked on the list being edited, and
/// whether linking it would close a loop.
struct Choice<'a> {
    row: &'a TaskRow,
    linked: bool,
    loops: bool,
}

/// [`Picker`] is the open checklist for the task with key `key`.
pub(super) struct Picker {
    key: String,
    label: String,
    /// Whether it edits the tasks this one blocks, rather than those it depends on.
    blocking: bool,
    query: TextArea,
    /// Index of the highlighted task among those matching the query.
    cursor: usize,
    /// Where the tasks were drawn at the last render and the first one shown, which clicks
    /// map onto.
    list: Rect,
    offset: usize,
}

impl Picker {
    /// Opens the checklist for what `detail` depends on, or with `blocking` what it blocks.
    pub fn new(detail: &TaskDetail, blocking: bool) -> Self {
        Self {
            key: detail.row.key.clone(),
            label: detail.row.label.clone(),
            blocking,
            query: TextArea::new(""),
            cursor: 0,
            list: Rect::default(),
            offset: 0,
        }
    }

    /// Applies a key: arrows move, Enter toggles the highlighted task, Tab switches lists, Esc
    /// closes, and anything else edits the query. `rows` are the board's tasks in display
    /// order and `data` their details.
    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Step {
        let count = self.choices(rows, data).len();
        match key.code {
            KeyCode::Esc => return Step::Done,
            KeyCode::Tab | KeyCode::BackTab => self.blocking = !self.blocking,
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(count.saturating_sub(1)),
            KeyCode::Enter => return self.toggle(rows, data),
            _ => {
                if self.query.handle_key(key) {
                    self.cursor = 0;
                }
            }
        }
        Step::Stay
    }

    /// Toggles the task drawn at `position`, if any.
    pub fn click(
        &mut self,
        position: Position,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Step {
        if !self.list.contains(position) {
            return Step::Stay;
        }
        let index = self.offset + usize::from(position.y - self.list.y);
        if index >= self.choices(rows, data).len() {
            return Step::Stay;
        }
        self.cursor = index;
        self.toggle(rows, data)
    }

    /// Returns the change linking or unlinking the highlighted task, unless it would close a
    /// loop.
    fn toggle(&self, rows: &[&TaskRow], data: &HashMap<String, TaskDetail>) -> Step {
        let choices = self.choices(rows, data);
        let Some(choice) = choices.get(self.cursor).filter(|c| !c.loops) else {
            return Step::Stay;
        };
        let picked = choice.row.key.clone();
        let (key, depends_on) = if self.blocking {
            (picked, self.key.clone())
        } else {
            (self.key.clone(), picked)
        };
        Step::Apply(if choice.linked {
            Command::Unlink { key, depends_on }
        } else {
            Command::Link { key, depends_on }
        })
    }

    /// Returns the tasks matching the query, in `rows` order, leaving out the task itself.
    fn choices<'a>(
        &self,
        rows: &[&'a TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Vec<Choice<'a>> {
        let query = self.query.text().trim().to_lowercase();
        let linked: HashSet<&str> = data
            .get(&self.key)
            .map(|detail| {
                let side = if self.blocking {
                    &detail.blocking
                } else {
                    &detail.dependencies
                };
                side.iter().map(|row| row.key.as_str()).collect()
            })
            .unwrap_or_default();
        let loops = loops(&self.key, self.blocking, data);
        rows.iter()
            .filter(|row| row.key != self.key)
            .filter(|row| {
                row.label.to_lowercase().contains(&query)
                    || row.title.to_lowercase().contains(&query)
            })
            .map(|&row| Choice {
                row,
                linked: linked.contains(row.key.as_str()),
                loops: loops.contains(&row.key),
            })
            .collect()
    }

    /// Draws the picker centered in `area`, keeping the highlighted task in view.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) {
        let choices = self.choices(rows, data);
        self.cursor = self.cursor.min(choices.len().saturating_sub(1));
        let relation = if self.blocking {
            "is blocking"
        } else {
            "depends on"
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(FOCUS))
            .padding(Padding::horizontal(1))
            .title(Line::from(format!(" {} {relation} ", self.label)).fg(FOCUS).bold())
            .title_bottom(Line::from(HINT).fg(MUTED));
        let width = (u32::from(area.width) * u32::from(WIDTH_PERCENT) / 100) as u16;
        let width = width.clamp(MIN_WIDTH, MAX_WIDTH).min(area.width);
        // The borders and query take three rows, and the list at most half the board.
        let shown = choices.len().clamp(1, usize::from(area.height / 2).max(1));
        let body = draw_box(frame, area, block, usize::from(width), 1 + shown);
        if body.height < 2 {
            return;
        }
        let room = usize::from(body.width);
        let query = self.query.layout(room.saturating_sub(2), 1);
        frame.render_widget(
            Paragraph::new(format!("> {}", query.rows.concat())),
            Rect { height: 1, ..body },
        );
        frame.set_cursor_position(Position::new(
            body.x + (2 + query.cursor.1).min(room.saturating_sub(1)) as u16,
            body.y,
        ));

        self.list = Rect {
            y: body.y + 1,
            height: body.height - 1,
            ..body
        };
        let page = usize::from(self.list.height);
        self.offset = self
            .offset
            .clamp((self.cursor + 1).saturating_sub(page), self.cursor);
        let lines: Vec<Line> = if choices.is_empty() {
            vec![Line::from("No tasks match").fg(MUTED)]
        } else {
            choices
                .iter()
                .enumerate()
                .skip(self.offset)
                .take(page)
                .map(|(i, choice)| choice_line(choice, room, i == self.cursor))
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), self.list);
    }
}

/// Draws a choice `width` columns wide: its check mark, then the task as the tasks panel draws
/// it, grey when linking it would close a loop, and on `highlighted` the cursor's background
/// across the whole line.
fn choice_line(choice: &Choice, width: usize, highlighted: bool) -> Line<'static> {
    let mark = match (choice.linked, choice.loops) {
        (true, _) => "[x] ",
        (false, true) => "[-] ",
        (false, false) => "[ ] ",
    };
    let row = task_row(choice.row, width.saturating_sub(MARK_WIDTH) as u16, 0);
    let mut spans = vec![Span::raw(mark)];
    spans.extend(row.spans);
    if choice.loops && !choice.linked {
        for span in &mut spans {
            span.style = Style::new().fg(MUTED);
        }
    }
    let used: usize = spans.iter().map(Span::width).sum();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    if highlighted {
        for span in &mut spans {
            span.style = span.style.bg(SELECTED);
        }
    }
    Line::from(spans)
}

/// Returns the keys of the tasks that linking to the task with key `key` would close a loop
/// with: for what it depends on, the tasks that already depend on it, however indirectly;
/// for what it blocks, the tasks it already depends on.
fn loops(key: &str, blocking: bool, data: &HashMap<String, TaskDetail>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut stack = vec![key.to_owned()];
    while let Some(next) = stack.pop() {
        let Some(detail) = data.get(&next) else {
            continue;
        };
        let onward = if blocking {
            &detail.dependencies
        } else {
            &detail.blocking
        };
        for row in onward {
            if seen.insert(row.key.clone()) {
                stack.push(row.key.clone());
            }
        }
    }
    seen
}
