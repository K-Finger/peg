//! `activity.rs` is the Activity panel under the `[1]` Tasks panel. [`Activity`] lists the
//! project's latest events one per line, newest first, and scrolls with the mouse wheel or,
//! once `3` focuses it, the motion keys.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Motion;
use super::view::ActivityEntry;
use super::widgets::{MUTED, panel, truncate_spans};
use crate::time::format_utc;

/// [`Activity`] is the Activity panel's events and scroll position.
#[derive(Default)]
pub struct Activity {
    entries: Vec<ActivityEntry>,
    /// Index of the first entry shown.
    offset: usize,
    /// Entries the panel showed at its last render, which bounds scrolling.
    page: usize,
}

impl Activity {
    /// Creates an empty panel.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the listed events, keeping the scroll position.
    pub fn set_entries(&mut self, entries: Vec<ActivityEntry>) {
        self.entries = entries;
    }

    /// Returns whether there are no events to list.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Scrolls one line, or to either end, stopping once the last entry is in view.
    pub fn scroll(&mut self, motion: Motion) {
        let last = self.entries.len().saturating_sub(self.page);
        self.offset = match motion {
            Motion::Next => (self.offset + 1).min(last),
            Motion::Previous => self.offset.saturating_sub(1),
            Motion::First => 0,
            Motion::Last => last,
        };
    }

    /// Draws the visible entries into `area`, the border in the focus color while `focused`.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = panel("[3]-Activity", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.page = usize::from(body.height);
        // A reload can shorten the list below the scroll position.
        self.offset = self
            .offset
            .min(self.entries.len().saturating_sub(self.page));
        let lines: Vec<Line> = self
            .entries
            .iter()
            .skip(self.offset)
            .take(self.page)
            .map(|entry| entry_line(entry, body.width))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}

/// Lays out an entry as `14:03 codex #12 status ready -> done`, the time and actor grey, cut
/// to `width` columns.
fn entry_line(entry: &ActivityEntry, width: u16) -> Line<'static> {
    let stamp = format_utc(entry.at);
    // `format_utc` gives the date, a space, then the UTC hours and minutes.
    let clock = stamp.rsplit_once(' ').map_or(stamp.as_str(), |(_, time)| time);
    let mut spans = vec![
        Span::raw(format!("{clock} ")).fg(MUTED),
        Span::raw(format!("{} ", entry.actor)).fg(MUTED),
    ];
    if let Some(task) = &entry.task {
        spans.push(Span::raw(format!("{task} ")));
    }
    spans.push(Span::raw(entry.summary.clone()));
    Line::from(truncate_spans(spans, usize::from(width)))
}
