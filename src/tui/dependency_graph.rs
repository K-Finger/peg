//! `dependency_graph.rs` lays out the Dependencies section of the `[2]` Task Details panel:
//! what a task depends on on the left, the task in the middle, and the tasks it blocks on the
//! right, joined by thin box-drawing connectors. `task_details.rs` places [`graph_lines`]
//! between the description and the criteria.
//!
//! ```text
//! ─ Dependencies ──────────────────────────────────────
//!
//! Depends on            Selected              Blocking
//!
//! #4 Storage ──────┐
//!                  │                      ┌── #15 Tests
//! #9 CLI parser ───┼── #24 ACP listener ──┤
//!                  │                      └── #16 Streaming
//! #25 Config ──────┘
//! ```
//!
//! Nodes on the two sides take turns down the rows, so each line names at most one related
//! task for the details cursor to rest on and jump to.

use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{MUTED, SELECTED, pad, status_color, truncate, truncate_spans};

/// Title of the section.
const TITLE: &str = "Dependencies";
/// What the section says for a task with no links.
const EMPTY: &str = "None. Press b to edit.";
/// Column headings, left to right.
const HEADINGS: [&str; 3] = ["Depends on", "Selected", "Blocking"];
/// The connector between a bus and a node or the selected task: `── `.
const STUB: &str = "── ";

/// [`GraphLine`] is one line of the graph and the related task it names, if any.
pub(super) struct GraphLine<'a> {
    pub line: Line<'static>,
    pub task: Option<&'a TaskRow>,
}

/// [`Side`] is the graph column a related task sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Dependency,
    Blocking,
}

/// Lays out `selected` between its `dependencies` and the tasks it is `blocking` in `width`
/// columns under the section's title: a line of headings, a blank line, then one line per
/// related task. A task with neither says so.
pub(super) fn graph_lines<'a>(
    selected: &TaskRow,
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
) -> Vec<GraphLine<'a>> {
    let mut lines = vec![
        GraphLine {
            line: title(usize::from(width)),
            task: None,
        },
        GraphLine {
            line: Line::default(),
            task: None,
        },
    ];
    if dependencies.is_empty() && blocking.is_empty() {
        lines.push(GraphLine {
            line: Line::from(EMPTY).fg(MUTED),
            task: None,
        });
        return lines;
    }
    let rows = rows(dependencies, blocking);
    let center = (rows.len() - 1) / 2;
    let columns = Columns::fit(selected, dependencies, blocking, usize::from(width));
    let left_bus = bus_span(&rows, Side::Dependency, center);
    let right_bus = bus_span(&rows, Side::Blocking, center);

    lines.push(GraphLine {
        line: columns.headings(),
        task: None,
    });
    lines.push(GraphLine {
        line: Line::default(),
        task: None,
    });
    for (r, &(side, task)) in rows.iter().enumerate() {
        let mut spans = Vec::new();
        if let Some(span) = left_bus {
            match side {
                Side::Dependency => {
                    let shown = node(task, columns.left);
                    let fill = columns.left.saturating_sub(spans_width(&shown)) + 1;
                    spans.extend(shown);
                    spans.push(Span::raw(format!(" {}", "─".repeat(fill))).fg(MUTED));
                }
                Side::Blocking => spans.push(Span::raw(" ".repeat(columns.left + 2))),
            }
            spans.push(bus(span, r, side == Side::Dependency, r == center));
        }
        if r == center {
            if left_bus.is_some() {
                spans.push(Span::raw(STUB).fg(MUTED));
            }
            let shown = node(selected, columns.center);
            // A cut before a wide character can leave a column, which keeps the bus aligned.
            let gap = columns.center.saturating_sub(spans_width(&shown));
            spans.extend(shown.into_iter().map(|s| s.bg(SELECTED)));
            spans.push(Span::raw(" ".repeat(gap)));
            if right_bus.is_some() {
                spans.push(Span::raw(" ──").fg(MUTED));
            }
        } else {
            spans.push(Span::raw(" ".repeat(columns.center_span())));
        }
        if let Some(span) = right_bus {
            spans.push(bus(span, r, r == center, side == Side::Blocking));
            if side == Side::Blocking {
                spans.push(Span::raw(STUB).fg(MUTED));
                spans.extend(node(task, columns.right));
            }
        }
        lines.push(GraphLine {
            line: Line::from(spans),
            task: Some(task),
        });
    }
    lines
}

/// Orders the related tasks down the rows, the two sides taking turns, the side with more
/// tasks first, until the other runs out.
fn rows<'a>(dependencies: &'a [TaskRow], blocking: &'a [TaskRow]) -> Vec<(Side, &'a TaskRow)> {
    let left: Vec<_> = dependencies.iter().map(|t| (Side::Dependency, t)).collect();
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

/// Draws the bus spanning rows `lo..=hi` at row `r`, joined to the left and right as asked,
/// or a space on a row outside it.
fn bus((lo, hi): (usize, usize), r: usize, left: bool, right: bool) -> Span<'static> {
    let symbol = if (lo..=hi).contains(&r) {
        junction(r > lo, r < hi, left, right)
    } else {
        ' '
    };
    Span::raw(symbol.to_string()).fg(MUTED)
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

/// Columns `node` takes for `task` uncut.
fn node_width(task: &TaskRow) -> usize {
    task.label.width() + 1 + task.title.width()
}

fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// [`Columns`] holds the text width of each graph column, zero for a side with no tasks.
struct Columns {
    left: usize,
    center: usize,
    right: usize,
    /// Whether each side has tasks, and so its connectors.
    sides: (bool, bool),
}

impl Columns {
    /// Shares `width` among the columns after their connectors, each taking at most its
    /// widest task, so long titles are cut evenly and short ones leave room to the rest.
    fn fit(selected: &TaskRow, dependencies: &[TaskRow], blocking: &[TaskRow], width: usize) -> Self {
        let sides = (!dependencies.is_empty(), !blocking.is_empty());
        // A dependency takes a space, a dash, and the bus after it, and the selected task's
        // stub before it; a blocked task takes the selected task's ` ──`, the bus, and a stub.
        let connectors = 6 * usize::from(sides.0) + 7 * usize::from(sides.1);
        let widest = |tasks: &[TaskRow]| tasks.iter().map(node_width).max().unwrap_or(0);
        let [left, center, right] = share(
            [widest(dependencies), node_width(selected), widest(blocking)],
            width.saturating_sub(connectors),
        );
        Self {
            left,
            center,
            right,
            sides,
        }
    }

    /// Columns from the start of the selected task's stub to the end of its ` ──`.
    fn center_span(&self) -> usize {
        STUB.width() * usize::from(self.sides.0) + self.center + 3 * usize::from(self.sides.1)
    }

    /// Lays out the column headings, each over the start of its column and cut short of the
    /// next.
    fn headings(&self) -> Line<'static> {
        let left_span = (self.left + 3) * usize::from(self.sides.0);
        let center_start = left_span + STUB.width() * usize::from(self.sides.0);
        let right_start = left_span + self.center_span() + 1 + STUB.width();
        let mut spans = Vec::new();
        if self.sides.0 {
            spans.push(heading(HEADINGS[0], center_start));
        }
        let center_room = if self.sides.1 {
            right_start - center_start
        } else {
            self.center
        };
        spans.push(heading(HEADINGS[1], center_room));
        if self.sides.1 {
            spans.push(heading(HEADINGS[2], self.right));
        }
        Line::from(spans)
    }
}

/// Draws the section's title set into a grey rule across `width` columns, as the panel's
/// other sections open.
fn title(width: usize) -> Line<'static> {
    let rule = width.saturating_sub(TITLE.width() + 3);
    Line::from(vec![
        Span::raw("─ ").fg(MUTED),
        Span::raw(TITLE).fg(HEADING).bold(),
        Span::raw(format!(" {}", "─".repeat(rule))).fg(MUTED),
    ])
}

/// Draws `title` padded to `room` columns, leaving the last free when cut.
fn heading(title: &str, room: usize) -> Span<'static> {
    let text = if title.width() < room {
        title.to_owned()
    } else {
        truncate(title, room.saturating_sub(1))
    };
    pad(&text, room as u16).fg(HEADING).bold()
}

/// Splits `room` columns among columns needing `needs`, giving each at most its need and
/// sharing what narrower columns leave among the wider ones.
fn share(needs: [usize; 3], mut room: usize) -> [usize; 3] {
    let mut order = [0, 1, 2];
    order.sort_by_key(|&i| needs[i]);
    let mut widths = [0; 3];
    for (k, &i) in order.iter().enumerate() {
        widths[i] = needs[i].min(room / (needs.len() - k));
        room -= widths[i];
    }
    widths
}
