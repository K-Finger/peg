//! These tests exercise board navigation, task creation, and rendering. Ratatui's `TestBackend`
//! captures the panels at fixed terminal sizes.

use peg::editor::TaskText;
use peg::task::model::{BoardStatus, Priority, TaskStatus};
use peg::tui::task_details::{TaskDetail, TaskDetails};
use peg::tui::task_list::{TaskList, TaskRow};
use peg::tui::view::ActivityEntry;
use peg::tui::{Board, Command, Focus, TaskEdit};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::style::Color;
use ratatui::{Frame, Terminal};

fn row(seq: i64, status: BoardStatus) -> TaskRow {
    TaskRow {
        key: format!("#{seq}"),
        label: format!("#{seq}"),
        title: format!("Task {seq}"),
        status,
        assignee: None,
    }
}

fn detail(row: TaskRow) -> TaskDetail {
    TaskDetail {
        row,
        priority: Priority::Medium,
        description: None,
        acceptance_criteria: None,
        dependencies: Vec::new(),
        blocking: Vec::new(),
    }
}

fn board(rows: Vec<TaskRow>) -> Board {
    Board::new(rows.into_iter().map(detail).collect())
}

/// Draws with `draw` and returns the buffer.
fn draw(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(draw).unwrap();
    terminal.backend().buffer().clone()
}

/// Returns rendered lines with trailing padding removed.
fn lines(buffer: &Buffer) -> Vec<String> {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            let line: String = (0..area.width).map(|x| buffer[(x, y)].symbol()).collect();
            line.trim_end().to_owned()
        })
        .collect()
}

/// Renders the focused task list at the specified terminal size.
fn render_list(list: &mut TaskList, width: u16, height: u16) -> Vec<String> {
    lines(&draw(width, height, |f| list.render(f, f.area(), true)))
}

/// Renders one task in the focused details panel at the specified terminal size.
fn render_details(detail: &TaskDetail, width: u16, height: u16) -> Vec<String> {
    let mut panel = TaskDetails::new();
    panel.show(Some(detail));
    lines(&draw(width, height, |f| {
        panel.render(f, f.area(), Some(detail), true)
    }))
}

/// Draws the whole board, as the event loop does before reading each key.
fn render_board(board: &mut Board, width: u16, height: u16) -> Vec<String> {
    lines(&draw(width, height, |f| board.draw(f)))
}

/// Measures a navigation key and full board draw near the end of a large task list.
#[test]
#[ignore = "benchmark"]
fn board_navigation_and_draw() {
    for count in [100, 10_000] {
        let mut board = board((1..=count).map(|n| row(n, BoardStatus::Ready)).collect());
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        press(&mut board, "G");
        terminal.draw(|frame| board.draw(frame)).unwrap();
        let start = std::time::Instant::now();
        for i in 0..100 {
            press(&mut board, if i % 2 == 0 { "k" } else { "j" });
            terminal.draw(|frame| board.draw(frame)).unwrap();
        }
        println!(
            "{count} tasks: {:?} per key and draw",
            start.elapsed() / 100
        );
    }
}

/// The inside of a panel line: border and padding stripped, trailing spaces trimmed.
fn inner(line: &str) -> &str {
    line.trim_matches('│').trim()
}

/// Character (not byte) offset of `text` in `line`, since borders and cues are multibyte.
fn char_column(line: &str, text: &str) -> usize {
    line[..line.find(text).unwrap()].chars().count()
}

/// Sends each character as a separate key press to the board.
fn press(board: &mut Board, keys: &str) {
    for c in keys.chars() {
        board.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
}

fn press_enter(board: &mut Board) -> Option<Command> {
    board.handle_key(KeyEvent::from(KeyCode::Enter))
}

fn selected_key(board: &Board) -> Option<&str> {
    board.tasks.selected().map(|r| r.key.as_str())
}

// Tasks panel

#[test]
fn groups_sections_in_workflow_order_and_omits_empty_ones() {
    let mut list = TaskList::new(vec![
        row(1, BoardStatus::Done),
        row(2, BoardStatus::Ready),
        row(3, BoardStatus::Active),
        row(4, BoardStatus::Ready),
        row(5, BoardStatus::InReview),
        row(6, BoardStatus::Blocked),
        row(7, BoardStatus::Backlog),
    ]);
    let headers: Vec<String> = render_list(&mut list, 60, 18)
        .into_iter()
        .filter(|l| l.contains('▼') || l.contains('▶'))
        .map(|l| inner(&l).to_owned())
        .collect();
    assert_eq!(
        headers,
        [
            "▼ Review",
            "▼ In Progress",
            "▼ Ready",
            "▼ Blocked",
            "▼ Backlog",
            "▼ Done"
        ]
    );
}

#[test]
fn starts_with_canceled_section_collapsed() {
    let mut list = TaskList::new(vec![
        row(1, BoardStatus::Ready),
        row(2, BoardStatus::Canceled),
    ]);
    let screen = render_list(&mut list, 60, 10).join("\n");
    assert!(screen.contains("▶ Canceled"));
    assert!(!screen.contains("#2"));
}

#[test]
fn rows_end_with_the_assignee_or_nothing() {
    let mut assigned = row(1, BoardStatus::Active);
    assigned.assignee = Some("claude@devbox".into());
    let free = row(2, BoardStatus::Blocked);
    let mut list = TaskList::new(vec![assigned, free]);
    let screen = render_list(&mut list, 60, 8);
    let line = |key: &str| {
        let line = screen.iter().find(|l| l.contains(key)).unwrap();
        line.trim_end_matches([' ', '│']).to_owned()
    };
    // 56 columns inside leave the title 34 after the indent and the ID's column, which fits
    // `#1` and a space, then the assignee.
    assert!(
        line("#1").ends_with(&format!("#1 {:<34}claude@devbox", "Task 1")),
        "{screen:#?}"
    );
    assert!(line("#2").ends_with("#2 Task 2"), "{screen:#?}");
}

#[test]
fn truncates_long_titles_to_keep_the_assignee_column() {
    let mut long = row(1, BoardStatus::Active);
    long.title = "A very long title that cannot possibly fit".into();
    long.assignee = Some("codex".into());
    let mut list = TaskList::new(vec![long]);
    let screen = render_list(&mut list, 50, 8);
    let line = screen.iter().find(|l| l.contains("#1")).unwrap();
    assert!(line.contains("…"));
    assert!(line.contains("codex"));
}

#[test]
fn task_list_scrolls_and_refills_its_viewport_after_resize_and_reload() {
    let mut list = TaskList::new((1..=100).map(|n| row(n, BoardStatus::Ready)).collect());
    assert!(list.select("#99"));
    let screen = render_list(&mut list, 40, 5);
    assert!(screen[1].contains("#97 "));
    assert!(screen[3].contains("#99 "));
    let screen = render_list(&mut list, 40, 8);
    assert!(screen[1].contains("#95 "));
    assert!(screen[6].contains("#100 "));
    list.set_rows(vec![row(99, BoardStatus::Ready)]);
    let screen = render_list(&mut list, 40, 5);
    assert!(screen[1].contains("▼ Ready"));
    assert!(screen[2].contains("#99 "));
}

#[test]
fn narrow_task_rows_show_the_title_before_the_assignee() {
    let mut task = row(1, BoardStatus::Active);
    task.assignee = Some("codex".into());
    let mut list = TaskList::new(vec![task]);
    let screen = render_list(&mut list, 28, 5);
    assert!(screen[2].contains("Task 1"), "{screen:#?}");
    assert!(!screen[2].contains("codex"));
}

#[test]
fn wide_characters_keep_the_assignee_column_aligned() {
    let mut wide = row(1, BoardStatus::Active);
    wide.title = "日本語のタイトル".into();
    wide.assignee = Some("codex".into());
    let mut narrow = row(2, BoardStatus::Active);
    narrow.assignee = Some("codex".into());
    let mut list = TaskList::new(vec![wide, narrow]);

    let buffer = draw(60, 6, |f| list.render(f, f.area(), true));

    // Wide characters take two cells, so the assignee's cell column is what must match.
    let assignee_column = |y: u16| {
        (0..buffer.area.width - 1)
            .find(|&x| buffer[(x, y)].symbol() == "c" && buffer[(x + 1, y)].symbol() == "o")
            .unwrap()
    };
    assert_eq!(assignee_column(2), assignee_column(3));
}

#[test]
fn draws_done_rows_and_header_grey() {
    let mut list = TaskList::new(vec![row(1, BoardStatus::Done)]);
    let buffer = draw(60, 6, |f| list.render(f, f.area(), true));
    for y in [1, 2] {
        let colors: Vec<Color> = (1..59)
            .filter(|&x| buffer[(x, y)].symbol() != " ")
            .map(|x| buffer[(x, y)].fg)
            .collect();
        assert!(!colors.is_empty(), "line {y} is blank");
        assert!(colors.iter().all(|&fg| fg == Color::DarkGray), "line {y}");
    }
}

#[test]
fn select_expands_a_collapsed_section_and_rejects_unknown_ids() {
    let mut list = TaskList::new(vec![
        row(1, BoardStatus::Ready),
        row(2, BoardStatus::Canceled),
    ]);
    assert!(list.select("#2"));
    assert_eq!(list.selected().map(|r| r.key.as_str()), Some("#2"));
    assert!(!list.select("API-3"));
    assert_eq!(list.selected().map(|r| r.key.as_str()), Some("#2"));
}

// Details panel

#[test]
fn details_shows_the_title_and_its_fields_under_it() {
    let mut d = detail(row(24, BoardStatus::Ready));
    d.row.title = "ACP event listener".into();
    d.priority = Priority::High;
    let screen = render_details(&d, 50, 8);
    assert!(screen[0].contains("[2]-Task Details"));
    // The labels right-align against a gutter of three, the values starting in one column.
    let grid: Vec<&str> = screen[1..5].iter().map(|l| panel_text(l)).collect();
    assert_eq!(
        grid,
        [
            "   Title   ACP event listener",
            "  Status   Ready",
            "Priority   High",
            "Assignee   Unassigned",
        ],
        "{screen:#?}"
    );
}

#[test]
fn details_names_the_assignee() {
    let mut d = detail(row(8, BoardStatus::Active));
    d.row.assignee = Some("claude@devbox".into());
    let screen = render_details(&d, 50, 6);
    assert_eq!(
        panel_text(&screen[4]),
        "Assignee   claude@devbox",
        "{screen:#?}"
    );
}

#[test]
fn long_worker_names_keep_their_last_three_columns_within_sixteen() {
    let mut d = detail(row(8, BoardStatus::Active));
    d.row.assignee = Some("worker-1432687349".into());
    let screen = render_details(&d, 60, 6);
    assert_eq!(
        panel_text(&screen[4]),
        "Assignee   worker-14326…349",
        "{screen:#?}"
    );

    let mut list = TaskList::new(vec![d.row]);
    let screen = render_list(&mut list, 60, 4);
    let line = screen.iter().find(|l| l.contains("#8")).unwrap();
    assert!(
        line.trim_end_matches([' ', '│'])
            .ends_with(" worker-14326…349"),
        "{screen:#?}"
    );
}

#[test]
fn details_cuts_a_long_assignee_to_the_room_left() {
    let mut d = detail(row(8, BoardStatus::Active));
    d.row.assignee = Some("claude-opus@a-very-long-hostname".into());
    // 26 columns leave 22 inside and 11 after the labels and gutter, its last three columns
    // kept after the `…`.
    let screen = render_details(&d, 26, 6);
    assert_eq!(
        panel_text(&screen[4]),
        "Assignee   claude-…ame",
        "{screen:#?}"
    );
}

#[test]
fn details_colors_the_status_and_priority() {
    let cases = [
        (Priority::Low, Color::DarkGray),
        (Priority::Medium, Color::Yellow),
        (Priority::High, Color::Indexed(208)),
        (Priority::Urgent, Color::Red),
    ];
    for (priority, color) in cases {
        let mut d = detail(row(1, BoardStatus::Ready));
        d.priority = priority;
        let mut panel = TaskDetails::new();
        panel.show(Some(&d));
        let buffer = draw(40, 6, |f| panel.render(f, f.area(), Some(&d), true));
        // Values start after the border, padding, eight label columns, and the gutter.
        assert_eq!(
            buffer[(13, 2)].fg,
            Color::Green,
            "the status is Ready's green"
        );
        assert_eq!(buffer[(13, 3)].fg, color, "{priority:?}");
    }
}

#[test]
fn enter_on_the_status_or_priority_asks_for_a_new_one() {
    let mut b = three_section_board();
    render_board(&mut b, 100, 12);
    press(&mut b, "2gj");
    press_enter(&mut b);
    let screen = render_board(&mut b, 100, 12).join("\n");
    assert!(screen.contains("Move #1"), "{screen}");
    press_code(&mut b, KeyCode::Esc);
    press(&mut b, "j");
    press_enter(&mut b);
    let screen = render_board(&mut b, 100, 12).join("\n");
    assert!(screen.contains("Priority of #1"), "{screen}");
}

#[test]
fn details_shows_sections_in_order_and_hides_empty_ones() {
    let mut d = detail(row(1, BoardStatus::Ready));
    d.description = Some("Does a thing.".into());
    d.acceptance_criteria = Some("[ ] It works".into());
    d.blocking = vec![row(2, BoardStatus::Blocked)];
    let screen = render_details(&d, 50, 24);
    let line_of = |text: &str| screen.iter().position(|l| l.contains(text));
    // The description and criteria open with their title set into a separator, as does the
    // Dependencies section.
    let description = line_of("─ Description ─").expect("description separator");
    let dependencies = line_of("Blocks").expect("dependencies");
    let criteria = line_of("─ Acceptance Criteria ─").expect("criteria separator");
    assert!(
        description < dependencies && dependencies < criteria,
        "{screen:#?}"
    );
}

#[test]
fn details_wraps_the_title_and_the_description_as_the_editor_does() {
    let mut d = detail(row(1, BoardStatus::Ready));
    d.row.title = "Consume and normalize every agent event".into();
    d.description = Some("- one two three four five six".into());
    let screen = render_details(&d, 30, 16);
    // 30 columns leave 26 inside the panel and 25 for text, one kept for the cursor past a
    // full line.
    // The title wraps beside its label, in the 15 columns after the labels and gutter.
    assert_eq!(
        panel_text(&screen[1]),
        "   Title   Consume and",
        "{screen:#?}"
    );
    assert!(
        panel_text(&screen[2]).starts_with("           normalize"),
        "{screen:#?}"
    );
    let bullet = screen.iter().position(|l| l.contains("- one")).unwrap();
    assert_eq!(
        screen[bullet],
        section_row("- one two three four"),
        "{screen:#?}"
    );
    // No hanging indent, so the text does not move when editing starts.
    assert_eq!(screen[bullet + 1], section_row("five six"), "{screen:#?}");
}

#[test]
fn details_draws_the_description_and_criteria_under_separators() {
    let mut d = detail(row(1, BoardStatus::Ready));
    d.description = Some("Does a thing.".into());
    d.acceptance_criteria = Some("- [ ] It works".into());
    let screen = render_details(&d, 30, 22);
    let top = screen
        .iter()
        .position(|l| l.contains("─ Description"))
        .unwrap_or_else(|| panic!("{screen:#?}"));
    // Each separator spans the panel's 26 inner columns, with a blank line under it and no
    // box around the text. The Dependencies section comes between, its boxes under its
    // title, even with nothing in them.
    assert_eq!(screen[top], format!("│ ─ Description {} │", "─".repeat(12)));
    assert_eq!(screen[top + 1], section_row(""));
    assert_eq!(screen[top + 2], section_row("Does a thing."));
    assert_eq!(screen[top + 3], section_row(""));
    assert!(screen[top + 4].contains("─ Dependencies"), "{screen:#?}");
    assert!(screen[top + 6].contains("╭ Depends"), "{screen:#?}");
    assert_eq!(
        screen[top + 10],
        format!("│ ─ Acceptance Criteria {} │", "─".repeat(4))
    );
    assert_eq!(screen[top + 11], section_row(""));
    assert_eq!(screen[top + 12], section_row("- [ ] It works"));
}

/// A text row under a separator in a 30-column details panel.
fn section_row(text: &str) -> String {
    format!("│ {text:<26} │")
}

/// A task as the dependencies example in PEG-16 names it.
fn titled(seq: i64, title: &str, status: BoardStatus) -> TaskRow {
    TaskRow {
        title: title.into(),
        ..row(seq, status)
    }
}

/// #24 with three prerequisites and two dependents, as in the PEG-16 example.
fn graph_detail() -> TaskDetail {
    TaskDetail {
        dependencies: vec![
            titled(4, "Storage", BoardStatus::Done),
            titled(9, "CLI parser", BoardStatus::Active),
            titled(25, "Config", BoardStatus::Ready),
        ],
        blocking: vec![
            titled(15, "Tests", BoardStatus::Blocked),
            titled(16, "Streaming", BoardStatus::Blocked),
        ],
        ..detail(titled(24, "ACP listener", BoardStatus::Ready))
    }
}

/// A details panel line without its left border and padding or its right border, keeping
/// its leading spaces.
fn panel_text(line: &str) -> &str {
    line.strip_prefix("│ ")
        .unwrap_or(line)
        .trim_end_matches('│')
        .trim_end()
}

#[test]
fn details_lists_what_the_task_depends_on_beside_what_it_is_blocking() {
    let d = graph_detail();
    let buffer = draw(60, 24, |f| {
        let mut panel = TaskDetails::new();
        panel.show(Some(&d));
        panel.render(f, f.area(), Some(&d), false)
    });
    let screen = lines(&buffer);
    let top = screen
        .iter()
        .position(|l| l.contains("╭ Depends on…"))
        .unwrap_or_else(|| panic!("{screen:#?}"));
    let list: Vec<&str> = screen[top..top + 6].iter().map(|l| panel_text(l)).collect();
    // 56 columns inside make two boxes of 27 with a gap of 2 between them.
    assert_eq!(
        list,
        [
            "╭ Depends on… ────────────╮  ╭ Blocks… ────────────────╮",
            "│ + Add                   │  │ + Add                   │",
            "│ #4  Storage             │  │ #15 Tests               │",
            "│ #9  CLI parser          │  │ #16 Streaming           │",
            "│ #25 Config              │  │                         │",
            "╰─────────────────────────╯  ╰─────────────────────────╯",
        ],
        "{screen:#?}"
    );
    // The panel's border and padding put the section's column 0 at column 2.
    let cell = |text: &str, y: usize| {
        let x = 2 + char_column(list[y], text);
        &buffer[(x as u16, (top + y) as u16)]
    };
    assert_eq!(
        cell("Depends on", 0).fg,
        Color::LightBlue,
        "headings are blue"
    );
    assert_eq!(cell("Blocks", 0).fg, Color::LightBlue);
    assert_eq!(cell("╭", 0).fg, Color::DarkGray, "the boxes are grey");
    assert_eq!(
        cell("#9", 3).fg,
        Color::Yellow,
        "IDs take their status color"
    );
    assert_eq!(cell("#15", 2).fg, Color::Red);
    assert_eq!(
        cell("Storage", 2).fg,
        Color::DarkGray,
        "done tasks are grey"
    );
}

#[test]
fn details_shows_its_move_keys_in_the_bottom_border_only_while_focused() {
    let mut b = three_section_board();
    let bottom = |b: &mut Board| render_board(b, 100, 12)[11].clone();
    assert!(!bottom(&mut b).contains("h/j/k/l: move"), "tasks focused");
    press(&mut b, "2");
    // The details panel's bottom border starts at column 58.
    let line = bottom(&mut b);
    let border: String = line.chars().skip(58).collect();
    assert!(
        border.ends_with("h/j/k/l: move  Enter: edit ╯"),
        "at the right: {line}"
    );
}

#[test]
fn each_dependency_list_starts_with_add_even_when_empty() {
    let mut d = detail(row(1, BoardStatus::Ready));
    d.blocking = vec![row(2, BoardStatus::Blocked)];
    let screen = render_details(&d, 60, 24);
    let top = screen
        .iter()
        .position(|l| l.contains("Depends on"))
        .unwrap_or_else(|| panic!("{screen:#?}"));
    let rows: Vec<&str> = screen[top + 1..top + 4]
        .iter()
        .map(|l| panel_text(l))
        .collect();
    assert_eq!(
        rows,
        [
            "│ + Add                   │  │ + Add                   │",
            "│                         │  │ #2 Task 2               │",
            "╰─────────────────────────╯  ╰─────────────────────────╯"
        ],
        "{screen:#?}"
    );
}

#[test]
fn clicking_a_task_in_either_dependency_list_jumps_to_it() {
    let mut one = detail(row(1, BoardStatus::Ready));
    one.dependencies = vec![row(2, BoardStatus::Ready)];
    one.blocking = vec![row(3, BoardStatus::Blocked)];
    let tasks = vec![
        one,
        detail(row(2, BoardStatus::Ready)),
        detail(row(3, BoardStatus::Blocked)),
    ];
    let mut b = Board::new(tasks.clone());
    let screen = render_board(&mut b, 100, 24);
    let y = screen
        .iter()
        .position(|l| details_part(l).contains("#2") && details_part(l).contains("#3"))
        .unwrap_or_else(|| panic!("{screen:#?}"));
    assert_eq!(click(&mut b, char_column(&screen[y], "#3 "), y), None);
    assert_eq!(selected_key(&b), Some("#3"));

    let mut b = Board::new(tasks);
    render_board(&mut b, 100, 24);
    let x = screen[y]
        .rfind("#2")
        .map(|i| screen[y][..i].chars().count())
        .unwrap();
    click(&mut b, x, y);
    assert_eq!(selected_key(&b), Some("#2"));
}

#[test]
fn details_scrolls_to_the_end_of_a_long_dependency_list() {
    let deps: Vec<TaskRow> = (100..140).map(|seq| row(seq, BoardStatus::Done)).collect();
    let mut b = Board::new(vec![TaskDetail {
        dependencies: deps,
        ..detail(row(1, BoardStatus::Ready))
    }]);
    render_board(&mut b, 100, 12);
    press(&mut b, "2G");
    let screen = render_board(&mut b, 100, 12).join("\n");
    assert!(screen.contains("#139"));
    assert!(!screen.contains("#100"));
}

// Board

#[test]
fn selects_first_task_and_moves_with_vim_motions_clamped_at_ends() {
    let mut b = board(vec![
        row(1, BoardStatus::Active),
        row(2, BoardStatus::Ready),
    ]);
    assert_eq!(selected_key(&b), Some("#1"));
    press(&mut b, "j");
    assert_eq!(selected_key(&b), None, "cursor is on the Ready header");
    press(&mut b, "jjj");
    assert_eq!(selected_key(&b), Some("#2"));
    press(&mut b, "g");
    assert_eq!(selected_key(&b), None, "cursor is on the first header");
    press(&mut b, "kG");
    assert_eq!(selected_key(&b), Some("#2"));
}

#[test]
fn za_collapses_the_cursor_section_and_expands_it_again() {
    let mut b = board(vec![
        row(1, BoardStatus::Ready),
        row(2, BoardStatus::Ready),
        row(3, BoardStatus::Done),
    ]);
    press(&mut b, "za");
    assert_eq!(
        selected_key(&b),
        None,
        "cursor moves to the collapsed header"
    );
    press(&mut b, "j");
    assert_eq!(selected_key(&b), None, "next line is the Done header");
    press(&mut b, "j");
    assert_eq!(selected_key(&b), Some("#3"));
    press(&mut b, "ggzaj");
    assert_eq!(selected_key(&b), Some("#1"));
}

#[test]
fn number_keys_move_focus_and_j_then_moves_only_the_focused_panel() {
    let mut b = board(vec![row(1, BoardStatus::Ready), row(2, BoardStatus::Ready)]);
    render_board(&mut b, 100, 12);
    press(&mut b, "2");
    assert_eq!(b.focus(), Focus::Details);
    press(&mut b, "jj");
    assert_eq!(selected_key(&b), Some("#1"), "tasks cursor stays put");
    press(&mut b, "1j");
    assert_eq!(b.focus(), Focus::Tasks);
    assert_eq!(selected_key(&b), Some("#2"));
}

#[test]
fn enter_on_a_dependency_row_jumps_to_that_task() {
    let mut one = detail(row(1, BoardStatus::Ready));
    one.dependencies = vec![row(2, BoardStatus::Canceled)];
    let mut b = Board::new(vec![one, detail(row(2, BoardStatus::Canceled))]);
    render_board(&mut b, 100, 12);
    // The cursor visits the title, status, priority, assignee, empty description, and
    // `+ Add`, skipping blank lines and borders; the dependency's row is next.
    press(&mut b, "2jjjjjj");
    press_enter(&mut b);
    assert_eq!(
        selected_key(&b),
        Some("#2"),
        "collapsed Canceled section opens"
    );
    assert_eq!(b.focus(), Focus::Details);
    let screen = render_board(&mut b, 100, 12);
    assert!(
        screen[4].contains("Task 2") && screen[5].contains("Canceled"),
        "{screen:#?}"
    );
}

#[test]
fn the_details_cursor_moves_over_the_dependency_lists_as_a_grid() {
    let mut one = detail(row(1, BoardStatus::Ready));
    one.dependencies = vec![row(2, BoardStatus::Ready), row(3, BoardStatus::Ready)];
    one.blocking = vec![row(4, BoardStatus::Ready)];
    let others = (2..=4).map(|n| detail(row(n, BoardStatus::Ready)));
    let mut b = Board::new(std::iter::once(one).chain(others).collect());
    render_board(&mut b, 100, 24);
    // After the title, fields, description, and `+ Add` come #2 and #3, #4 beside #2.
    let cell_bg = |b: &mut Board, label: &str| {
        let buffer = draw(100, 24, |f| b.draw(f));
        let screen = lines(&buffer);
        let y = screen
            .iter()
            .position(|l| details_part(l).contains(label))
            .unwrap_or_else(|| panic!("{screen:#?}"));
        let x = char_column(&screen[y], label) as u16;
        buffer[(x, y as u16)].bg
    };
    press(&mut b, "2jjjjjj");
    assert_eq!(cell_bg(&mut b, "#2 "), Color::Indexed(24));
    press(&mut b, "j");
    assert_eq!(cell_bg(&mut b, "#3 "), Color::Indexed(24));
    press(&mut b, "l");
    assert_eq!(
        cell_bg(&mut b, "#3 "),
        Color::Indexed(24),
        "nothing beside #3"
    );
    press(&mut b, "kl");
    assert_eq!(
        cell_bg(&mut b, "#4 "),
        Color::Indexed(24),
        "the blocked task"
    );
    // The mark runs across the inside of the Blocks box, which ends before its padding and
    // side at column 95.
    let buffer = draw(100, 24, |f| b.draw(f));
    let screen = lines(&buffer);
    let y = screen
        .iter()
        .position(|l| details_part(l).contains("#4 "))
        .unwrap() as u16;
    assert_eq!(buffer[(95, y)].bg, Color::Indexed(24), "{screen:#?}");
    assert_ne!(
        buffer[(97, y)].bg,
        Color::Indexed(24),
        "the box's side is not marked"
    );
    assert_ne!(
        cell_bg(&mut b, "#2 "),
        Color::Indexed(24),
        "only its cell is marked"
    );
    press_enter(&mut b);
    assert_eq!(selected_key(&b), Some("#4"));
}

#[test]
fn enter_in_details_edits_the_field_under_the_cursor() {
    let mut d = detail(row(1, BoardStatus::Ready));
    d.description = Some("Desc".into());
    d.acceptance_criteria = Some("Crit".into());
    let mut b = Board::new(vec![d]);
    render_board(&mut b, 100, 24);
    // The cursor moves from the top line to the title, then down to the criteria last.
    start_rename(&mut b);
    assert!(
        renaming(&render_board(&mut b, 100, 24)),
        "Enter on the title renames"
    );
    press_code(&mut b, KeyCode::Esc);
    assert_eq!(b.focus(), Focus::Details);

    press(&mut b, "G");
    press_enter(&mut b);
    press(&mut b, "!");
    let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let Some(Command::EditTask {
        edit: TaskEdit::Text { edited, .. },
        ..
    }) = b.handle_key(save)
    else {
        panic!("Ctrl+S saves the criteria");
    };
    assert_eq!(edited.description.as_deref(), Some("Desc"));
    assert!(
        edited
            .acceptance_criteria
            .as_deref()
            .unwrap_or_default()
            .contains('!'),
        "Enter on the criteria types into them: {edited:?}"
    );
}

#[test]
fn update_keeps_the_selected_task_and_details_cursor() {
    let mut b = board(vec![row(1, BoardStatus::Ready), row(2, BoardStatus::Ready)]);
    render_board(&mut b, 100, 12);
    // Select #2, focus details, and move its cursor from the title to the status line.
    press(&mut b, "jj2j");
    // #2 starts and moves to the top section; #3 appears above it.
    b.update(vec![
        detail(row(3, BoardStatus::InReview)),
        detail(row(2, BoardStatus::Active)),
        detail(row(1, BoardStatus::Ready)),
    ]);
    assert_eq!(selected_key(&b), Some("#2"));
    // The details panel starts at column 58 under the 3-row header; its text starts after
    // border and padding, the status line right under the title.
    let buffer = draw(100, 12, |f| b.draw(f));
    let highlighted: Vec<u16> = (4..11)
        .filter(|&y| buffer[(60, y)].bg == Color::Indexed(24))
        .collect();
    assert_eq!(highlighted, [5], "the status line keeps the cursor");
}

#[test]
fn details_cursor_follows_its_dependency_row_when_a_reload_moves_it() {
    let with = |deps: Vec<TaskRow>| TaskDetail {
        dependencies: deps,
        ..detail(row(1, BoardStatus::Ready))
    };
    let others = || [7, 8].map(|n| detail(row(n, BoardStatus::Ready)));
    let mut b = Board::new(
        [with(vec![row(8, BoardStatus::Ready)])]
            .into_iter()
            .chain(others())
            .collect(),
    );
    render_board(&mut b, 100, 20);
    // Put the details cursor on the #8 dependency row, above the criteria's `None`, then
    // reload with #7 listed above it.
    press(&mut b, "2Gk");

    b.update(
        [with(vec![
            row(7, BoardStatus::Ready),
            row(8, BoardStatus::Ready),
        ])]
        .into_iter()
        .chain(others())
        .collect(),
    );
    press_enter(&mut b);

    assert_eq!(selected_key(&b), Some("#8"));
}

#[test]
fn header_panel_lists_key_hints_on_one_line_above_the_panels() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);
    let screen = render_board(&mut b, 100, 12);
    let hints = [
        "<1..3>: windows",
        "n: new task",
        "Enter: edit",
        "E: editor",
        "p: priority",
        "s: status",
        "d: delete",
        "q: quit",
    ]
    .join("  ");
    assert_eq!(inner(&screen[1]), hints, "{screen:#?}");
    assert!(screen[3].starts_with("╭[1]"), "{screen:#?}");
    // Narrower headers keep the hints that fit, from the first.
    let narrow = render_board(&mut b, 80, 12);
    assert!(inner(&narrow[1]).ends_with("s: status"), "{narrow:#?}");
    let tiny = render_board(&mut b, 22, 12);
    assert_eq!(inner(&tiny[1]), "<1..3>: windows", "{tiny:#?}");
}

#[test]
fn task_rows_draw_the_assignee_grey() {
    let claimed = TaskRow {
        assignee: Some("codex".into()),
        ..row(1, BoardStatus::Active)
    };
    let mut list = TaskList::new(vec![claimed]);
    let buffer = draw(60, 4, |f| list.render(f, f.area(), true));
    let line = &lines(&buffer)[2];
    let x = char_column(line, "codex") as u16;
    assert_eq!(buffer[(x, 2)].fg, Color::DarkGray);
}

/// A board with one task in each of In Progress (#1), Ready (#2), and Blocked (#3). Its
/// lines are: header, #1, header, #2, header, #3, with the cursor on #1.
fn three_section_board() -> Board {
    board(vec![
        row(1, BoardStatus::Active),
        row(2, BoardStatus::Ready),
        row(3, BoardStatus::Blocked),
    ])
}

fn create(title: &str) -> Option<Command> {
    Some(Command::CreateTask {
        title: title.into(),
    })
}

#[test]
fn n_creates_a_backlog_task_from_the_selected_task() {
    let mut b = three_section_board();
    press(&mut b, "jjn");
    // Keys that would quit or move type into the prompt instead.
    press(&mut b, "quick job");
    assert_eq!(press_enter(&mut b), create("quick job"));
    assert!(!b.should_quit());
    assert_eq!(selected_key(&b), Some("#2"), "cursor stays put");
}

#[test]
fn n_creates_a_backlog_task_whichever_section_is_selected() {
    // The lines are: Review header, #1, In Progress header, #2, Blocked header, #3, with the
    // cursor on #1. Try a Review task, the Review header, an In Progress task, and Blocked.
    for keys in ["n", "kn", "jjn", "jjjn"] {
        let mut b = board(vec![
            row(1, BoardStatus::InReview),
            row(2, BoardStatus::Active),
            row(3, BoardStatus::Blocked),
        ]);
        press(&mut b, keys);
        let screen = render_board(&mut b, 100, 12);
        assert!(
            screen.iter().any(|l| l.contains("New task in Backlog")),
            "{keys}: {screen:#?}"
        );
        press(&mut b, "x");
        assert_eq!(press_enter(&mut b), create("x"), "{keys}");
    }
}

#[test]
fn n_on_an_empty_board_creates_a_backlog_task() {
    let mut b = board(Vec::new());
    press(&mut b, "nfirst");
    assert_eq!(press_enter(&mut b), create("first"));
}

#[test]
fn n_in_the_details_panel_creates_a_backlog_task() {
    let mut b = three_section_board();
    // Focus details, move onto a row there, then press n.
    press(&mut b, "jj2jn");
    let screen = render_board(&mut b, 100, 12);
    assert!(
        screen.iter().any(|l| l.contains("New task in Backlog")),
        "{screen:#?}"
    );
    press(&mut b, "x");
    assert_eq!(press_enter(&mut b), create("x"));
}

#[test]
fn n_types_into_an_open_edit_instead_of_starting_a_task() {
    let mut b = three_section_board();
    press(&mut b, "jj");
    start_rename(&mut b);
    press(&mut b, "n");
    let screen = render_board(&mut b, 100, 12);
    assert!(
        !screen.iter().any(|l| l.contains("New task in")),
        "{screen:#?}"
    );
}

#[test]
fn new_task_prompt_draws_centered_over_the_panels_and_edits_its_text() {
    let mut b = three_section_board();
    press(&mut b, "jjnabd");
    b.handle_key(KeyEvent::from(KeyCode::Backspace));
    press(&mut b, "c");
    let screen = render_board(&mut b, 100, 12);
    assert!(screen[4].contains("New task in Backlog"), "{screen:#?}");
    assert!(screen[5].contains("abc"), "{screen:#?}");
    assert!(screen[6].contains('╰'), "{screen:#?}");
    assert!(
        !screen[11].contains("New task"),
        "prompt must not use the status line"
    );
}

#[test]
fn new_task_prompt_keeps_its_text_through_a_tiny_resize() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);
    press(&mut b, "nHello");
    for (width, height) in [(20, 2), (2, 10), (1, 1)] {
        render_board(&mut b, width, height);
    }
    assert!(
        render_board(&mut b, 60, 12)
            .iter()
            .any(|l| l.contains("Hello"))
    );
    assert_eq!(press_enter(&mut b), create("Hello"));
}

#[test]
fn new_task_prompt_grows_to_show_a_long_title() {
    let mut b = three_section_board();
    press(
        &mut b,
        "jjnone two three four five six seven eight nine ten eleven",
    );
    let screen = render_board(&mut b, 100, 12);
    // The prompt is 50 columns wide, leaving 45 for its text.
    assert!(screen[4].contains("New task in Backlog"), "{screen:#?}");
    assert!(
        screen[5].contains("│ one two three four five six seven eight nine "),
        "{screen:#?}"
    );
    assert!(screen[6].contains("│ ten eleven"), "{screen:#?}");
    assert!(screen[7].contains('╰'), "{screen:#?}");
}

#[test]
fn blank_enter_keeps_the_prompt_and_esc_closes_it_without_quitting() {
    let mut b = three_section_board();
    press(&mut b, "jjn ");
    assert_eq!(press_enter(&mut b), None);
    assert!(
        render_board(&mut b, 100, 12)
            .iter()
            .any(|line| line.contains("New task in Backlog"))
    );

    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Esc)), None);
    assert!(!b.should_quit());
    let screen = render_board(&mut b, 100, 12);
    assert!(
        !screen.iter().any(|l| l.contains("New task")),
        "{screen:#?}"
    );
}

fn delete(key: &str) -> Option<Command> {
    Some(Command::DeleteTask { key: key.into() })
}

#[test]
fn d_then_y_deletes_the_selected_task() {
    let mut b = three_section_board();
    press(&mut b, "jjd");
    let screen = render_board(&mut b, 100, 12);
    assert!(screen[4].contains("Delete #2 Task 2?"), "{screen:#?}");
    assert!(screen[5].contains("y: yes   n: no"), "{screen:#?}");
    assert_eq!(
        b.handle_key(KeyEvent::from(KeyCode::Char('y'))),
        delete("#2")
    );
    let screen = render_board(&mut b, 100, 12);
    assert!(
        !screen.iter().any(|l| l.contains("Delete #2")),
        "{screen:#?}"
    );
}

#[test]
fn delete_prompt_ignores_other_keys_and_n_or_esc_cancel() {
    let mut b = three_section_board();
    press(&mut b, "jjdjx");
    assert_eq!(selected_key(&b), Some("#2"), "j does not move the cursor");
    assert_eq!(press_enter(&mut b), None);
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Char('n'))), None);
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Char('y'))), None);

    press(&mut b, "d");
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Esc)), None);
    assert!(!b.should_quit());
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Char('y'))), None);
}

#[test]
fn d_on_a_section_header_or_in_details_asks_nothing() {
    let mut b = three_section_board();
    press(&mut b, "jd");
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Char('y'))), None);
    press(&mut b, "j2d");
    assert_eq!(b.handle_key(KeyEvent::from(KeyCode::Char('y'))), None);
}

fn link(key: &str, depends_on: &str) -> Option<Command> {
    Some(Command::Link {
        key: key.into(),
        depends_on: depends_on.into(),
    })
}

fn click(board: &mut Board, x: usize, y: usize) -> Option<Command> {
    board.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x as u16,
        row: y as u16,
        modifiers: KeyModifiers::NONE,
    })
}

/// The details panel's part of a board row.
fn details_part(line: &str) -> &str {
    line.split("││").nth(1).unwrap_or_default()
}

/// The first row whose tasks panel part names `label`.
fn task_line(screen: &[String], label: &str) -> usize {
    screen
        .iter()
        .position(|l| l.chars().take(58).collect::<String>().contains(label))
        .unwrap_or_else(|| panic!("no {label}: {screen:#?}"))
}

fn unlink(key: &str, depends_on: &str) -> Option<Command> {
    Some(Command::Unlink {
        key: key.into(),
        depends_on: depends_on.into(),
    })
}

/// #1, depending on #2, beside #2 and #3, all Ready.
fn picker_board() -> Board {
    let mut one = detail(row(1, BoardStatus::Ready));
    one.dependencies = vec![row(2, BoardStatus::Ready)];
    let others = (2..=3).map(|n| detail(row(n, BoardStatus::Ready)));
    let mut b = Board::new(std::iter::once(one).chain(others).collect());
    render_board(&mut b, 100, 24);
    b
}

#[test]
fn enter_on_a_dependency_heading_opens_a_picker_that_links_and_unlinks() {
    let mut b = picker_board();
    start_depends_on(&mut b);
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(screen.contains(" #1 depends on… "), "{screen}");
    assert!(screen.contains("▌ #2"), "{screen}");
    assert!(screen.contains("#3 Task 3"), "{screen}");
    assert!(
        !screen.contains("#1 Task 1"),
        "the task itself is left out: {screen}"
    );
    // The highlighted task, #2, takes the selection color across its line.
    let buffer = draw(100, 24, |f| b.draw(f));
    let text = lines(&buffer);
    let y = text.iter().position(|l| l.contains("▌ #2")).unwrap();
    let x = char_column(&text[y], "▌ #2") as u16;
    assert_eq!(buffer[(x, y as u16)].bg, Color::Indexed(24), "{text:#?}");
    assert!(!text[y].contains('░'), "no trail: {text:#?}");
    // The cursor starts on #2, which is linked, so Enter unlinks it, flashing its bar bright
    // across the line until the board draws again once the flash ends.
    assert_eq!(press_enter(&mut b), unlink("#1", "#2"));
    assert!(
        b.redraw_at().is_some(),
        "the flash asks for a frame when it ends"
    );
    let buffer = draw(100, 24, |f| b.draw(f));
    // The picker covers the 58-column tasks panel; its line ends before padding and border.
    let end = 55;
    assert_eq!(
        buffer[(end, y as u16)].bg,
        Color::Indexed(141),
        "{:#?}",
        lines(&buffer)
    );
    press_code(&mut b, KeyCode::Down);
    assert_eq!(press_enter(&mut b), link("#1", "#3"));

    assert_eq!(press_code(&mut b, KeyCode::Esc), None);
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(!screen.contains(" #1 depends on… "), "closed: {screen}");
    assert_eq!(b.focus(), Focus::Details);
    assert!(
        !b.should_quit(),
        "Esc closes the picker rather than quitting"
    );
}

#[test]
fn slash_in_the_picker_searches_tasks_by_id_or_title() {
    let mut b = picker_board();
    start_depends_on(&mut b);
    // Typing after `/` filters, and Enter keeps the filter to pick from.
    press(&mut b, "/task 3");
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(screen.contains("/task 3"), "{screen}");
    assert!(screen.contains("#3 Task 3"), "{screen}");
    assert!(!screen.contains("▌ #2"), "{screen}");
    assert_eq!(press_enter(&mut b), None, "Enter keeps the search");
    assert_eq!(press_enter(&mut b), link("#1", "#3"));

    // Esc while searching clears the search rather than closing the picker.
    press(&mut b, "/zzz");
    press_code(&mut b, KeyCode::Esc);
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(screen.contains("▌ #2"), "{screen}");
    assert!(screen.contains(" #1 depends on… "), "still open: {screen}");
}

#[test]
fn the_picker_moves_with_j_and_k_and_leaves_out_finished_tasks() {
    let mut one = detail(row(1, BoardStatus::Ready));
    one.dependencies = vec![row(5, BoardStatus::Done)];
    let tasks = vec![
        one,
        detail(row(2, BoardStatus::Ready)),
        detail(row(3, BoardStatus::Ready)),
        detail(row(4, BoardStatus::Canceled)),
        detail(row(5, BoardStatus::Done)),
    ];
    let mut b = Board::new(tasks);
    render_board(&mut b, 100, 24);
    start_depends_on(&mut b);
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(
        !screen.contains("#4 Task 4"),
        "canceled and unlinked: {screen}"
    );
    assert!(
        screen.contains("▌ #5"),
        "done but linked, so it can be unlinked: {screen}"
    );
    // The cursor starts on #2; j moves to #3, j to #5, and k back to #3.
    press(&mut b, "jjk");
    assert_eq!(press_enter(&mut b), link("#1", "#3"));
}

#[test]
fn tab_in_the_picker_switches_to_blocking_and_greys_tasks_that_would_loop() {
    let mut b = picker_board();
    start_depends_on(&mut b);
    press_code(&mut b, KeyCode::Tab);
    let screen = render_board(&mut b, 100, 24).join("\n");
    assert!(screen.contains(" #1 blocks… "), "{screen}");
    // #1 depends on #2, so #2 depending on #1 would close a loop.
    assert!(screen.contains("↺"), "{screen}");
    assert_eq!(press_enter(&mut b), None, "a loop cannot be picked");
    press_code(&mut b, KeyCode::Down);
    assert_eq!(press_enter(&mut b), link("#3", "#1"));
}

#[test]
fn clicking_a_task_in_the_picker_toggles_it() {
    let mut b = picker_board();
    start_depends_on(&mut b);
    let screen = render_board(&mut b, 100, 24);
    let y = screen
        .iter()
        .position(|l| l.contains("#3 Task 3"))
        .unwrap_or_else(|| panic!("{screen:#?}"));
    let x = char_column(&screen[y], "#3 Task 3");
    assert_eq!(click(&mut b, x, y), link("#1", "#3"));
}

#[test]
fn clicking_a_task_selects_it() {
    let mut b = three_section_board();
    let screen = render_board(&mut b, 100, 12);
    press(&mut b, "2");
    assert_eq!(click(&mut b, 6, task_line(&screen, "#2")), None);
    assert_eq!(selected_key(&b), Some("#2"));
    assert_eq!(b.focus(), Focus::Tasks);
}

fn edit(key: &str, edit: TaskEdit) -> Option<Command> {
    Some(Command::EditTask {
        key: key.into(),
        edit,
    })
}

fn press_code(board: &mut Board, code: KeyCode) -> Option<Command> {
    board.handle_key(KeyEvent::from(code))
}

fn open_editor(key: &str) -> Option<Command> {
    Some(Command::OpenEditor { key: key.into() })
}

#[test]
fn shift_e_opens_the_selected_task_in_the_editor_from_either_panel() {
    let mut b = three_section_board();
    press(&mut b, "jj");
    assert_eq!(press_code(&mut b, KeyCode::Char('E')), open_editor("#2"));
    press(&mut b, "2");
    assert_eq!(press_code(&mut b, KeyCode::Char('E')), open_editor("#2"));
    press(&mut b, "1k");
    assert_eq!(
        press_code(&mut b, KeyCode::Char('E')),
        None,
        "a header has no task"
    );
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// A board whose only task, #1, has a description and criteria.
fn described_board() -> Board {
    Board::new(vec![TaskDetail {
        description: Some("Old description".into()),
        acceptance_criteria: Some("- [ ] old".into()),
        ..detail(row(1, BoardStatus::Ready))
    }])
}

fn started() -> TaskText {
    TaskText {
        title: "Task 1".into(),
        description: Some("Old description".into()),
        acceptance_criteria: Some("- [ ] old".into()),
    }
}

/// The command saving `description` and `criteria` over `started()` makes.
fn saved(description: Option<&str>, criteria: Option<&str>) -> Option<Command> {
    edit(
        "#1",
        TaskEdit::Text {
            started: started(),
            edited: TaskText {
                description: description.map(Into::into),
                acceptance_criteria: criteria.map(Into::into),
                ..started()
            },
        },
    )
}

/// Whether `screen` shows the details panel's edit boxes.
fn editing(screen: &[String]) -> bool {
    screen.iter().any(|l| l.contains("Ctrl+S: save"))
}

#[test]
fn enter_on_the_description_edits_it_inside_the_details_panel_in_its_usual_place() {
    let mut b = described_board();
    let before = render_board(&mut b, 100, 20);
    start_text_edit(&mut b);
    let screen = render_board(&mut b, 100, 20);
    assert!(editing(&screen), "{screen:#?}");
    // Both panels keep their place and size.
    assert!(screen[3].starts_with("╭[1]-Tasks"), "{screen:#?}");
    assert_eq!(
        char_column(&screen[3], "╭[2]-Task Details"),
        char_column(&before[3], "╭[2]-Task Details"),
        "{screen:#?}"
    );
    // Inside, every line is where it was, down to the boxes' borders and text. Only the
    // bottom border differs, where the editing keys show.
    let details = |screen: &[String]| -> Vec<String> {
        screen[4..19]
            .iter()
            .map(|l| l.split("││").nth(1).unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(details(&screen), details(&before), "{screen:#?}");
    assert!(
        screen.iter().any(|l| l.contains("Old description")),
        "{screen:#?}"
    );
    assert!(
        screen.iter().any(|l| l.contains("Ctrl+S: save")),
        "{screen:#?}"
    );

    // Keys that would quit, move, or delete type instead.
    press(&mut b, " qjd");
    b.handle_key(KeyEvent::from(KeyCode::Enter));
    press(&mut b, "more");
    assert!(!b.should_quit());
    assert_eq!(
        b.handle_key(ctrl('s')),
        saved(Some("Old description qjd\nmore"), Some("- [ ] old"))
    );
    let screen = render_board(&mut b, 100, 20);
    assert!(!editing(&screen), "editing ended: {screen:#?}");
}

#[test]
fn tab_moves_to_the_criteria_box() {
    let mut b = described_board();
    start_text_edit(&mut b);
    b.handle_key(KeyEvent::from(KeyCode::Tab));
    press(&mut b, " done");
    assert_eq!(
        b.handle_key(ctrl('s')),
        saved(Some("Old description"), Some("- [ ] old done"))
    );
}

#[test]
fn emptying_a_box_clears_its_field() {
    let mut b = described_board();
    start_text_edit(&mut b);
    for _ in "Old description".chars() {
        b.handle_key(KeyEvent::from(KeyCode::Backspace));
    }
    assert_eq!(b.handle_key(ctrl('s')), saved(None, Some("- [ ] old")));
}

#[test]
fn saving_or_leaving_without_changes_sends_nothing() {
    let mut b = described_board();
    start_text_edit(&mut b);
    assert_eq!(b.handle_key(ctrl('s')), None);
    start_text_edit(&mut b);
    assert_eq!(press_code(&mut b, KeyCode::Esc), None);
    assert!(!b.should_quit(), "Esc ended the edit, not the board");
    let screen = render_board(&mut b, 100, 20);
    assert!(!editing(&screen), "{screen:#?}");
}

#[test]
fn esc_after_changes_asks_whether_to_save_them() {
    let mut b = described_board();
    start_text_edit(&mut b);
    press(&mut b, "x");
    assert_eq!(press_code(&mut b, KeyCode::Esc), None);
    let screen = render_board(&mut b, 100, 20);
    assert!(
        screen.iter().any(|l| l.contains("Save changes to #1?")),
        "{screen:#?}"
    );

    // Esc keeps editing, with the change intact.
    press_code(&mut b, KeyCode::Esc);
    press(&mut b, "y");
    assert_eq!(
        b.handle_key(ctrl('s')),
        saved(Some("Old descriptionxy"), Some("- [ ] old"))
    );

    // Yes saves the change and stops editing.
    start_text_edit(&mut b);
    press(&mut b, "x");
    press_code(&mut b, KeyCode::Esc);
    assert_eq!(
        press_code(&mut b, KeyCode::Char('y')),
        saved(Some("Old descriptionx"), Some("- [ ] old"))
    );
    let screen = render_board(&mut b, 100, 20);
    assert!(!editing(&screen), "{screen:#?}");

    // No throws the change away.
    start_text_edit(&mut b);
    press(&mut b, "x");
    press_code(&mut b, KeyCode::Esc);
    assert_eq!(press_code(&mut b, KeyCode::Char('n')), None);
    let screen = render_board(&mut b, 100, 20);
    assert!(!editing(&screen), "{screen:#?}");
    assert_eq!(b.handle_key(ctrl('s')), None, "nothing left to save");
}

#[test]
fn enter_on_a_section_header_folds_it_and_e_types_into_a_rename() {
    let mut b = three_section_board();
    press(&mut b, "k");
    press_enter(&mut b);
    let screen = render_board(&mut b, 100, 12);
    assert!(!editing(&screen), "{screen:#?}");
    press_enter(&mut b);

    press(&mut b, "j");
    start_rename(&mut b);
    assert_eq!(press_code(&mut b, KeyCode::Char('e')), None, "e types");
    assert_eq!(
        press_enter(&mut b),
        edit("#1", TaskEdit::Title("Task 1e".into()))
    );
}

/// Starts renaming the selected task as a person does: into the details panel, up to its
/// title at the top, and Enter.
fn start_rename(b: &mut Board) {
    press(b, "2g");
    press_enter(b);
}

/// Starts editing the selected task's description and criteria from the description's first
/// line, below the title, status, priority, and assignee.
fn start_text_edit(b: &mut Board) {
    // The panel wraps to its width from the last draw, so draw before moving the cursor.
    render_board(b, 100, 20);
    press(b, "2gjjjj");
    press_enter(b);
}

/// Starts picking what the selected task depends on from its list's `+ Add`, below the title,
/// fields, and description, for a task whose title and description take one line each.
fn start_depends_on(b: &mut Board) {
    press(b, "2gjjjjj");
    press_enter(b);
}

/// Whether `screen` shows the details panel renaming a task.
fn renaming(screen: &[String]) -> bool {
    screen.iter().any(|l| l.contains("Enter: save"))
}

#[test]
fn e_on_the_title_renames_the_task_in_place_starting_from_its_title() {
    let mut b = three_section_board();
    press(&mut b, "jj");
    let before = render_board(&mut b, 100, 12);
    start_rename(&mut b);
    let screen = render_board(&mut b, 100, 12);
    assert!(renaming(&screen), "{screen:#?}");
    assert!(
        !screen.iter().any(|l| l.contains("Rename")),
        "no floating prompt: {screen:#?}"
    );
    // The title stays where the details panel shows it, and so does everything else.
    assert_eq!(screen[4..11], before[4..11], "{screen:#?}");

    // Keys that would quit or move type into the title instead.
    press(&mut b, "!q");
    assert_eq!(
        press_enter(&mut b),
        edit("#2", TaskEdit::Title("Task 2!q".into()))
    );
    assert!(!b.should_quit());
    let screen = render_board(&mut b, 100, 12);
    assert!(!renaming(&screen), "renaming ended: {screen:#?}");
}

#[test]
fn rename_wraps_a_long_title_onto_more_lines_as_it_grows() {
    let mut b = three_section_board();
    start_rename(&mut b);
    press(&mut b, " with a much longer name that keeps going");
    let screen = render_board(&mut b, 100, 12);
    // The details panel is 42 columns wide, leaving 38 inside it and 27 for the title after
    // the labels and gutter.
    let details = |y: usize| screen[y].split("││").nth(1).unwrap_or_default();
    assert!(details(4).contains("Title"), "{screen:#?}");
    assert!(
        details(4).contains("Task 1 with a much longer"),
        "{screen:#?}"
    );
    assert!(details(5).contains("name that keeps going"), "{screen:#?}");
    assert_eq!(
        press_enter(&mut b),
        edit(
            "#1",
            TaskEdit::Title("Task 1 with a much longer name that keeps going".into())
        )
    );
}

#[test]
fn rename_edits_at_the_cursor() {
    let mut b = three_section_board();
    start_rename(&mut b);
    press_code(&mut b, KeyCode::Home);
    press(&mut b, "My ");
    press_code(&mut b, KeyCode::End);
    press_code(&mut b, KeyCode::Left);
    press_code(&mut b, KeyCode::Backspace);
    press(&mut b, "#");
    press_code(&mut b, KeyCode::Right);
    press(&mut b, ".");
    press_code(&mut b, KeyCode::Home);
    press_code(&mut b, KeyCode::Delete);
    assert_eq!(
        press_enter(&mut b),
        edit("#1", TaskEdit::Title("y Task#1.".into()))
    );
}

#[test]
fn rename_keeps_editing_on_blank_text_and_esc_cancels() {
    let mut b = three_section_board();
    start_rename(&mut b);
    for _ in "Task 1".chars() {
        press_code(&mut b, KeyCode::Backspace);
    }
    assert_eq!(press_enter(&mut b), None);
    let screen = render_board(&mut b, 100, 12);
    assert!(renaming(&screen), "{screen:#?}");

    assert_eq!(press_code(&mut b, KeyCode::Esc), None);
    assert!(!b.should_quit());
    let screen = render_board(&mut b, 100, 12);
    assert!(!renaming(&screen), "{screen:#?}");
    assert!(screen[4].contains("Task 1"), "{screen:#?}");
}

#[test]
fn renaming_to_the_same_title_sends_nothing() {
    let mut b = three_section_board();
    start_rename(&mut b);
    press(&mut b, " ");
    assert_eq!(press_enter(&mut b), None);
    let screen = render_board(&mut b, 100, 12);
    assert!(!renaming(&screen), "{screen:#?}");
}

#[test]
fn p_then_a_rank_sets_the_priority_from_either_panel() {
    let mut b = three_section_board();
    press(&mut b, "jjp");
    let screen = render_board(&mut b, 100, 16);
    assert_stacked(
        &screen,
        "Priority of #2",
        &["1  Urgent", "2  High", "3  Medium", "4  Low"],
    );
    // Other keys, including the stored rank 0, leave the question open.
    press(&mut b, "x90");
    assert_eq!(
        press_code(&mut b, KeyCode::Char('1')),
        edit("#2", TaskEdit::Priority(Priority::Urgent))
    );

    press(&mut b, "2p");
    assert_eq!(
        press_code(&mut b, KeyCode::Char('4')),
        edit("#2", TaskEdit::Priority(Priority::Low))
    );
}

/// Asserts that `screen` shows a box titled `label` with `options` on the lines under it.
fn assert_stacked(screen: &[String], label: &str, options: &[&str]) {
    let top = screen
        .iter()
        .position(|l| l.contains(label))
        .unwrap_or_else(|| panic!("no {label}: {screen:#?}"));
    for (i, option) in options.iter().enumerate() {
        assert!(screen[top + 1 + i].contains(option), "{screen:#?}");
    }
    assert!(screen[top + 1 + options.len()].contains('╰'), "{screen:#?}");
}

#[test]
fn s_then_a_letter_moves_the_selected_task() {
    let mut b = three_section_board();
    press(&mut b, "jjs");
    let screen = render_board(&mut b, 100, 16);
    assert_stacked(
        &screen,
        "Move #2",
        &[
            "v  Review",
            "a  In Progress",
            "r  Ready",
            "l  Blocked",
            "b  Backlog",
            "d  Done",
            "x  Canceled",
        ],
    );
    assert_eq!(
        press_code(&mut b, KeyCode::Char('d')),
        edit("#2", TaskEdit::Status(TaskStatus::Done))
    );
    for (key, status) in [
        ('b', TaskStatus::Backlog),
        ('r', TaskStatus::Ready),
        ('l', TaskStatus::Blocked),
        ('v', TaskStatus::InReview),
        ('a', TaskStatus::Active),
        ('x', TaskStatus::Canceled),
    ] {
        press(&mut b, "s");
        assert_eq!(
            press_code(&mut b, KeyCode::Char(key)),
            edit("#2", TaskEdit::Status(status))
        );
    }
}

#[test]
fn status_prompt_colors_each_status_as_its_section_is() {
    let mut b = three_section_board();
    press(&mut b, "s");
    let buffer = draw(100, 16, |f| b.draw(f));
    let screen = lines(&buffer);
    for (name, color) in [
        ("Backlog", Color::Blue),
        ("Ready", Color::Green),
        ("Blocked", Color::Red),
        ("Review", Color::Magenta),
        ("In Progress", Color::Yellow),
        ("Done", Color::DarkGray),
        ("Canceled", Color::DarkGray),
    ] {
        let option = format!("  {name}");
        let y = screen.iter().position(|l| l.contains(&option)).unwrap();
        let x = char_column(&screen[y], &option) + 2;
        assert_eq!(buffer[(x as u16, y as u16)].fg, color, "{name}");
    }
}

#[test]
fn open_move_prompt_keeps_its_target_and_checks_the_latest_lease() {
    let mut b = board(vec![row(1, BoardStatus::Ready), row(2, BoardStatus::Ready)]);
    press(&mut b, "s");
    let claimed = TaskRow {
        assignee: Some("worker".into()),
        ..row(1, BoardStatus::Active)
    };
    b.update(vec![detail(claimed), detail(row(2, BoardStatus::Ready))]);
    assert!(b.select("#2"));
    assert_eq!(press_code(&mut b, KeyCode::Char('D')), None);
    let screen = render_board(&mut b, 100, 12);
    assert!(
        screen
            .iter()
            .any(|line| line.contains("End worker's lease and move #1 to Done?"))
    );
    assert_eq!(
        press_code(&mut b, KeyCode::Char('Y')),
        edit("#1", TaskEdit::Status(TaskStatus::Done))
    );
}

#[test]
fn moving_a_claimed_task_asks_before_ending_its_lease() {
    let claimed = TaskRow {
        assignee: Some("codex".into()),
        ..row(1, BoardStatus::Active)
    };
    let mut b = board(vec![claimed]);
    press(&mut b, "s");
    assert_eq!(press_code(&mut b, KeyCode::Char('r')), None);
    let screen = render_board(&mut b, 100, 12);
    assert!(
        screen
            .iter()
            .any(|l| l.contains("End codex's lease and move #1 to Ready?")),
        "{screen:#?}"
    );
    assert_eq!(
        press_code(&mut b, KeyCode::Char('y')),
        edit("#1", TaskEdit::Status(TaskStatus::Ready))
    );

    press(&mut b, "sd");
    assert_eq!(press_code(&mut b, KeyCode::Char('n')), None);
    assert_eq!(
        press_code(&mut b, KeyCode::Char('y')),
        None,
        "prompt closed"
    );
}

#[test]
fn p_and_s_on_a_section_header_ask_nothing_and_esc_cancels_a_question() {
    let mut b = three_section_board();
    press(&mut b, "kps");
    let screen = render_board(&mut b, 100, 12);
    assert!(
        !screen
            .iter()
            .any(|l| l.contains("Rename") || l.contains("Priority of") || l.contains("Move")),
        "{screen:#?}"
    );

    press(&mut b, "js");
    assert_eq!(press_code(&mut b, KeyCode::Esc), None);
    assert!(!b.should_quit());
    assert_eq!(
        press_code(&mut b, KeyCode::Char('d')),
        None,
        "d asks to delete instead"
    );
}

#[test]
fn select_moves_the_cursor_to_a_created_task() {
    let mut b = three_section_board();
    b.update(vec![
        detail(row(1, BoardStatus::Active)),
        detail(row(2, BoardStatus::Ready)),
        detail(row(3, BoardStatus::Blocked)),
        detail(row(4, BoardStatus::Ready)),
    ]);
    assert!(b.select("#4"));
    assert_eq!(b.selected_detail().map(|d| d.row.key.as_str()), Some("#4"));
}

#[test]
fn a_failed_reload_shows_its_error_under_the_panels_until_cleared() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);

    b.show_error("reload failed: database is locked".into());
    let screen = render_board(&mut b, 100, 10);
    assert_eq!(screen[9], "reload failed: database is locked");
    assert!(screen.iter().any(|l| l.contains("Task 1")), "{screen:#?}");

    b.clear_error();
    let screen = render_board(&mut b, 100, 10);
    assert!(
        !screen.iter().any(|l| l.contains("reload failed")),
        "{screen:#?}"
    );
}

#[test]
fn moving_the_details_cursor_after_a_shrinking_reload_does_not_panic() {
    let long = TaskDetail {
        dependencies: (10..30).map(|n| row(n, BoardStatus::Ready)).collect(),
        ..detail(row(1, BoardStatus::Ready))
    };
    let mut b = Board::new(vec![long]);
    render_board(&mut b, 100, 40);
    press(&mut b, "2G");

    b.update(vec![detail(row(1, BoardStatus::Ready))]);
    press(&mut b, "k");

    assert_eq!(selected_key(&b), Some("#1"));
}

/// Turns the mouse wheel once at column `x`, row `y`.
fn wheel(board: &mut Board, down: bool, x: u16, y: u16) {
    let kind = if down {
        MouseEventKind::ScrollDown
    } else {
        MouseEventKind::ScrollUp
    };
    board.handle_mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    });
}

#[test]
fn the_wheel_over_the_tasks_panel_moves_its_cursor() {
    let mut b = three_section_board();
    render_board(&mut b, 100, 12);
    wheel(&mut b, true, 10, 6);
    wheel(&mut b, true, 10, 6);
    assert_eq!(selected_key(&b), Some("#2"));
    wheel(&mut b, false, 10, 6);
    wheel(&mut b, false, 10, 6);
    assert_eq!(selected_key(&b), Some("#1"));
    assert_eq!(b.focus(), Focus::Tasks);
}

#[test]
fn the_wheel_over_the_details_panel_scrolls_it_a_line_per_turn_without_taking_focus() {
    let mut b = long_board();
    let before = details_rows(&render_board(&mut b, 100, 12));
    wheel(&mut b, true, 80, 6);
    let once = details_rows(&render_board(&mut b, 100, 12));
    assert_eq!(
        once[..6],
        before[1..],
        "the first turn scrolls, cursor or not"
    );
    wheel(&mut b, true, 80, 6);
    let twice = details_rows(&render_board(&mut b, 100, 12));
    assert_eq!(twice[..5], before[2..]);
    wheel(&mut b, false, 80, 6);
    assert_eq!(details_rows(&render_board(&mut b, 100, 12)), once);
    assert_eq!(selected_key(&b), Some("#1"), "the tasks cursor stays");
    assert_eq!(b.focus(), Focus::Tasks);
}

#[test]
fn the_wheel_scrolls_the_details_panel_to_its_last_line() {
    let mut b = long_board();
    render_board(&mut b, 100, 12);
    for _ in 0..40 {
        wheel(&mut b, true, 80, 6);
    }
    // The last line is the empty criteria's `None`.
    let rows = details_rows(&render_board(&mut b, 100, 12));
    assert!(rows.last().is_some_and(|r| r.contains("None")), "{rows:#?}");
    assert!(
        rows.iter().any(|r| r.contains("Acceptance Criteria")),
        "{rows:#?}"
    );
    assert!(!rows.iter().any(|r| r.contains("Task 1")), "{rows:#?}");
}

#[test]
fn motion_keys_move_the_details_cursor_again_after_the_wheel() {
    let mut b = long_board();
    render_board(&mut b, 100, 12);
    for _ in 0..40 {
        wheel(&mut b, true, 80, 6);
    }
    render_board(&mut b, 100, 12);
    press(&mut b, "2g");
    let rows = details_rows(&render_board(&mut b, 100, 12));
    assert!(
        rows[0].contains("Task 1"),
        "g returns to the top: {rows:#?}"
    );
}

/// A board whose only task has a 20-line description, longer than a 12-row board's details
/// panel.
fn long_board() -> Board {
    let lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    Board::new(vec![TaskDetail {
        description: Some(lines.join("\n")),
        ..detail(row(1, BoardStatus::Ready))
    }])
}

/// The seven rows inside a 12-row board's details panel, from column 58.
fn details_rows(screen: &[String]) -> Vec<String> {
    screen[4..11]
        .iter()
        .map(|l| l.chars().skip(58).collect())
        .collect()
}

#[test]
fn the_wheel_over_the_header_or_error_scrolls_the_tasks_panel() {
    let mut b = three_section_board();
    b.show_error("reload failed".into());
    render_board(&mut b, 100, 12);
    press(&mut b, "2");
    wheel(&mut b, true, 80, 1);
    wheel(&mut b, true, 80, 11);
    assert_eq!(selected_key(&b), Some("#2"));
    assert_eq!(b.focus(), Focus::Details, "the wheel takes no focus");
}

#[test]
fn the_wheel_moves_the_text_cursor_while_editing_and_does_nothing_under_a_prompt() {
    let mut b = Board::new(vec![TaskDetail {
        description: Some("first\nsecond".into()),
        ..detail(row(1, BoardStatus::Ready))
    }]);
    render_board(&mut b, 100, 16);
    start_text_edit(&mut b);
    render_board(&mut b, 100, 16);
    wheel(&mut b, false, 80, 8);
    press(&mut b, "^");
    let Some(Command::EditTask {
        edit: TaskEdit::Text { edited, .. },
        ..
    }) = b.handle_key(ctrl('s'))
    else {
        panic!("saving sends the text");
    };
    assert_eq!(edited.description.as_deref(), Some("first^\nsecond"));

    press(&mut b, "d");
    wheel(&mut b, true, 10, 5);
    assert_eq!(
        selected_key(&b),
        Some("#1"),
        "the prompt keeps the board still"
    );
}

/// `count` events by `codex` on #1, oldest first, numbered up from one.
fn activity(count: usize) -> Vec<ActivityEntry> {
    (1..=count)
        .map(|n| ActivityEntry {
            // 2023-11-14 22:13 UTC, a minute apart.
            at: 1_700_000_000 + 60 * n as i64,
            actor: "codex".into(),
            task: Some("#1".into()),
            summary: format!("event {n}"),
        })
        .collect()
}

/// The inside of the left column of a 100-column board: the tasks or Activity panel.
fn left_inner(line: &str) -> String {
    let left: String = line.chars().take(58).collect();
    inner(&left).to_owned()
}

#[test]
fn activity_panel_spans_the_tasks_panel_under_it_and_leaves_details_full_height() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);
    b.set_activity(activity(2));
    let screen = render_board(&mut b, 100, 24);
    // Seven rows above the bottom edge, the Activity panel's top border starts at column 0
    // and ends where the tasks panel's bottom border does.
    assert!(screen[17].starts_with("╭[3]-Activity"), "{screen:#?}");
    let tasks_end = screen[16].chars().position(|c| c == '╯');
    assert_eq!(screen[17].chars().position(|c| c == '╮'), tasks_end);
    // Oldest first, so the newest event is the last line.
    assert_eq!(left_inner(&screen[18]), "22:14 codex #1 event 1");
    assert_eq!(left_inner(&screen[19]), "22:15 codex #1 event 2");
    // The details panel still runs from under the header to the bottom.
    assert!(screen[3].contains("╭[2]-Task Details"), "{screen:#?}");
    assert!(screen[23].ends_with('╯'), "{screen:#?}");
    assert_eq!(screen[23].matches('╯').count(), 2, "{screen:#?}");
}

#[test]
fn activity_panel_hides_when_empty_or_short_of_room() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);
    let screen = render_board(&mut b, 100, 24);
    assert!(
        !screen.iter().any(|l| l.contains("Activity")),
        "{screen:#?}"
    );
    b.set_activity(activity(2));
    let screen = render_board(&mut b, 100, 12);
    assert!(
        !screen.iter().any(|l| l.contains("Activity")),
        "{screen:#?}"
    );
}

#[test]
fn activity_panel_keeps_the_newest_event_in_view_as_events_arrive() {
    let mut b = three_section_board();
    b.set_activity(activity(8));
    render_board(&mut b, 100, 24);
    b.set_activity(activity(9));
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[22]), "22:22 codex #1 event 9");
}

#[test]
fn the_wheel_over_the_activity_panel_scrolls_it_to_the_oldest_event() {
    let mut b = three_section_board();
    b.set_activity(activity(8));
    // The panel shows five of the eight events, starting at the newest.
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[18]), "22:17 codex #1 event 4");
    assert_eq!(left_inner(&screen[22]), "22:21 codex #1 event 8");
    // Three turns up reach the oldest, and a fourth stays there.
    for _ in 0..4 {
        wheel(&mut b, false, 10, 20);
    }
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[18]), "22:14 codex #1 event 1");
    assert_eq!(left_inner(&screen[22]), "22:18 codex #1 event 5");
    assert_eq!(selected_key(&b), Some("#1"), "the tasks cursor stays");
}

#[test]
fn three_focuses_the_activity_panel_and_motions_then_scroll_it() {
    let mut b = three_section_board();
    b.set_activity(activity(8));
    render_board(&mut b, 100, 24);
    press(&mut b, "3");
    assert_eq!(b.focus(), Focus::Activity);
    let buffer = draw(100, 24, |f| b.draw(f));
    assert_eq!(
        buffer[(0, 17)].fg,
        Color::Indexed(208),
        "its border takes focus"
    );
    assert_ne!(
        buffer[(0, 3)].fg,
        Color::Indexed(208),
        "the tasks border lets go"
    );

    press(&mut b, "g");
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[18]), "22:14 codex #1 event 1");
    press(&mut b, "j");
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[22]), "22:19 codex #1 event 6");
    press(&mut b, "G");
    let screen = render_board(&mut b, 100, 24);
    assert_eq!(left_inner(&screen[22]), "22:21 codex #1 event 8");
    assert_eq!(selected_key(&b), Some("#1"), "the tasks cursor stays");

    press(&mut b, "1j");
    assert_eq!(b.focus(), Focus::Tasks);
    assert_eq!(selected_key(&b), None, "j moves the tasks cursor again");
}

#[test]
fn three_does_nothing_while_the_activity_panel_is_hidden() {
    let mut b = three_section_board();
    render_board(&mut b, 100, 24);
    press(&mut b, "3");
    assert_eq!(b.focus(), Focus::Tasks, "no events, so no panel");

    // A panel that hides while focused hands its keys back to the tasks panel.
    b.set_activity(activity(2));
    render_board(&mut b, 100, 24);
    press(&mut b, "3");
    assert_eq!(b.focus(), Focus::Activity);
    render_board(&mut b, 100, 12);
    assert_eq!(b.focus(), Focus::Tasks);
}

/// The tasks panel's part of each row of `screen`, which ends at column 58.
fn tasks_part(screen: &[String]) -> String {
    screen
        .iter()
        .map(|l| l.chars().take(58).collect::<String>() + "\n")
        .collect()
}

#[test]
fn slash_searches_the_task_list_and_esc_clears_it() {
    let mut b = three_section_board();
    press(&mut b, "/task 2");
    let tasks = tasks_part(&render_board(&mut b, 100, 12));
    assert!(tasks.contains("/task 2"), "{tasks}");
    assert!(tasks.contains("#2 Task 2"), "{tasks}");
    assert!(
        !tasks.contains("Task 1") && !tasks.contains("Task 3"),
        "{tasks}"
    );
    assert!(
        !tasks.contains("In Progress"),
        "empty sections hide: {tasks}"
    );

    // Enter keeps the search, and the cursor rests on what it shows.
    press_enter(&mut b);
    assert_eq!(selected_key(&b), Some("#2"));
    let tasks = tasks_part(&render_board(&mut b, 100, 12));
    assert!(tasks.contains("/task 2"), "kept: {tasks}");

    // Esc brings every task back, the cursor staying on #2.
    press_code(&mut b, KeyCode::Esc);
    let tasks = tasks_part(&render_board(&mut b, 100, 12));
    assert!(
        tasks.contains("Task 1") && tasks.contains("Task 3"),
        "{tasks}"
    );
    assert!(!tasks.contains("/task"), "{tasks}");
    assert_eq!(selected_key(&b), Some("#2"));
}

#[test]
fn q_types_into_the_task_search() {
    let mut b = three_section_board();
    press(&mut b, "/q");
    assert!(!b.should_quit());
    press_code(&mut b, KeyCode::Esc);
    press(&mut b, "q");
    assert!(b.should_quit());
}

#[test]
fn q_quits_from_anywhere_but_typing() {
    // From the details panel, the picker, and a yes-or-no question.
    for keys in ["2", "2gjjjjj\n", "jjd"] {
        let mut b = picker_board();
        for c in keys.chars() {
            match c {
                '\n' => press_enter(&mut b),
                c => press_code(&mut b, KeyCode::Char(c)),
            };
        }
        press(&mut b, "q");
        assert!(b.should_quit(), "after {keys:?}");
    }
    // Renaming and searching type it instead.
    let mut b = picker_board();
    start_rename(&mut b);
    press(&mut b, "q");
    assert!(!b.should_quit());
    let mut b = picker_board();
    start_depends_on(&mut b);
    press(&mut b, "/q");
    assert!(!b.should_quit());
}

#[test]
fn q_quits_and_esc_only_returns_to_the_tasks_panel() {
    let mut b = board(vec![row(1, BoardStatus::Ready)]);
    press(&mut b, "2");
    press_code(&mut b, KeyCode::Esc);
    assert_eq!(b.focus(), Focus::Tasks);
    press_code(&mut b, KeyCode::Esc);
    assert!(!b.should_quit(), "Esc never quits");
    press(&mut b, "q");
    assert!(b.should_quit());
}
