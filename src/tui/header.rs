//! The board header displays the keyboard shortcuts available in [`Board`](super::Board).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::widgets::panel;

/// Rows the header takes: the hint line between its borders.
pub const HEIGHT: u16 = 3;
/// The keys the hints list, each with what it does.
const KEYS: [(char, &str); 7] = [
    ('n', "new"),
    ('e', "edit"),
    ('E', "editor"),
    ('r', "rename"),
    ('p', "priority"),
    ('s', "status"),
    ('d', "delete"),
];
/// Color of the key in a hint.
const KEY: Color = Color::Indexed(33);

/// Draws the board's keyboard shortcuts on a single line.
pub fn render(frame: &mut Frame, area: Rect) {
    let mut line = Line::default();
    for (i, (key, label)) in KEYS.iter().enumerate() {
        if i > 0 {
            line.spans.push(Span::raw("   "));
        }
        line.spans
            .push(Span::raw(format!("{key}: ")).fg(KEY).bold());
        line.spans.push(Span::raw(*label));
    }
    frame.render_widget(Paragraph::new(line).block(panel("", false)), area);
}
