//! `widgets.rs` holds the drawing helpers the board's panels share: the panel border, task
//! row, status palette, and padding and truncation by terminal column.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, List, ListState, Padding};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::view::{TaskLink, TaskRow};
use crate::task::model::{BoardStatus, Priority};

/// Border and title color of the focused panel.
pub const FOCUS: Color = Color::Indexed(208);
/// Background of the selected row.
pub const SELECTED: Color = Color::Indexed(24);
/// Background of a task linked to the task whose links are being edited.
pub const MARKED: Color = Color::Blue;
/// Background of the selected row while it is [`MARKED`].
pub const MARKED_SELECTED: Color = Color::LightBlue;
/// Grey of finished rows, assignees, and other secondary text.
pub const MUTED: Color = Color::DarkGray;
/// Width of the ID column, enough for `#1234`.
pub const ID_WIDTH: u16 = 6;
/// Width of the assignee or prerequisites cue that ends a task row.
const CUE_WIDTH: u16 = NAME_WIDTH as u16;
/// Columns a worker's name takes at most before it is abbreviated.
pub(super) const NAME_WIDTH: usize = 16;
/// Columns of the end of an abbreviated name kept after its `…`.
const TAIL_WIDTH: usize = 3;
/// Columns kept for the title before the trailing cue can appear.
const MIN_TITLE_WIDTH: usize = 12;

/// Draws single-line items, asking `rows` to format only the visible range. The viewport
/// follows the selection, or keeps its offset with nothing selected, and fills the last page
/// when the panel grows or its data shrinks.
pub(super) fn render_rows<'a, I: IntoIterator<Item = Line<'a>>>(
    frame: &mut Frame,
    area: Rect,
    state: &mut ListState,
    total: usize,
    highlight: Style,
    rows: impl FnOnce(Range<usize>) -> I,
) {
    if area.is_empty() || total == 0 {
        return;
    }
    let page = usize::from(area.height);
    let selected = state.selected().map(|i| i.min(total - 1));
    state.select(selected);
    let start = match selected {
        Some(cursor) => state
            .offset()
            .clamp((cursor + 1).saturating_sub(page), cursor),
        None => state.offset(),
    }
    .min(total.saturating_sub(page));
    *state.offset_mut() = start;
    let list = List::new(rows(start..(start + page).min(total))).highlight_style(highlight);
    let mut visible = ListState::default().with_selected(selected.map(|i| i - start));
    frame.render_stateful_widget(list, area, &mut visible);
}

/// Builds the rounded panel border, colored `FOCUS` when focused.
pub fn panel(title: &str, focused: bool) -> Block<'_> {
    let color = if focused { FOCUS } else { Color::Reset };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(Style::new().fg(color))
        .title(Line::from(title).fg(color).bold())
}

/// Lays out a task row: the colored ID, the title, and a cue naming the assignee in grey or,
/// after `waiting_prefix`, the unfinished prerequisites. Closed tasks draw grey.
pub fn task_row(row: &TaskRow, width: u16, indent: u16, waiting_prefix: &str) -> Line<'static> {
    let finished = row.status.is_closed();
    let label_width = row.label.width().max(usize::from(ID_WIDTH));
    let room = usize::from(width).saturating_sub(usize::from(indent) + label_width);
    let mut line = Line::from(vec![
        pad("", indent),
        pad(&row.label, ID_WIDTH).fg(status_color(row.status)),
    ]);
    let cue = if room >= MIN_TITLE_WIDTH + 1 + usize::from(CUE_WIDTH) {
        match (&row.assignee, row.waiting_on.as_slice()) {
            (Some(name), _) => {
                vec![Span::raw(abbreviate(name, usize::from(CUE_WIDTH))).fg(MUTED)]
            }
            (None, deps) if !finished && !deps.is_empty() => waiting_cue(waiting_prefix, deps),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    if cue.is_empty() {
        line.spans.push(Span::raw(truncate(&row.title, room)));
    } else {
        let title_width = room - usize::from(CUE_WIDTH) - 1;
        line.spans.push(pad(
            &truncate(&row.title, title_width),
            title_width as u16 + 1,
        ));
        line.spans
            .extend(truncate_spans(cue, usize::from(CUE_WIDTH)));
    }
    if finished {
        let grey = Style::new().fg(status_color(row.status));
        line.spans.iter_mut().for_each(|span| span.style = grey);
    }
    line
}

/// Styles enough prerequisite IDs to fill the cue and detect overflow for the ellipsis.
fn waiting_cue(prefix: &str, deps: &[TaskLink]) -> Vec<Span<'static>> {
    let grey = Style::new().fg(MUTED);
    let mut spans = vec![Span::styled(prefix.to_owned(), grey)];
    let mut width = prefix.width();
    for (i, dep) in deps.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(", ", grey));
            width += 2;
        }
        spans.push(Span::raw(dep.label.clone()).fg(status_color(dep.status)));
        width += dep.label.width();
        if width > usize::from(CUE_WIDTH) {
            break;
        }
    }
    spans
}

/// Returns the section name displayed for a board status.
pub fn status_label(status: BoardStatus) -> &'static str {
    match status {
        BoardStatus::Backlog => "Backlog",
        BoardStatus::Active => "In Progress",
        BoardStatus::Ready => "Ready",
        BoardStatus::Blocked => "Blocked",
        BoardStatus::InReview => "Review",
        BoardStatus::Done => "Done",
        BoardStatus::Canceled => "Canceled",
    }
}

/// Returns the priority name shared by the details panel and priority prompt.
pub(super) fn priority_name(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "Urgent",
        Priority::High => "High",
        Priority::Medium => "Medium",
        Priority::Low => "Low",
    }
}

/// Returns the color shared by status headings and task cues.
pub fn status_color(status: BoardStatus) -> Color {
    match status {
        BoardStatus::Backlog => Color::Blue,
        BoardStatus::Active => Color::Yellow,
        BoardStatus::Ready => Color::Green,
        BoardStatus::Blocked => Color::Red,
        BoardStatus::InReview => Color::Magenta,
        BoardStatus::Done | BoardStatus::Canceled => MUTED,
    }
}

/// Pads `text` with spaces to `width` terminal columns. Wide characters such as CJK and
/// emoji take two columns each, so counting chars would misalign the columns after them.
pub fn pad(text: &str, width: u16) -> Span<'static> {
    let gap = (width as usize).saturating_sub(text.width());
    Span::raw(format!("{text}{}", " ".repeat(gap)))
}

/// Shortens `spans` to `width` columns, ending in `…` when cut.
pub(super) fn truncate_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| s.content.width()).sum();
    if total <= width {
        return spans;
    }
    let mut room = width.saturating_sub(1);
    let mut kept = Vec::new();
    for span in spans {
        let len = span.content.width();
        if len < room {
            room -= len;
            kept.push(span);
            continue;
        }
        kept.push(Span::styled(
            format!("{}…", take_columns(&span.content, room)),
            span.style,
        ));
        break;
    }
    kept
}

/// Shortens `text` to `width` columns, ending in `…` when cut.
pub fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.width() <= width {
        return text.to_owned();
    }
    format!("{}…", take_columns(text, width.saturating_sub(1)))
}

/// Shortens a name that only needs telling apart, such as a worker, to `width` columns. Unlike
/// [`truncate`], a cut keeps the last [`TAIL_WIDTH`] columns after the `…`, as in
/// `worker-14326…349`, since names often differ only at the end. A width too narrow to keep
/// a column before the `…` cuts as `truncate` does.
pub(super) fn abbreviate(name: &str, width: usize) -> String {
    let tail = last_columns(name, TAIL_WIDTH);
    match width.checked_sub(tail.width() + 1) {
        Some(room) if room > 0 && name.width() > width => {
            format!("{}…{tail}", take_columns(name, room))
        }
        _ => truncate(name, width),
    }
}

/// Returns the longest prefix of `text` that fits in `width` columns.
fn take_columns(text: &str, width: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += c.width().unwrap_or(0);
        if used > width {
            return &text[..i];
        }
    }
    text
}

/// Returns the longest suffix of `text` that fits in `width` columns.
fn last_columns(text: &str, width: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices().rev() {
        used += c.width().unwrap_or(0);
        if used > width {
            return &text[i + c.len_utf8()..];
        }
    }
    text
}
