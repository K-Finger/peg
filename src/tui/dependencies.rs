//! `dependencies.rs` lays out the Dependencies section of the `[2]` Task Details panel: the
//! tasks a task depends on and the tasks it is blocking, as two boxes side by side, each titled
//! with its list's heading and each row drawn as the tasks panel draws it. `task_details.rs`
//! places [`dependency_lines`] between the description and the criteria.
//!
//! ```text
//! ╭ Depends on… ───────╮  ╭ Blocks… ───────────╮
//! │ + Add              │  │ + Add              │
//! │ #4  Storage        │  │ #15 Tests          │
//! │ #9  CLI parser     │  │                    │
//! ╰────────────────────╯  ╰────────────────────╯
//! ```
//!
//! Each list starts with `+ Add`, which opens the picker for it and stays put however long
//! the list grows.

use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{id_width, task_row, truncate};

// The section's own title, left out while each list's box carries its heading.
// /// Title of the section.
// const TITLE: &str = "Dependencies";
/// What starts each list, opening the picker that adds to it.
const ADD: &str = "+ Add";
/// Heading of each list: what the task depends on, then what it is blocking.
const HEADINGS: [&str; 2] = ["Depends on…", "Blocks…"];
/// Columns between the two boxes.
const GAP: usize = 2;
/// Columns a box's sides and their padding take: `│ ` and ` │`.
const SIDES: usize = 4;
/// Color of the boxes' borders, as on the description's box.
const BORDER: Color = Color::DarkGray;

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

/// Lays out the section in `width` columns: the list of `dependencies` and the list of tasks
/// it is `blocking` in two boxes side by side, each titled with its heading and starting with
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

    let mut lines = vec![
        // The section's own title, left out while each list's box carries its heading:
        // DependencyLine::Plain(title(width)),
        // DependencyLine::Plain(Line::default()),
        DependencyLine::Plain(box_tops(widths)),
        DependencyLine::Row {
            cells: [0, 1].map(|_| Line::from(ADD).fg(HEADING)),
            slots: [Slot::Add; 2],
            widths,
        },
    ];
    for r in 0..dependencies.len().max(blocking.len()) {
        let slots = lists.map(|list| list.get(r).map_or(Slot::Blank, Slot::Task));
        let cells = [0, 1].map(|i| match slots[i] {
            Slot::Task(task) => task_row(task, inner(widths[i]) as u16, 0, ids[i]),
            Slot::Add | Slot::Blank => Line::default(),
        });
        lines.push(DependencyLine::Row {
            cells,
            slots,
            widths,
        });
    }
    lines.push(DependencyLine::Plain(box_bottoms(widths)));
    lines
}

/// Returns the columns inside a box `width` wide, between its sides and their padding.
fn inner(width: usize) -> usize {
    width.saturating_sub(SIDES)
}

/// Draws the tops of the two boxes `widths` wide, each with its list's heading set into it,
/// cut short in a box too narrow for it.
fn box_tops(widths: [usize; 2]) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, width) in widths.into_iter().enumerate() {
        if i == 1 {
            spans.push(Span::raw(" ".repeat(GAP)));
        }
        let heading = truncate(HEADINGS[i], inner(width));
        let rule = width.saturating_sub(heading.width() + SIDES);
        spans.push(Span::raw("╭ ").fg(BORDER));
        spans.push(Span::raw(heading).fg(HEADING).bold());
        spans.push(Span::raw(format!(" {}╮", "─".repeat(rule))).fg(BORDER));
    }
    Line::from(spans)
}

/// Draws the bottoms of the two boxes `widths` wide.
fn box_bottoms(widths: [usize; 2]) -> Line<'static> {
    let bottom = |width: usize| format!("╰{}╯", "─".repeat(width.saturating_sub(2)));
    Line::from(vec![
        Span::raw(bottom(widths[0])).fg(BORDER),
        Span::raw(" ".repeat(GAP)),
        Span::raw(bottom(widths[1])).fg(BORDER),
    ])
}

/// Joins `cells` into one row of the two boxes `widths` wide, each cell padded between its
/// box's sides. `highlight` names a cell to draw in a style across the inside of its box, as
/// the details cursor marks it.
pub(super) fn join(
    cells: [Line<'static>; 2],
    widths: [usize; 2],
    highlight: Option<(usize, Style)>,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (cell, width)) in cells.into_iter().zip(widths).enumerate() {
        if i == 1 {
            spans.push(Span::raw(" ".repeat(GAP)));
        }
        let mut inside = styled_spans(cell);
        let used: usize = inside.iter().map(Span::width).sum();
        inside.push(Span::raw(" ".repeat(inner(width).saturating_sub(used))));
        if let Some((_, style)) = highlight.filter(|&(column, _)| column == i) {
            for span in &mut inside {
                span.style = span.style.patch(style);
            }
        }
        spans.push(Span::raw("│ ").fg(BORDER));
        spans.extend(inside);
        spans.push(Span::raw(" │").fg(BORDER));
    }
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

// The section's own title, left out while each list's box carries its heading.
// /// Draws the section's title set into a grey rule across `width` columns, as the panel's
// /// other sections open.
// fn title(width: usize) -> Line<'static> {
//     let rule = width.saturating_sub(TITLE.width() + 3);
//     Line::from(vec![
//         Span::raw("─ ").fg(MUTED),
//         Span::raw(TITLE).fg(HEADING).bold(),
//         Span::raw(format!(" {}", "─".repeat(rule))).fg(MUTED),
//     ])
// }
