//! `task_list.rs` is the `[1]` Tasks panel. [`TaskList`] groups `TaskRow`s into collapsible
//! status sections, narrowed by a search after `/`. `cli::board` builds the rows.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{ListState, Paragraph};

use super::Motion;
use super::text_area::TextArea;
use super::widgets::{
    MUTED, SELECTED, id_width, panel, render_rows, status_color, status_label, task_row,
};
use crate::task::model::BoardStatus;

pub use super::view::TaskRow;

/// Indent of task rows under their section header.
const ROW_INDENT: u16 = 3;
/// Keys the panel shows in its bottom border while focused, and while typing a search.
const HINT: &str = " /: search ";
const SEARCH_HINT: &str = " Enter: keep  Esc: clear ";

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

/// [`Search`] narrows the panel to the tasks whose ID or title contains its query.
struct Search {
    query: TextArea,
    /// Whether keys type into the query, as after `/`.
    typing: bool,
}

impl Search {
    /// Returns whether `row` matches the query, ignoring case.
    fn matches(&self, row: &TaskRow) -> bool {
        let query = self.query.text().trim().to_lowercase();
        row.label.to_lowercase().contains(&query) || row.title.to_lowercase().contains(&query)
    }
}

/// [`TaskList`] is the state of the tasks panel.
pub struct TaskList {
    /// Every task, whether or not the search shows it.
    all: Vec<TaskRow>,
    sections: Vec<Section>,
    state: ListState,
    search: Option<Search>,
    /// Where the rows were drawn at the last render, which `click` maps clicks in.
    body: Rect,
}

impl TaskList {
    /// Groups `rows` into non-empty status sections and selects the first task.
    pub fn new(rows: Vec<TaskRow>) -> Self {
        let sections = group(rows.clone(), &[]);
        let cursor = sections
            .iter()
            .position(|s| !s.collapsed)
            .map(|s| s + 1)
            .unwrap_or(0);
        Self {
            all: rows,
            sections,
            state: ListState::default().with_selected(Some(cursor)),
            search: None,
            body: Rect::default(),
        }
    }

    /// Replaces the rows, keeping the search, collapsed sections, and the cursor on the same
    /// task or header. When that entry is gone, the cursor keeps its index.
    pub fn set_rows(&mut self, rows: Vec<TaskRow>) {
        self.all = rows;
        self.regroup();
    }

    /// Groups the tasks the search shows into sections again, keeping the cursor on the same
    /// task or header.
    fn regroup(&mut self) {
        let shown = self
            .all
            .iter()
            .filter(|row| {
                self.search
                    .as_ref()
                    .is_none_or(|search| search.matches(row))
            })
            .cloned()
            .collect();
        let sections = group(shown, &self.sections);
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

    /// Selects the task with key `key`, expanding its section and clearing a search that
    /// hides it. Returns false when no row has it.
    pub fn select(&mut self, key: &str) -> bool {
        if find_row(&self.sections, key).is_none() && self.all.iter().any(|row| row.key == key) {
            self.clear_search();
        }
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

    /// Returns every task in display order, those in collapsed sections and those the search
    /// hides included.
    pub fn rows(&self) -> impl Iterator<Item = &TaskRow> {
        SECTIONS
            .iter()
            .flat_map(move |&(status, _)| self.all.iter().filter(move |row| row.status == status))
    }

    /// Starts typing a search, keeping any query already given.
    pub fn start_search(&mut self) {
        let search = self.search.get_or_insert_with(|| Search {
            query: TextArea::new(""),
            typing: true,
        });
        search.typing = true;
    }

    /// Returns whether keys type into the search.
    pub fn typing(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.typing)
    }

    /// Applies a key while typing a search: Enter keeps it, Esc clears it, and any other key
    /// edits it.
    pub fn search_key(&mut self, key: KeyEvent) {
        let Some(search) = &mut self.search else {
            return;
        };
        match key.code {
            KeyCode::Enter => search.typing = false,
            KeyCode::Esc => {
                self.clear_search();
            }
            _ => {
                if search.query.handle_key(key) {
                    self.regroup();
                }
            }
        }
    }

    /// Drops the search, showing every task again. Returns whether there was one.
    pub fn clear_search(&mut self) -> bool {
        let had = self.search.take().is_some();
        if had {
            self.regroup();
        }
        had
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

    /// Draws the panel into `area`, scrolling so the cursor stays visible. A search takes
    /// the first row, and while focused the bottom border shows the search keys.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let mut block = panel("[1]-Tasks", focused);
        if focused {
            let hint = if self.typing() { SEARCH_HINT } else { HINT };
            block = block.title_bottom(Line::styled(hint, Style::new().fg(MUTED)).right_aligned());
        }
        let mut body = block.inner(area);
        frame.render_widget(block, area);
        if let Some(search) = &mut self.search
            && !body.is_empty()
        {
            let room = usize::from(body.width);
            let query = search.query.layout(room.saturating_sub(1), 1);
            let line = Rect { height: 1, ..body };
            frame.render_widget(Paragraph::new(format!("/{}", query.rows.concat())), line);
            if search.typing {
                let column = (1 + query.cursor.1).min(room.saturating_sub(1)) as u16;
                frame.set_cursor_position(Position::new(body.x + column, body.y));
            }
            body.y += 1;
            body.height -= 1;
        }
        self.body = body;
        // One ID column across every section keeps the titles in line.
        let ids = id_width(self.rows());

        render_rows(
            frame,
            body,
            &mut self.state,
            height(&self.sections),
            Style::new().bg(SELECTED),
            |range| {
                range.filter_map(|index| {
                    let (s, line) = entry_at(&self.sections, index)?;
                    let section = &self.sections[s];
                    Some(match line {
                        0 => section_header(section),
                        _ => task_row(&section.rows[line - 1], body.width, ROW_INDENT, ids),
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
