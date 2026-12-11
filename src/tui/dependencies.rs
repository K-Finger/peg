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

use ratatui::style::{Color, Stylize};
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

/// [`DependencyLine`] is one line of the section and the tasks it names in each list, what
/// the task depends on first.
pub(super) struct DependencyLine<'a> {
    pub line: Line<'static>,
    pub tasks: [Option<&'a TaskRow>; 2],
}

/// Lays out the section in `width` columns: its title, then the list of `dependencies` and
/// the list of tasks it is `blocking` side by side, each under its heading, an empty one
/// saying so. The section is left out when both lists are empty, unless `editing`
/// names the list being edited, `true` for blocking, whose heading takes the focus color.
pub(super) fn dependency_lines<'a>(
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
    editing: Option<bool>,
) -> Vec<DependencyLine<'a>> {
    if dependencies.is_empty() && blocking.is_empty() && editing.is_none() {
        return Vec::new();
    }
    let width = usize::from(width);
    let left = width.saturating_sub(GAP) / 2;
    let right = width.saturating_sub(GAP + left);
    let lists = [dependencies, blocking];
    let plain = |line| DependencyLine {
        line,
        tasks: [None, None],
    };
    let color = |i: usize| {
        if editing == Some(i == 1) {
            FOCUS
        } else {
            HEADING
        }
    };
    let headings = [0, 1].map(|i| Line::from(HEADINGS[i]).fg(color(i)).bold());

    let mut lines = vec![
        plain(title(width, editing.is_some())),
        plain(Line::default()),
        plain(side_by_side(headings, left)),
    ];
    // An empty list still takes a row to say so.
    let count = dependencies.len().max(blocking.len()).max(1);
    for r in 0..count {
        let tasks = lists.map(|list| list.get(r));
        let cells = [0, 1].map(|i| match tasks[i] {
            Some(task) => task_row(task, [left, right][i] as u16, 0, "← "),
            None if r == 0 => Line::from("None").fg(MUTED),
            None => Line::default(),
        });
        lines.push(DependencyLine {
            line: side_by_side(cells, left),
            tasks,
        });
    }
    lines
}

/// Joins `cells` into one line, the first padded to `left` columns and the gap after it.
fn side_by_side([first, second]: [Line<'static>; 2], left: usize) -> Line<'static> {
    let fill = (left + GAP).saturating_sub(first.width());
    let mut spans = styled_spans(first);
    spans.push(Span::raw(" ".repeat(fill)));
    spans.extend(styled_spans(second));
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
