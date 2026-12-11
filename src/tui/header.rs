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
    ("<1..3>: ", "windows"),
    ("n: ", "new task"),
    ("Enter: ", "edit"),
    ("E: ", "editor"),
    ("p: ", "priority"),
    ("s: ", "status"),
    ("d: ", "delete"),
    ("q: ", "quit"),
];
/// Color of the key in a hint.
const KEY: Color = Color::Indexed(33);

/// Draws as many whole shortcuts as fit on one line, tightening the gaps when space is
/// limited.
pub fn render(frame: &mut Frame, area: Rect) {
    let block = panel("", false);
    let body = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(hints(usize::from(body.width))), body);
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
        line.spans.extend([
            Span::raw(space),
            Span::raw(key).fg(KEY).bold(),
            Span::raw(label),
        ]);
    }
    line
}
