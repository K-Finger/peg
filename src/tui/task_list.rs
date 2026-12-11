//! `task_list.rs` is the `[1]` Tasks panel. [`TaskList`] groups `TaskRow`s into collapsible
//! status sections. `cli::board` builds the rows.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::ListState;

use super::Motion;
use super::widgets::{
    MARKED, MARKED_SELECTED, SELECTED, panel, render_rows, status_color, status_label, task_row,
};
use crate::task::model::BoardStatus;

pub use super::view::{TaskLink, TaskRow};

/// Indent of task rows under their section header.
const ROW_INDENT: u16 = 3;

/// Status sections in display order, with whether each starts collapsed.
pub(super) const SECTIONS: [(BoardStatus, bool); 7] = [
    (BoardStatus::InReview, false),
    (BoardStatus::Active, false),
    (BoardStatus::Ready, false),
    (BoardStatus::Blocked, false),
    (BoardStatus::Backlog, false),
    (BoardStatus::Done, false),
    (BoardStatus::Canceled, true),
];

/// [`Section`] holds the rows of one status and whether they are hidden.
struct Section {
    status: BoardStatus,
    rows: Vec<TaskRow>,
    collapsed: bool,
}

impl Section {
    /// Counts the header and the task rows it exposes.
    fn height(&self) -> usize {
        if self.collapsed {
            1
        } else {
            1 + self.rows.len()
        }
    }
}

/// [`TaskList`] is the state of the tasks panel.
pub struct TaskList {
    sections: Vec<Section>,
    state: ListState,
    /// Keys of the tasks drawn in [`MARKED`] blue, as while editing a task's links.
    marked: Vec<String>,
    /// Inside of the panel at its last render, which `click` maps clicks in.
    body: Rect,
}

impl TaskList {
    /// Groups `rows` into non-empty status sections and selects the first task.
    pub fn new(rows: Vec<TaskRow>) -> Self {
        let sections = group(rows, &[]);
        let cursor = sections
            .iter()
            .position(|s| !s.collapsed)
            .map(|s| s + 1)
            .unwrap_or(0);
        Self {
            sections,
            state: ListState::default().with_selected(Some(cursor)),
            marked: Vec::new(),
            body: Rect::default(),
        }
    }

    /// Replaces the rows, keeping collapsed sections and the cursor on the same task or
    /// header. When that entry is gone, the cursor keeps its index.
    pub fn set_rows(&mut self, rows: Vec<TaskRow>) {
        let sections = group(rows, &self.sections);
        let cursor = self.state.selected().unwrap_or(0);
        let anchor = match entry_at(&self.sections, cursor) {
            Some((s, 0)) => sections
                .iter()
                .position(|section| section.status == self.sections[s].status)
                .map(|s| (s, 0)),
            Some((s, line)) => find_row(&sections, &self.sections[s].rows[line - 1].key)
                .filter(|&(s, _)| !sections[s].collapsed),
            None => None,
        };
        self.sections = sections;
        self.state.select(Some(match anchor {
            Some((s, line)) => height(&self.sections[..s]) + line,
            None => cursor.min(height(&self.sections).saturating_sub(1)),
        }));
    }

    /// Selects the task with key `key`, expanding its section. Returns false when no row
    /// has it.
    pub fn select(&mut self, key: &str) -> bool {
        let Some((s, line)) = find_row(&self.sections, key) else {
            return false;
        };
        self.sections[s].collapsed = false;
        self.state.select(Some(height(&self.sections[..s]) + line));
        true
    }

    /// Returns the selected task, or `None` on a section header.
    pub fn selected(&self) -> Option<&TaskRow> {
        let (s, line) = entry_at(&self.sections, self.state.selected()?)?;
        self.sections[s].rows.get(line.checked_sub(1)?)
    }

    /// Moves the cursor over sections and rows, staying put at either end.
    pub fn move_cursor(&mut self, motion: Motion) {
        let last = height(&self.sections).saturating_sub(1);
        let cursor = self.state.selected().unwrap_or(0);
        self.state.select(Some(match motion {
            Motion::Next => (cursor + 1).min(last),
            Motion::Previous => cursor.saturating_sub(1),
            Motion::First => 0,
            Motion::Last => last,
        }));
    }

    /// Draws the tasks with keys in `keys` in [`MARKED`] blue from the next render on.
    pub fn mark(&mut self, keys: Vec<String>) {
        self.marked = keys;
    }

    /// Moves the cursor to the line drawn at `position`. Returns false when that is no line
    /// of the panel.
    pub fn click(&mut self, position: Position) -> bool {
        if !self.body.contains(position) {
            return false;
        }
        let index = self.state.offset() + usize::from(position.y - self.body.y);
        if index >= height(&self.sections) {
            return false;
        }
        self.state.select(Some(index));
        true
    }

    /// Toggles the section under the cursor and moves the cursor to its header.
    pub fn toggle_section(&mut self) {
        let cursor = self.state.selected().unwrap_or(0);
        let Some((s, line)) = entry_at(&self.sections, cursor) else {
            return;
        };
        self.sections[s].collapsed = !self.sections[s].collapsed;
        self.state.select(Some(cursor - line));
    }

    /// Draws the panel into `area`, scrolling so the cursor stays visible.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = panel("[1]-Tasks", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.body = body;
        let is_marked = |row: &TaskRow| self.marked.contains(&row.key);
        let cursor = if self.selected().is_some_and(is_marked) {
            MARKED_SELECTED
        } else {
            SELECTED
        };

        render_rows(
            frame,
            body,
            &mut self.state,
            height(&self.sections),
            Style::new().bg(cursor),
            |range| {
                range.filter_map(|index| {
                    let (s, line) = entry_at(&self.sections, index)?;
                    let section = &self.sections[s];
                    Some(match line {
                        0 => section_header(section),
                        _ => {
                            let row = &section.rows[line - 1];
                            let line = task_row(row, body.width, ROW_INDENT, "← ");
                            if is_marked(row) {
                                line.bg(MARKED)
                            } else {
                                line
                            }
                        }
                    })
                })
            },
        );
    }
}

/// Locates a display line by section height. Line zero within a section is its header.
fn entry_at(sections: &[Section], mut index: usize) -> Option<(usize, usize)> {
    for (s, section) in sections.iter().enumerate() {
        let height = section.height();
        if index < height {
            return Some((s, index));
        }
        index -= height;
    }
    None
}

/// Counts display lines across the supplied sections.
fn height(sections: &[Section]) -> usize {
    sections.iter().map(Section::height).sum()
}

/// Locates a task by section and line, including rows in collapsed sections.
fn find_row(sections: &[Section], key: &str) -> Option<(usize, usize)> {
    sections.iter().enumerate().find_map(|(s, section)| {
        let row = section.rows.iter().position(|row| row.key == key)?;
        Some((s, row + 1))
    })
}

/// Splits `rows` into non-empty sections, taking each one's collapsed state from
/// `previous` or `SECTIONS`.
fn group(rows: Vec<TaskRow>, previous: &[Section]) -> Vec<Section> {
    let mut sections = SECTIONS
        .iter()
        .map(|&(status, default)| Section {
            status,
            rows: Vec::new(),
            collapsed: previous
                .iter()
                .find(|s| s.status == status)
                .map_or(default, |s| s.collapsed),
        })
        .collect::<Vec<_>>();
    for row in rows {
        let section = sections
            .iter_mut()
            .find(|s| s.status == row.status)
            .expect("every board status has a section");
        section.rows.push(row);
    }
    sections.retain(|s| !s.rows.is_empty());
    sections
}

/// Renders the section label with its status color and expansion indicator.
fn section_header(section: &Section) -> Line<'static> {
    let arrow = if section.collapsed { "▶" } else { "▼" };
    let style = Style::new()
        .fg(status_color(section.status))
        .add_modifier(Modifier::BOLD);
    Line::from(format!("{arrow} {}", status_label(section.status))).style(style)
}
