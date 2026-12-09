// The [1] Tasks panel: tasks grouped by status into collapsible sections, one compact row
// per task. `TaskList` owns the rows, which groups are collapsed, and the cursor; `render`
// draws it into any area. It knows nothing about the database: `board` builds `TaskRow`s.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{List, ListItem, ListState};

use super::widgets::{SELECTED, panel, status_color, status_label, task_row};
use crate::task::model::TaskStatus;

/// Indent of task rows under their section header.
const ROW_INDENT: u16 = 3;

/// Status sections in display order, with whether each starts collapsed. Work awaiting
/// human review comes first, finished work sinks to the bottom, and canceled tasks stay
/// out of the way until asked for.
const SECTIONS: [(TaskStatus, bool); 6] = [
    (TaskStatus::InReview, false),
    (TaskStatus::Active, false),
    (TaskStatus::Todo, false),
    (TaskStatus::Blocked, false),
    (TaskStatus::Done, false),
    (TaskStatus::Canceled, true),
];

/// `TaskRow` is the slice of a task the list displays.
#[derive(Debug, Clone)]
pub struct TaskRow {
    /// Short ID such as `#14`. Every row shares the board's project, so the prefix is
    /// left off.
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    /// Name of the agent holding the task, if any.
    pub assignee: Option<String>,
    /// Unfinished prerequisites, shown as `← #8, #24` when unassigned.
    pub waiting_on: Vec<TaskRef>,
}

/// `TaskRef` names another task by display ID, colored by its status. A task in another
/// project keeps its prefix, such as `API-3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRef {
    pub id: String,
    pub status: TaskStatus,
}

struct Section {
    status: TaskStatus,
    rows: Vec<TaskRow>,
    collapsed: bool,
}

/// One visible entry of the list: a section header or a task inside an expanded section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Header(usize),
    Task(usize, usize),
}

/// `TaskList` is the state of the tasks panel.
pub struct TaskList {
    sections: Vec<Section>,
    state: ListState,
}

impl TaskList {
    /// Groups `rows` into status sections, keeping their order within each section, and
    /// selects the first task. Empty sections are omitted.
    pub fn new(rows: Vec<TaskRow>) -> Self {
        let mut list = Self {
            sections: group(rows, &[]),
            state: ListState::default(),
        };
        let first_task = list
            .entries()
            .iter()
            .position(|l| matches!(l, Entry::Task(..)));
        list.state.select(first_task.or(Some(0)));
        list
    }

    /// Replaces the rows with a fresh load, keeping which sections are collapsed and the
    /// cursor on the same task, or the same section header. When that task is gone the
    /// cursor keeps its position, clamped to the new list.
    pub fn set_rows(&mut self, rows: Vec<TaskRow>) {
        let cursor = self.cursor_entry().map(|entry| match entry {
            Entry::Task(s, r) => Ok(self.sections[s].rows[r].id.clone()),
            Entry::Header(s) => Err(self.sections[s].status),
        });
        let collapsed: Vec<_> = self
            .sections
            .iter()
            .map(|s| (s.status, s.collapsed))
            .collect();
        self.sections = group(rows, &collapsed);
        let entries = self.entries();
        let same = cursor.and_then(|cursor| {
            entries.iter().position(|&entry| match (&cursor, entry) {
                (Ok(id), Entry::Task(s, r)) => self.sections[s].rows[r].id == *id,
                (Err(status), Entry::Header(s)) => self.sections[s].status == *status,
                _ => false,
            })
        });
        let clamped = self
            .state
            .selected()
            .map(|i| i.min(entries.len().saturating_sub(1)));
        self.state.select(same.or(clamped));
    }

    /// Moves the cursor to the task with display ID `id`, expanding its section. Returns
    /// false, leaving the cursor alone, when no row has that ID.
    pub fn select(&mut self, id: &str) -> bool {
        let found = self.sections.iter().enumerate().find_map(|(s, section)| {
            let r = section.rows.iter().position(|row| row.id == id)?;
            Some((s, r))
        });
        let Some((s, r)) = found else {
            return false;
        };
        self.sections[s].collapsed = false;
        let index = self.entries().iter().position(|&e| e == Entry::Task(s, r));
        self.state.select(index);
        true
    }

    /// The task under the cursor, or `None` when the cursor is on a section header.
    pub fn selected(&self) -> Option<&TaskRow> {
        match self.cursor_entry()? {
            Entry::Task(s, r) => Some(&self.sections[s].rows[r]),
            Entry::Header(_) => None,
        }
    }

    pub fn next(&mut self) {
        self.move_by(1);
    }

    pub fn previous(&mut self) {
        self.move_by(-1);
    }

    pub fn first(&mut self) {
        self.state.select(Some(0));
    }

    pub fn last(&mut self) {
        self.state
            .select(Some(self.entries().len().saturating_sub(1)));
    }

    /// Collapses or expands the section under the cursor, leaving the cursor on its header.
    pub fn toggle_section(&mut self) {
        let Some(line) = self.cursor_entry() else {
            return;
        };
        let (Entry::Header(s) | Entry::Task(s, _)) = line;
        self.sections[s].collapsed = !self.sections[s].collapsed;
        let header = self.entries().iter().position(|&l| l == Entry::Header(s));
        self.state.select(header);
    }

    /// Draws the panel into `area`, scrolling so the cursor stays visible.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = panel("[1]-Tasks", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);

        let items: Vec<ListItem> = self
            .entries()
            .into_iter()
            .map(|line| match line {
                Entry::Header(s) => section_header(&self.sections[s]),
                Entry::Task(s, r) => {
                    task_row(&self.sections[s].rows[r], body.width, ROW_INDENT, "← ")
                }
            })
            .map(ListItem::new)
            .collect();
        let list = List::new(items).highlight_style(Style::new().bg(SELECTED));
        frame.render_stateful_widget(list, body, &mut self.state);
    }

    fn entries(&self) -> Vec<Entry> {
        self.sections
            .iter()
            .enumerate()
            .flat_map(|(s, section)| {
                let rows = if section.collapsed {
                    0
                } else {
                    section.rows.len()
                };
                std::iter::once(Entry::Header(s)).chain((0..rows).map(move |r| Entry::Task(s, r)))
            })
            .collect()
    }

    fn cursor_entry(&self) -> Option<Entry> {
        self.entries().get(self.state.selected()?).copied()
    }

    fn move_by(&mut self, delta: isize) {
        let len = self.entries().len();
        if len == 0 {
            return;
        }
        let current = self.state.selected().unwrap_or(0);
        let target = current.saturating_add_signed(delta).min(len - 1);
        self.state.select(Some(target));
    }
}

/// Splits `rows` into the non-empty status sections, keeping row order. A section's
/// collapsed state comes from `collapsed`, falling back to its default in `SECTIONS`.
fn group(rows: Vec<TaskRow>, collapsed: &[(TaskStatus, bool)]) -> Vec<Section> {
    SECTIONS
        .iter()
        .map(|&(status, default)| Section {
            status,
            rows: rows
                .iter()
                .filter(|r| r.status == status)
                .cloned()
                .collect(),
            collapsed: collapsed
                .iter()
                .find_map(|&(s, c)| (s == status).then_some(c))
                .unwrap_or(default),
        })
        .filter(|s| !s.rows.is_empty())
        .collect()
}

fn section_header(section: &Section) -> Line<'static> {
    let arrow = if section.collapsed { "▶" } else { "▼" };
    let style = Style::new()
        .fg(status_color(section.status))
        .add_modifier(Modifier::BOLD);
    Line::from(format!("{arrow} {}", status_label(section.status))).style(style)
}
