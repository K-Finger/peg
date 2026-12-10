//! These tests cover the board's built-in text editing: typing and deleting at the cursor,
//! wrapping to a width, and moving by the rows the user sees.

use peg::tui::text_area::TextArea;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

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
    let layout = area.layout(10, 5);
    assert_eq!(
        layout.rows,
        ["one two ", "three four", "abcdefghij", "klmnop"]
    );
    assert_eq!(layout.cursor, (3, 6), "the cursor starts at the end");
}

#[test]
fn up_and_down_follow_wrapped_rows_and_keep_their_column() {
    let mut area = TextArea::new("one two three four\nab");
    area.layout(10, 5);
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
        area.layout(10, 5);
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
    area.layout(10, 5);
    press(&mut area, KeyCode::Up);
    press(&mut area, KeyCode::End);
    typed(&mut area, "|");
    assert_eq!(area.text(), "one two| three");
}

#[test]
fn page_up_and_down_move_by_the_page_the_layout_gave() {
    let text: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    let mut area = TextArea::new(&text.join("\n"));
    assert_eq!(area.layout(20, 4).cursor, (19, 7));
    press(&mut area, KeyCode::PageUp);
    press(&mut area, KeyCode::PageUp);
    assert_eq!(area.layout(20, 4).cursor, (11, 7));
    press(&mut area, KeyCode::PageDown);
    assert_eq!(area.layout(20, 4).cursor, (15, 7));
}

#[test]
fn wide_characters_take_two_columns() {
    let mut area = TextArea::new("日本語のテキスト");
    let layout = area.layout(10, 5);
    assert_eq!(layout.rows, ["日本語のテ", "キスト"]);
    assert_eq!(layout.cursor, (1, 6));
}
