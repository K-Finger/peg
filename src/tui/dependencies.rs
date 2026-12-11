//! `dependencies.rs` lays out the Dependencies section of the `[2]` Task Details panel: the
//! tasks a task depends on and the tasks it is blocking, as two lists side by side, each row
//! drawn as the tasks panel draws it. `task_details.rs` places [`dependency_lines`] between
//! the description and the criteria.
//!
//! ```text
//! ─ Dependencies ──────────────────────────
//!
//! Depends on…           Blocks…
//! ────────────────────  ────────────────────
//! + Add                 + Add
//! #4    Storage         #15   Tests
//! #9    CLI parser
//! ```
//!
//! Each list starts with `+ Add`, which opens the picker for it and stays put however long
//! the list grows.

use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{MUTED, id_width, task_row};

/// Title of the section.
const TITLE: &str = "Dependencies";
/// What starts each list, opening the picker that adds to it.
const ADD: &str = "+ Add";
/// Heading of each list: what the task depends on, then what it is blocking.
const HEADINGS: [&str; 2] = ["Depends on…", "Blocks…"];
/// Columns between the two lists.
const GAP: usize = 2;

/// [`Slot`] is what one list holds in a row of the section.
#[derive(Debug, Clone, Copy)]
pub(super) enum Slot<'a> {
    Task(&'a TaskRow),
    /// The `+ Add` that starts the list.
    Add,
    /// Nothing, below the end of a shorter list.
    Blank,
}

impl<'a> Slot<'a> {
    /// Returns the task in the slot, if any.
    pub fn task(self) -> Option<&'a TaskRow> {
        match self {
            Self::Task(task) => Some(task),
            Self::Add | Self::Blank => None,
        }
    }

    /// Returns whether the details cursor can rest on the slot.
    pub fn is_stop(self) -> bool {
        !matches!(self, Self::Blank)
    }
}

/// [`DependencyLine`] is one line of the section.
pub(super) enum DependencyLine<'a> {
    /// A line naming no task, such as a heading.
    Plain(Line<'static>),
    /// A row of the two lists: each list's cell, what it holds, and the list's width, which
    /// [`join`] lays the cells out with, what the task depends on first.
    Row {
        cells: [Line<'static>; 2],
        slots: [Slot<'a>; 2],
        widths: [usize; 2],
    },
}

/// Lays out the section in `width` columns: its title, then the list of `dependencies` and
/// the list of tasks it is `blocking` side by side, each under its heading, a rule, and
/// `+ Add`.
pub(super) fn dependency_lines<'a>(
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
) -> Vec<DependencyLine<'a>> {
    let width = usize::from(width);
    let left = width.saturating_sub(GAP) / 2;
    let widths = [left, width.saturating_sub(GAP + left)];
    let lists = [dependencies, blocking];
    let ids = lists.map(id_width);
    let headings = HEADINGS.map(|heading| Line::from(heading).fg(HEADING).bold());

    let mut lines = vec![
        DependencyLine::Plain(title(width)),
        DependencyLine::Plain(Line::default()),
        DependencyLine::Plain(join(headings, widths, None)),
        DependencyLine::Plain(join(widths.map(rule), widths, None)),
        DependencyLine::Row {
            cells: [0, 1].map(|_| Line::from(ADD).fg(HEADING)),
            slots: [Slot::Add; 2],
            widths,
        },
    ];
    for r in 0..dependencies.len().max(blocking.len()) {
        let slots = lists.map(|list| list.get(r).map_or(Slot::Blank, Slot::Task));
        let cells = [0, 1].map(|i| match slots[i] {
            Slot::Task(task) => task_row(task, widths[i] as u16, 0, ids[i]),
            Slot::Add | Slot::Blank => Line::default(),
        });
        lines.push(DependencyLine::Row {
            cells,
            slots,
            widths,
        });
    }
    lines
}

/// Joins `cells` into one line, each padded to its list's width in `widths` with the gap
/// between them. `highlight` names a cell to draw in a style across its whole width, as the
/// details cursor marks it.
pub(super) fn join(
    cells: [Line<'static>; 2],
    widths: [usize; 2],
    highlight: Option<(usize, Style)>,
) -> Line<'static> {
    let mut halves = cells.map(styled_spans);
    for (spans, width) in halves.iter_mut().zip(widths) {
        let used: usize = spans.iter().map(Span::width).sum();
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    }
    if let Some((column, style)) = highlight {
        for span in &mut halves[column] {
            span.style = span.style.patch(style);
        }
    }
    let [mut spans, second] = halves;
    spans.push(Span::raw(" ".repeat(GAP)));
    spans.extend(second);
    Line::from(spans)
}

/// Returns `line`'s spans with the line's own style folded into each, so they keep it once
/// joined into another line.
fn styled_spans(line: Line<'static>) -> Vec<Span<'static>> {
    let style = line.style;
    line.spans
        .into_iter()
        .map(|span| {
            let patched = style.patch(span.style);
            span.style(patched)
        })
        .collect()
}

/// Draws a grey rule `width` columns wide, under a list's heading.
fn rule(width: usize) -> Line<'static> {
    Line::from("─".repeat(width)).fg(MUTED)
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
