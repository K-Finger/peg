//! `activity.rs` is the Activity panel under the `[1]` Tasks panel. [`Activity`] lists the
//! project's latest events one per line, newest at the bottom like a log, and scrolls with the
//! mouse wheel or, once `3` focuses it, the motion keys.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Motion;
use super::view::ActivityEntry;
use super::widgets::{MUTED, NAME_WIDTH, abbreviate, panel, truncate_spans};
use crate::time::format_utc;

/// [`Activity`] is the Activity panel's events and scroll position.
#[derive(Default)]
pub struct Activity {
    /// The events, oldest first.
    entries: Vec<ActivityEntry>,
    /// Entries hidden below the last one shown. Zero keeps the newest in view as events
    /// arrive.
    back: usize,
    /// Entries the panel showed at its last render, which bounds scrolling.
    page: usize,
}

impl Activity {
    /// Creates an empty panel.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the listed events, oldest first, keeping the scroll position from the bottom.
    pub fn set_entries(&mut self, entries: Vec<ActivityEntry>) {
        self.entries = entries;
    }

    /// Returns whether there are no events to list.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Scrolls one line toward newer or older events, or to either end, stopping once the
    /// oldest or newest is in view.
    pub fn scroll(&mut self, motion: Motion) {
        let oldest = self.most_back();
        self.back = match motion {
            Motion::Next => self.back.saturating_sub(1),
            Motion::Previous => (self.back + 1).min(oldest),
            Motion::First => oldest,
            Motion::Last => 0,
        };
    }

    /// Returns the farthest `back` can go: far enough to show the oldest entry at the top.
    fn most_back(&self) -> usize {
        self.entries.len().saturating_sub(self.page)
    }

    /// Draws the visible entries into `area`, the border in the focus color while `focused`.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = panel("[3]-Activity", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.page = usize::from(body.height);
        // A reload can shorten the list below the scroll position.
        self.back = self.back.min(self.most_back());
        let start = self.most_back() - self.back;
        let lines: Vec<Line> = self
            .entries
            .iter()
            .skip(start)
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
    let clock = stamp
        .rsplit_once(' ')
        .map_or(stamp.as_str(), |(_, time)| time);
    let mut spans = vec![
        Span::raw(format!("{clock} ")).fg(MUTED),
        Span::raw(format!("{} ", abbreviate(&entry.actor, NAME_WIDTH))).fg(MUTED),
    ];
    if let Some(task) = &entry.task {
        spans.push(Span::raw(format!("{task} ")));
    }
    spans.push(Span::raw(entry.summary.clone()));
    Line::from(truncate_spans(spans, usize::from(width)))
}
