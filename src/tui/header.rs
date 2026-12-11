//! The board header displays the keyboard shortcuts available in [`Board`](super::Board).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::widgets::panel;

/// Rows the header takes: the hint line between its borders.
pub const HEIGHT: u16 = 3;
/// The keys the hints list, each with what it does.
const KEYS: [(&str, &str); 8] = [
    ("n: ", "new"),
    ("e: ", "edit"),
    ("E: ", "editor"),
    ("r: ", "rename"),
    ("p: ", "priority"),
    ("s: ", "status"),
    ("d: ", "delete"),
    ("b: ", "dependencies"),
];
/// Color of the key in a hint.
const KEY: Color = Color::Indexed(33);

/// Draws `line` when given, as while editing a task's links, or else as many whole shortcuts
/// as fit on one line, tightening the gaps when space is limited.
pub fn render(frame: &mut Frame, area: Rect, line: Option<Line<'static>>) {
    let block = panel("", false);
    let body = block.inner(area);
    frame.render_widget(block, area);
    let line = line.unwrap_or_else(|| hints(usize::from(body.width)));
    frame.render_widget(Paragraph::new(line), body);
}

/// Styles a shortcut as the hints do: the key bold in its color, then what it does.
pub fn shortcut(key: &'static str, action: &'static str) -> [Span<'static>; 2] {
    [Span::raw(key).fg(KEY).bold(), Span::raw(action)]
}

/// Lays out whole shortcuts in at most `room` columns, with gaps of one to three columns.
fn hints(mut room: usize) -> Line<'static> {
    let labels: usize = KEYS
        .iter()
        .map(|(key, label)| key.width() + label.width())
        .sum();
    let gap_width = (room.saturating_sub(labels) / (KEYS.len() - 1)).clamp(1, 3);
    let gap = &"   "[..gap_width];
    let mut line = Line::default();
    for (i, (key, label)) in KEYS.into_iter().enumerate() {
        let space = if i == 0 { "" } else { gap };
        let width = space.len() + key.width() + label.width();
        if width > room {
            break;
        }
        room -= width;
        line.spans.push(Span::raw(space));
        line.spans.extend(shortcut(key, label));
    }
    line
}
