// Building blocks shared by the TUI panels: the panel border, the compact task row, the
// status palette, and text helpers. Keeping them here makes every panel draw a task the
// same way.

use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding};

use super::task_list::{TaskRef, TaskRow};
use crate::task::model::TaskStatus;

/// Border and title color of the focused panel.
pub const FOCUS: Color = Color::Indexed(208);
/// Background of the selected row.
pub const SELECTED: Color = Color::Indexed(24);
/// Width of the ID column, enough for `#1234`.
pub const ID_WIDTH: u16 = 6;
const CUE_WIDTH: u16 = 16;

/// The rounded border every panel draws, highlighted when the panel has focus.
pub fn panel(title: &str, focused: bool) -> Block<'static> {
    let color = if focused { FOCUS } else { Color::Reset };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(Style::new().fg(color))
        .title(Line::from(title.to_owned()).fg(color).bold())
}

/// Lays out one task: ID in its status color, title, and a right-aligned cue naming the
/// assignee or, for an unassigned open task, its unfinished prerequisites after
/// `waiting_prefix`, each ID in its own status color. The cue is blank otherwise. The
/// title is truncated so the cue keeps its column. Finished tasks draw the whole row grey
/// so open work stands out.
pub fn task_row(row: &TaskRow, width: u16, indent: u16, waiting_prefix: &str) -> Line<'static> {
    let finished = is_finished(row.status);
    let cue = match (&row.assignee, row.waiting_on.as_slice()) {
        (Some(name), _) => vec![Span::raw(name.clone())],
        (None, deps) if !finished && !deps.is_empty() => waiting_cue(waiting_prefix, deps),
        (None, _) => Vec::new(),
    };
    let title_width = width.saturating_sub(indent + ID_WIDTH + 1 + CUE_WIDTH) as usize;
    let mut line = Line::from(vec![
        pad("", indent),
        pad(&row.id, ID_WIDTH).fg(status_color(row.status)),
        Span::raw(format!(
            "{:title_width$} ",
            truncate(&row.title, title_width)
        )),
    ]);
    line.spans.extend(truncate_spans(cue, CUE_WIDTH as usize));
    if finished {
        let grey = Style::new().fg(status_color(row.status));
        line.spans.iter_mut().for_each(|span| span.style = grey);
    }
    line
}

/// `prefix` in grey, then each ID in its status color, separated by grey commas.
fn waiting_cue(prefix: &str, deps: &[TaskRef]) -> Vec<Span<'static>> {
    let grey = Style::new().fg(Color::DarkGray);
    let mut spans = vec![Span::styled(prefix.to_owned(), grey)];
    for (i, dep) in deps.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(", ", grey));
        }
        spans.push(Span::raw(dep.id.clone()).fg(status_color(dep.status)));
    }
    spans
}

pub fn is_finished(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Done | TaskStatus::Canceled)
}

pub fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Active => "In Progress",
        TaskStatus::Todo => "Ready",
        TaskStatus::Blocked => "Blocked",
        TaskStatus::InReview => "Review",
        TaskStatus::Done => "Completed",
        TaskStatus::Canceled => "Canceled",
    }
}

pub fn status_color(status: TaskStatus) -> Color {
    match status {
        TaskStatus::Active => Color::Yellow,
        TaskStatus::Todo => Color::Green,
        TaskStatus::Blocked => Color::Red,
        TaskStatus::InReview => Color::Magenta,
        TaskStatus::Done | TaskStatus::Canceled => Color::DarkGray,
    }
}

pub fn pad(text: &str, width: u16) -> Span<'static> {
    Span::raw(format!("{text:width$}", width = width as usize))
}

/// Shortens `spans` to `width` characters in total, keeping each span's style and
/// ending in `…` when they were cut.
fn truncate_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    if total <= width {
        return spans;
    }
    let mut room = width.saturating_sub(1);
    let mut kept = Vec::new();
    for span in spans {
        let len = span.content.chars().count();
        if len < room {
            room -= len;
            kept.push(span);
            continue;
        }
        let head: String = span.content.chars().take(room).collect();
        kept.push(Span::styled(format!("{head}…"), span.style));
        break;
    }
    kept
}

/// Shortens `text` to `width` characters, ending in `…` when it was cut.
pub fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}
