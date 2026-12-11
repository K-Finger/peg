//! `dependencies.rs` lays out the Dependencies section of the `[2]` Task Details panel: the
//! tasks a task depends on and the tasks it is blocking, each as a plain list of rows drawn
//! as the tasks panel draws them. `task_details.rs` places [`dependency_lines`] between the
//! description and the criteria.
//!
//! ```text
//! ─ Dependencies ──────────────────────────
//!
//! Depends on (1)
//!   #4    Storage layer
//! Blocking (2)
//!   #15   Integration tests        claude
//!   #16   Event streaming
//! ```

use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::task_details::HEADING;
use super::view::TaskRow;
use super::widgets::{FOCUS, MUTED, task_row};

/// Title of the section.
const TITLE: &str = "Dependencies";
/// Heading of each list: what the task depends on, then what it is blocking.
const HEADINGS: [&str; 2] = ["Depends on", "Blocking"];
/// Indent of the rows under each list's heading.
const INDENT: u16 = 2;

/// [`DependencyLine`] is one line of the section, the task it names, if any, and the list it
/// belongs to, `true` for blocking, if any.
pub(super) struct DependencyLine<'a> {
    pub line: Line<'static>,
    pub task: Option<&'a TaskRow>,
    pub blocking: Option<bool>,
}

/// Lays out the section in `width` columns: its title, then the list of `dependencies` and
/// the list of tasks it is `blocking`, each under a heading counting it. An empty list is
/// left out, and so is the whole section when both are, unless `editing` names the list being
/// edited, `true` for blocking: then both show, and that one's heading takes the focus color.
pub(super) fn dependency_lines<'a>(
    dependencies: &'a [TaskRow],
    blocking: &'a [TaskRow],
    width: u16,
    editing: Option<bool>,
) -> Vec<DependencyLine<'a>> {
    if dependencies.is_empty() && blocking.is_empty() && editing.is_none() {
        return Vec::new();
    }
    let plain = |line| DependencyLine {
        line,
        task: None,
        blocking: None,
    };
    let mut lines = vec![
        plain(title(usize::from(width), editing.is_some())),
        plain(Line::default()),
    ];
    for (is_blocking, tasks) in [(false, dependencies), (true, blocking)] {
        if tasks.is_empty() && editing.is_none() {
            continue;
        }
        let color = if editing == Some(is_blocking) {
            FOCUS
        } else {
            HEADING
        };
        let name = HEADINGS[usize::from(is_blocking)];
        let heading = Line::from(format!("{name} ({})", tasks.len())).fg(color).bold();
        lines.push(DependencyLine {
            line: heading,
            task: None,
            blocking: Some(is_blocking),
        });
        if tasks.is_empty() {
            let none = Line::from(format!("{}None", " ".repeat(usize::from(INDENT)))).fg(MUTED);
            lines.push(DependencyLine {
                line: none,
                task: None,
                blocking: Some(is_blocking),
            });
        }
        lines.extend(tasks.iter().map(|task| DependencyLine {
            line: task_row(task, width, INDENT, "← "),
            task: Some(task),
            blocking: Some(is_blocking),
        }));
    }
    lines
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
