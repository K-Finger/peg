//! `dependency_graph.rs` lays out the Dependencies section of the `[2]` Task Details panel:
//! what a task depends on in the left column, the task in the middle one, and the tasks it
//! blocks in the right one, joined by thin box-drawing connectors. `task_details.rs` places
//! [`graph_lines`] between the description and the criteria.
//!
//! ```text
//! ─ Dependencies ──────────────────────────────────────
//!
//! Depends on            Selected          Blocking
//!
//! #4 Storage ───────┐
//!                   │                  ┌── #15 Tests
//! #9 CLI parser ────┼── #24 ACP lis… ──┤
//!                   │                  └── #16 Streaming
//! #25 Config ───────┘
//! ```
//!
//! The two side columns always share the width equally, so the task stays centered whatever
//! it is linked to. Nodes on the two sides take turns down the rows, so each line names at
//! most one related task for the details cursor to rest on and jump to.

use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{FOCUS, MUTED, SELECTED, pad, status_color, truncate, truncate_spans};

/// Title of the section.
const TITLE: &str = "Dependencies";
/// Column headings, left to right.
const HEADINGS: [&str; 3] = ["Depends on", "Selected", "Blocking"];
/// The connector between a bus and a node: `── `.
const STUB: &str = "── ";

/// [`GraphLine`] is one line of the graph and the related task it names, if any.
pub(super) struct GraphLine<'a> {
    pub line: Line<'static>,
    pub task: Option<&'a TaskRow>,
}

/// [`Side`] is the graph column a related task sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    DependsOn,
    Blocking,
}

/// [`Columns`] holds the widths of the graph's columns: two equal sides around the middle,
/// which takes what is left of the width after them.
struct Columns {
    side: usize,
    middle: usize,
}

impl Columns {
    fn new(width: usize) -> Self {
        let side = (width - width / 3) / 2;
        Self {
            side,
            middle: width - 2 * side,
        }
    }
}

/// Lays out `selected` between its `dependencies` and the tasks it is `blocking` in `width`
/// columns: the section's title, the column headings, then one line per related task. A
/// task with neither has no section, unless `editing` names the side being edited, `true`
/// for blocking, which is headed in the focus color.
pub(super) fn graph_lines<'a>(
    selected: &TaskRow,
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
    editing: Option<bool>,
) -> Vec<GraphLine<'a>> {
    if dependencies.is_empty() && blocking.is_empty() && editing.is_none() {
        return Vec::new();
    }
    let columns = Columns::new(usize::from(width));
    let rows = rows(dependencies, blocking);
    // A task with nothing linked still draws its own row.
    let count = rows.len().max(1);
    let center = (count - 1) / 2;
    let left_bus = bus_span(&rows, Side::DependsOn, center);
    let right_bus = bus_span(&rows, Side::Blocking, center);

    let mut lines: Vec<GraphLine<'a>> = [
        title(usize::from(width), editing.is_some()),
        Line::default(),
        headings(&columns, editing),
        Line::default(),
    ]
    .into_iter()
    .map(|line| GraphLine { line, task: None })
    .collect();
    for r in 0..count {
        let entry = rows.get(r).copied();
        let on = |side: Side| entry.filter(|&(s, _)| s == side).map(|(_, task)| task);
        let (left, right) = (on(Side::DependsOn), on(Side::Blocking));
        let mut spans = left_column(
            columns.side,
            left,
            bus(left_bus, r, left.is_some(), r == center),
        );
        spans.extend(middle_column(
            columns.middle,
            (r == center).then_some(selected),
            (left_bus.is_some(), right_bus.is_some()),
        ));
        spans.extend(right_column(
            columns.side,
            right,
            bus(right_bus, r, r == center, right.is_some()),
        ));
        lines.push(GraphLine {
            line: Line::from(spans),
            task: entry.map(|(_, task)| task),
        });
    }
    lines
}

/// Draws the left column `width` wide: a task and a dash running right to the bus, or blank
/// space, then the bus character.
fn left_column(width: usize, task: Option<&TaskRow>, bus: char) -> Vec<Span<'static>> {
    // The bus takes the column's last character.
    let room = width.saturating_sub(1);
    let mut spans = match task {
        Some(task) => {
            let mut spans = node(task, room.saturating_sub(2));
            let dash = room.saturating_sub(spans_width(&spans) + 1);
            spans.push(Span::raw(format!(" {}", "─".repeat(dash))).fg(MUTED));
            spans
        }
        None => vec![Span::raw(" ".repeat(room))],
    };
    spans.push(Span::raw(bus.to_string()).fg(MUTED));
    spans
}

/// Draws the middle column `width` wide: blank space, or the selected task with a stub out
/// to each side's bus, `buses` saying whether each side has one.
fn middle_column(
    width: usize,
    selected: Option<&TaskRow>,
    buses: (bool, bool),
) -> Vec<Span<'static>> {
    let Some(selected) = selected else {
        return vec![Span::raw(" ".repeat(width))];
    };
    let stub = |shown: bool, text: &'static str| Span::raw(if shown { text } else { "   " });
    // The stubs take three columns on each side.
    let room = width.saturating_sub(6);
    let shown = node(selected, room);
    let gap = room.saturating_sub(spans_width(&shown));
    let mut spans = vec![stub(buses.0, STUB).fg(MUTED)];
    spans.extend(shown.into_iter().map(|span| span.bg(SELECTED)));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(stub(buses.1, " ──").fg(MUTED));
    spans
}

/// Draws the right column `width` wide: the bus character, then a stub and a task, if any.
fn right_column(width: usize, task: Option<&TaskRow>, bus: char) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw(bus.to_string()).fg(MUTED)];
    if let Some(task) = task {
        spans.push(Span::raw(STUB).fg(MUTED));
        spans.extend(node(task, width.saturating_sub(1 + STUB.width())));
    }
    spans
}

/// Orders the related tasks down the rows, the two sides taking turns, the side with more
/// tasks first, until the other runs out.
fn rows<'a>(dependencies: &'a [TaskRow], blocking: &'a [TaskRow]) -> Vec<(Side, &'a TaskRow)> {
    let left: Vec<_> = dependencies.iter().map(|t| (Side::DependsOn, t)).collect();
    let right: Vec<_> = blocking.iter().map(|t| (Side::Blocking, t)).collect();
    let (first, second) = if left.len() >= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    let mut second = second.into_iter();
    first
        .into_iter()
        .flat_map(|row| std::iter::once(row).chain(second.next()))
        .collect()
}

/// Returns the first and last row a side's vertical bus spans: from its first task to its
/// last, stretched to reach the selected task's row. `None` when the side has no tasks.
fn bus_span(rows: &[(Side, &TaskRow)], side: Side, center: usize) -> Option<(usize, usize)> {
    let first = rows.iter().position(|&(s, _)| s == side)?;
    let last = rows.iter().rposition(|&(s, _)| s == side)?;
    Some((first.min(center), last.max(center)))
}

/// Returns the bus character at row `r`, joined to the left and right as asked, or a space
/// outside the bus or where there is none.
fn bus(span: Option<(usize, usize)>, r: usize, left: bool, right: bool) -> char {
    match span {
        Some((lo, hi)) if (lo..=hi).contains(&r) => junction(r > lo, r < hi, left, right),
        _ => ' ',
    }
}

/// Returns the box-drawing character joining lines in the directions asked. Without a line
/// up or down, it is a plain horizontal.
fn junction(up: bool, down: bool, left: bool, right: bool) -> char {
    match (up, down, left, right) {
        (false, false, _, _) => '─',
        (true, true, false, false) | (true, false, false, false) | (false, true, false, false) => {
            '│'
        }
        (false, true, true, false) => '┐',
        (true, false, true, false) => '┘',
        (true, true, true, false) => '┤',
        (false, true, false, true) => '┌',
        (true, false, false, true) => '└',
        (true, true, false, true) => '├',
        (false, true, true, true) => '┬',
        (true, false, true, true) => '┴',
        (true, true, true, true) => '┼',
    }
}

/// Draws a task as its ID in its status color and its title, grey once closed, cut to
/// `width` columns.
fn node(task: &TaskRow, width: usize) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let title = Span::raw(task.title.clone());
    let title = if task.status.is_closed() {
        title.fg(MUTED)
    } else {
        title
    };
    let id = Span::raw(format!("{} ", task.label)).fg(status_color(task.status));
    truncate_spans(vec![id, title], width)
}

fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// Lays out the column headings, each over where its tasks start, the side being edited in
/// the focus color.
fn headings(columns: &Columns, editing: Option<bool>) -> Line<'static> {
    let color = |blocking: bool| {
        if editing == Some(blocking) {
            FOCUS
        } else {
            HEADING
        }
    };
    // The selected task and the blocked tasks start after a stub.
    let stub = STUB.width();
    Line::from(vec![
        heading(HEADINGS[0], columns.side + stub, color(false)),
        heading(HEADINGS[1], columns.middle, HEADING),
        heading(HEADINGS[2], columns.side.saturating_sub(stub), color(true)),
    ])
}

/// Draws the section's title set into a grey rule across `width` columns, as the panel's
/// other sections open, the title in the focus color while `editing`.
fn title(width: usize, editing: bool) -> Line<'static> {
    let rule = width.saturating_sub(TITLE.width() + 3);
    let color = if editing { FOCUS } else { HEADING };
    Line::from(vec![
        Span::raw("─ ").fg(MUTED),
        Span::raw(TITLE).fg(color).bold(),
        Span::raw(format!(" {}", "─".repeat(rule))).fg(MUTED),
    ])
}

/// Draws `title` in bold `color`, padded to `room` columns, leaving the last free when cut.
fn heading(title: &str, room: usize, color: Color) -> Span<'static> {
    let text = if title.width() < room {
        title.to_owned()
    } else {
        truncate(title, room.saturating_sub(1))
    };
    pad(&text, room as u16).fg(color).bold()
}
