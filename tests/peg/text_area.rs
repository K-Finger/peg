//! These tests cover the board's built-in text box: typing and deleting at the cursor,
//! wrapping to its width, moving by the rows the user sees, and scrolling the cursor into view.

use peg::tui::text_area::TextArea;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Color;
use ratatui::{Terminal, layout::Position};

#[test]
fn fills_the_inside_of_the_box_grey_but_not_its_border() {
    let mut area = TextArea::new("text");
    let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
    terminal
        .draw(|f| area.render(f, f.area(), "Description", true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let grey = Color::Indexed(236);
    // The padding column, the text, and the empty rows under it are all grey.
    for (x, y) in [(1, 1), (2, 1), (10, 1), (18, 3)] {
        assert_eq!(buffer[(x, y)].bg, grey, "inside at ({x}, {y})");
    }
    for (x, y) in [(0, 0), (0, 2), (19, 2), (5, 4)] {
        assert_ne!(buffer[(x, y)].bg, grey, "border at ({x}, {y})");
    }
}

/// Draws `area` in a box `width` columns wide and `height` rows tall, returning the text rows
/// inside it and the terminal cursor. The box takes two columns of border and padding on each
/// side, and one column stays free for the cursor, so text wraps at `width - 5`.
fn draw(area: &mut TextArea, width: u16, height: u16) -> (Vec<String>, Position) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|f| area.render(f, f.area(), "Description", true))
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    let rows = (1..height - 1)
        .map(|y| {
            let line: String = (2..width - 2).map(|x| buffer[(x, y)].symbol()).collect();
            line.trim_end().to_owned()
        })
        .collect();
    let cursor = terminal.get_cursor_position().unwrap();
    (rows, cursor)
}

fn press(area: &mut TextArea, code: KeyCode) {
    area.handle_key(KeyEvent::from(code));
}

fn typed(area: &mut TextArea, text: &str) {
    for c in text.chars() {
        press(area, KeyCode::Char(c));
    }
}

#[test]
fn types_and_deletes_at_the_cursor() {
    let mut area = TextArea::new("hello");
    press(&mut area, KeyCode::Left);
    press(&mut area, KeyCode::Left);
    typed(&mut area, "X");
    press(&mut area, KeyCode::Delete);
    press(&mut area, KeyCode::Home);
    press(&mut area, KeyCode::Delete);
    press(&mut area, KeyCode::End);
    press(&mut area, KeyCode::Backspace);
    press(&mut area, KeyCode::Enter);
    typed(&mut area, "next");
    assert_eq!(area.text(), "elX\nnext");
}

#[test]
fn keys_it_does_not_use_go_back_to_the_board() {
    let mut area = TextArea::new("text");
    assert!(!area.handle_key(KeyEvent::from(KeyCode::Tab)));
    assert!(!area.handle_key(KeyEvent::from(KeyCode::Esc)));
    assert!(area.handle_key(KeyEvent::from(KeyCode::Char('x'))));
}

#[test]
fn wraps_at_spaces_and_breaks_words_wider_than_a_row() {
    let mut area = TextArea::new("one two three four\nabcdefghijklmnop");
    // Text wraps at 10 columns.
    let (rows, _) = draw(&mut area, 15, 8);
    assert_eq!(
        rows,
        ["one two", "three four", "abcdefghij", "klmnop", "", ""]
    );
}

#[test]
fn up_and_down_follow_wrapped_rows_and_keep_their_column() {
    let mut area = TextArea::new("one two three four\nab");
    draw(&mut area, 15, 8);
    // From the end of "ab", up lands on "three four" at column 2, then "one two".
    press(&mut area, KeyCode::Up);
    typed(&mut area, "^");
    assert_eq!(area.text(), "one two th^ree four\nab");
    press(&mut area, KeyCode::Backspace);
    press(&mut area, KeyCode::Up);
    typed(&mut area, "^");
    assert_eq!(area.text(), "on^e two three four\nab");

    // A short row clamps the column, and the next row in the same run of moves gets it back.
    let start = |area: &mut TextArea| {
        draw(area, 15, 8);
        press(area, KeyCode::Left);
        press(area, KeyCode::Left);
        press(area, KeyCode::Up);
    };
    let mut area = TextArea::new("abcdef\nab\nabcdef");
    start(&mut area);
    typed(&mut area, "^");
    assert_eq!(area.text(), "abcdef\nab^\nabcdef");

    let mut area = TextArea::new("abcdef\nab\nabcdef");
    start(&mut area);
    press(&mut area, KeyCode::Up);
    typed(&mut area, "^");
    assert_eq!(area.text(), "abcd^ef\nab\nabcdef");
}

#[test]
fn end_on_a_wrapped_row_stops_before_the_next_row() {
    let mut area = TextArea::new("one two three");
    draw(&mut area, 15, 8);
    press(&mut area, KeyCode::Up);
    press(&mut area, KeyCode::End);
    typed(&mut area, "|");
    assert_eq!(area.text(), "one two| three");
}

#[test]
fn scrolls_to_keep_the_cursor_in_view() {
    let text: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    let mut area = TextArea::new(&text.join("\n"));
    // Four rows of text fit; the cursor starts at the end.
    let (rows, cursor) = draw(&mut area, 20, 6);
    assert_eq!(rows, ["line 17", "line 18", "line 19", "line 20"]);
    assert_eq!(cursor, Position::new(2 + 7, 4));

    press(&mut area, KeyCode::PageUp);
    press(&mut area, KeyCode::PageUp);
    let (rows, cursor) = draw(&mut area, 20, 6);
    assert_eq!(rows[0], "line 12");
    assert_eq!(cursor.y, 1);
}

#[test]
fn wide_characters_take_two_columns() {
    let mut area = TextArea::new("日本語のテキスト");
    // Text wraps at 10 columns: five wide characters a row.
    let (rows, cursor) = draw(&mut area, 15, 5);
    // The test buffer holds a blank cell after each wide character.
    let rows: Vec<String> = rows.iter().map(|r| r.replace(' ', "")).collect();
    assert_eq!(rows, ["日本語のテ", "キスト", ""]);
    assert_eq!(cursor, Position::new(2 + 6, 2));
}
