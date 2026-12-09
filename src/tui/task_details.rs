// The [2] Task Details panel: everything about the selected task, as one scrollable list
// of lines. The header gives the ID, title, status, priority, and assignee, followed by
// the description, dependencies, blocking tasks, and acceptance criteria, each hidden
// when empty. A line cursor scrolls the panel, and on a dependency or blocking row it
// names a task the board can jump to. Like `TaskList`, it renders plain view data.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState};

use super::task_list::TaskRow;
use super::widgets::{FOCUS, SELECTED, panel, status_color, status_label, task_row, truncate};
use crate::task::model::Priority;

const HEADING: Color = Color::LightBlue;
/// Line prefixes whose wrapped continuation lines indent to align with the text after them.
const HANGING_PREFIXES: [&str; 5] = ["[ ] ", "[x] ", "[X] ", "- ", "* "];

/// `TaskDetail` is everything the panel shows about one task.
#[derive(Debug, Clone)]
pub struct TaskDetail {
    pub row: TaskRow,
    pub priority: Priority,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    /// Prerequisites, unfinished first.
    pub dependencies: Vec<TaskRow>,
    /// Tasks that depend on this one. Each row's `waiting_on` lists the prerequisites it
    /// still needs besides this task.
    pub blocking: Vec<TaskRow>,
}

/// What a line of the panel holds, which decides whether the cursor can rest on it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Blank,
    Heading,
    Text,
    /// A row naming another task, by display ID.
    Task(String),
}

struct DetailLine {
    kind: Kind,
    line: Line<'static>,
}

/// `TaskDetails` is the state of the details panel: the cursor and scroll position, and
/// which task they belong to.
#[derive(Default)]
pub struct TaskDetails {
    state: ListState,
    /// Inner width at the last render, which the cursor needs to know how text wraps.
    width: u16,
    shown: Option<String>,
}

impl TaskDetails {
    pub fn new() -> Self {
        Self::default()
    }

    /// Points the panel at `detail`. A different task resets the cursor and scroll to the
    /// top; the same task, reloaded, keeps them.
    pub fn show(&mut self, detail: Option<&TaskDetail>) {
        let id = detail.map(|d| d.row.id.clone());
        if id == self.shown {
            return;
        }
        self.shown = id;
        self.state = ListState::default();
        self.state.select(Some(0));
    }

    pub fn next(&mut self, detail: &TaskDetail) {
        let lines = self.lines(detail);
        let current = self.state.selected().unwrap_or(0);
        if let Some(i) = (current + 1..lines.len()).find(|&i| selectable(&lines[i])) {
            self.state.select(Some(i));
        }
    }

    pub fn previous(&mut self, detail: &TaskDetail) {
        let lines = self.lines(detail);
        let current = self.state.selected().unwrap_or(0);
        if let Some(i) = (0..current).rev().find(|&i| selectable(&lines[i])) {
            self.state.select(Some(i));
        }
    }

    pub fn first(&mut self) {
        self.state.select(Some(0));
    }

    pub fn last(&mut self, detail: &TaskDetail) {
        let lines = self.lines(detail);
        self.state.select(lines.iter().rposition(selectable));
    }

    /// The display ID of the task named by the line under the cursor, if any.
    pub fn target(&self, detail: &TaskDetail) -> Option<String> {
        let lines = self.lines(detail);
        match &lines.get(self.state.selected()?)?.kind {
            Kind::Task(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// Draws the panel into `area`. With no task selected only the border is drawn. The
    /// cursor line is highlighted only while the panel has focus.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        detail: Option<&TaskDetail>,
        focused: bool,
    ) {
        let block = panel("[2]-Task Details", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.width = body.width;
        let Some(detail) = detail else {
            return;
        };
        let lines = self.lines(detail);
        if let Some(i) = self.state.selected() {
            self.state
                .select(Some(i.min(lines.len().saturating_sub(1))));
        }
        let items: Vec<ListItem> = lines.into_iter().map(|l| ListItem::new(l.line)).collect();
        let highlight = if focused {
            Style::new().bg(SELECTED)
        } else {
            Style::new()
        };
        let list = List::new(items).highlight_style(highlight);
        frame.render_stateful_widget(list, body, &mut self.state);
    }

    fn lines(&self, detail: &TaskDetail) -> Vec<DetailLine> {
        build_lines(detail, self.width.max(1))
    }
}

fn selectable(line: &DetailLine) -> bool {
    matches!(line.kind, Kind::Text | Kind::Task(_))
}

/// Lays out the whole panel for an inner width of `width` columns.
fn build_lines(detail: &TaskDetail, width: u16) -> Vec<DetailLine> {
    let mut lines = header(&detail.row, detail.priority, width);
    let mut section = |title: &str, body: Vec<DetailLine>| {
        if body.is_empty() {
            return;
        }
        lines.push(DetailLine {
            kind: Kind::Blank,
            line: Line::default(),
        });
        lines.push(DetailLine {
            kind: Kind::Heading,
            line: Line::from(title.to_owned()).fg(HEADING).bold(),
        });
        lines.extend(body);
    };
    section("Description", text(detail.description.as_deref(), width));
    section("Dependencies", task_rows(&detail.dependencies, width, "← "));
    section(
        "Blocking",
        task_rows(&detail.blocking, width, "also needs "),
    );
    section(
        "Acceptance Criteria",
        text(detail.acceptance_criteria.as_deref(), width),
    );
    lines
}

/// The ID and status, with the assignee right-aligned, then the title wrapped to the
/// full width, a blank line, and the priority.
fn header(row: &TaskRow, priority: Priority, width: u16) -> Vec<DetailLine> {
    let color = status_color(row.status);
    let left = vec![
        Span::raw(row.id.clone()).fg(color),
        Span::raw("  "),
        Span::raw(status_label(row.status)).fg(color),
    ];
    let left_width: usize = left.iter().map(Span::width).sum();
    let room = (width as usize).saturating_sub(left_width + 1);
    let assignee = match &row.assignee {
        Some(name) => Span::raw(truncate(name, room)),
        None => Span::raw(truncate("Unassigned", room)).fg(Color::DarkGray),
    };
    let gap = (width as usize).saturating_sub(left_width + assignee.width());
    let mut top = left;
    top.extend([Span::raw(" ".repeat(gap)), assignee]);

    let mut lines = vec![text_line(Line::from(top))];
    lines.extend(
        wrap(&row.title, width as usize)
            .into_iter()
            .map(|title| text_line(Line::from(title).bold())),
    );
    lines.push(DetailLine {
        kind: Kind::Blank,
        line: Line::default(),
    });
    lines.push(text_line(
        Line::from(priority_label(priority)).fg(priority_color(priority)),
    ));
    lines
}

fn text_line(line: Line<'static>) -> DetailLine {
    DetailLine {
        kind: Kind::Text,
        line,
    }
}

fn text(body: Option<&str>, width: u16) -> Vec<DetailLine> {
    let body = body.map(str::trim).unwrap_or_default();
    if body.is_empty() {
        return Vec::new();
    }
    wrap(body, width as usize)
        .into_iter()
        .map(|line| DetailLine {
            kind: Kind::Text,
            line: Line::raw(line),
        })
        .collect()
}

fn task_rows(rows: &[TaskRow], width: u16, waiting_prefix: &str) -> Vec<DetailLine> {
    rows.iter()
        .map(|row| DetailLine {
            kind: Kind::Task(row.id.clone()),
            line: task_row(row, width, 0, waiting_prefix),
        })
        .collect()
}

fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "Urgent Priority",
        Priority::High => "High Priority",
        Priority::Medium => "Medium Priority",
        Priority::Low => "Low Priority",
    }
}

fn priority_color(priority: Priority) -> Color {
    match priority {
        Priority::Urgent => Color::Red,
        Priority::High => FOCUS,
        Priority::Medium => Color::Yellow,
        Priority::Low => Color::DarkGray,
    }
}

/// Word-wraps `text` to `width` columns, keeping its line breaks. Words longer than a
/// line are split, and lines starting with a bullet or checkbox get a hanging indent.
fn wrap(text: &str, width: usize) -> Vec<String> {
    text.lines()
        .flat_map(|line| wrap_line(line.trim_end(), width.max(1)))
        .collect()
}

fn wrap_line(line: &str, width: usize) -> Vec<String> {
    let hang = HANGING_PREFIXES
        .iter()
        .find(|prefix| line.starts_with(*prefix))
        .map_or(0, |prefix| prefix.len());
    let hang = if hang * 2 < width { hang } else { 0 };
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in line.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while !word.is_empty() {
            let limit = if lines.is_empty() {
                width
            } else {
                width - hang
            };
            let space = usize::from(used > 0);
            if used + space + word.len() <= limit {
                used += space + word.len();
                current.extend(std::iter::repeat_n(' ', space).chain(word.drain(..)));
            } else if used > 0 {
                lines.push(std::mem::take(&mut current));
                used = 0;
            } else {
                current.extend(word.drain(..limit));
                lines.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    let indent = " ".repeat(hang);
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line
            } else {
                format!("{indent}{line}")
            }
        })
        .collect()
}
