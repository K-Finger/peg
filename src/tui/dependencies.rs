//! `dependencies.rs` lays out the Dependencies section of the `[2]` Task Details panel: the
//! tasks a task depends on and the tasks it is blocking, as two lists side by side, each row
//! drawn as the tasks panel draws it. `task_details.rs` places [`dependency_lines`] between
//! the description and the criteria.
//!
//! ```text
//! ─ Dependencies ──────────────────────────
//!
//! Depends on            Blocking
//! #4    Storage         #15   Tests
//! #9    CLI parser
//! ```

use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{FOCUS, MUTED, task_row};

/// Title of the section.
const TITLE: &str = "Dependencies";
/// Heading of each list: what the task depends on, then what it is blocking.
const HEADINGS: [&str; 2] = ["Depends on", "Blocking"];
/// Columns between the two lists.
const GAP: usize = 2;

/// [`Slot`] is what one list holds in a row of the section.
#[derive(Debug, Clone, Copy)]
pub(super) enum Slot<'a> {
    Task(&'a TaskRow),
    /// The list's heading, where the cursor can rest to edit the list.
    Heading,
    /// The `None` of an empty list, where the cursor can rest to edit it.
    Empty,
    /// Nothing, below the end of a shorter list.
    Blank,
}

impl<'a> Slot<'a> {
    /// Returns the task in the slot, if any.
    pub fn task(self) -> Option<&'a TaskRow> {
        match self {
            Self::Task(task) => Some(task),
            Self::Heading | Self::Empty | Self::Blank => None,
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
/// the list of tasks it is `blocking` side by side, each under its heading, an empty one
/// saying so, so either can be pointed at and edited. `editing` names the list being edited,
/// `true` for blocking, whose heading takes the focus color.
pub(super) fn dependency_lines<'a>(
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
    editing: Option<bool>,
) -> Vec<DependencyLine<'a>> {
    let width = usize::from(width);
    let left = width.saturating_sub(GAP) / 2;
    let widths = [left, width.saturating_sub(GAP + left)];
    let lists = [dependencies, blocking];
    let color = |i: usize| {
        if editing == Some(i == 1) {
            FOCUS
        } else {
            HEADING
        }
    };
    let headings = [0, 1].map(|i| Line::from(HEADINGS[i]).fg(color(i)).bold());

    let mut lines = vec![
        DependencyLine::Plain(title(width, editing.is_some())),
        DependencyLine::Plain(Line::default()),
        DependencyLine::Row {
            cells: headings,
            slots: [Slot::Heading; 2],
            widths,
        },
    ];
    // An empty list still takes a row to say so.
    let count = dependencies.len().max(blocking.len()).max(1);
    for r in 0..count {
        let slots = lists.map(|list| match list.get(r) {
            Some(task) => Slot::Task(task),
            None if r == 0 => Slot::Empty,
            None => Slot::Blank,
        });
        let cells = [0, 1].map(|i| match slots[i] {
            Slot::Task(task) => task_row(task, widths[i] as u16, 0),
            Slot::Empty => Line::from("None").fg(MUTED),
            Slot::Heading | Slot::Blank => Line::default(),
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

/// Draws the section's title set into a grey rule across `width` columns, as the panel's
/// other sections open, the title in the focus color while `editing`.
fn title(width: usize, editing: bool) -> Line<'static> {
    let rule = width.saturating_sub(TITLE.width() + 3);
    let color: Color = if editing { FOCUS } else { HEADING };
    Line::from(vec![
        Span::raw("─ ").fg(MUTED),
        Span::raw(TITLE).fg(color).bold(),
        Span::raw(format!(" {}", "─".repeat(rule))).fg(MUTED),
    ])
}
