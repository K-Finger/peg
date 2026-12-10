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
const KEYS: [(&str, &str); 7] = [
    ("n: ", "new"),
    ("e: ", "edit"),
    ("E: ", "editor"),
    ("r: ", "rename"),
    ("p: ", "priority"),
    ("s: ", "status"),
    ("d: ", "delete"),
];
/// Color of the key in a hint.
const KEY: Color = Color::Indexed(33);

/// Draws whole shortcuts on one line, tightening the gaps when space is limited.
pub fn render(frame: &mut Frame, area: Rect) {
    let block = panel("", false);
    let mut room = usize::from(block.inner(area).width);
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
    frame.render_widget(Paragraph::new(line).block(block), area);
}
