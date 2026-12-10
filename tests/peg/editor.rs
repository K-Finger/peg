//! These tests cover editing a task's text in the user's editor: the Markdown file it gets,
//! reading that file back, the edit loop around the editor, picking the editor command, and
//! saving the result without overwriting a change made meanwhile.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::Path;

use peg::editor::{Editor, TaskText, edit_with};
use peg::error::Error;

use crate::common::Fx;

fn text(title: &str, description: Option<&str>, criteria: Option<&str>) -> TaskText {
    TaskText {
        title: title.into(),
        description: description.map(Into::into),
        acceptance_criteria: criteria.map(Into::into),
    }
}

/// Returns `markdown` with the line after `marker` replaced by `body`.
fn with_section(markdown: &str, marker: &str, body: &str) -> String {
    markdown.replacen(&format!("{marker}\n"), &format!("{marker}\n{body}\n"), 1)
}

const DESCRIPTION: &str = "<!-- peg: description -->";
const CRITERIA: &str = "<!-- peg: acceptance criteria -->";

// The Markdown file

#[test]
fn markdown_round_trips_every_field() {
    let original = text(
        "Ship the editor",
        Some("First paragraph.\n\n## Not a section\n# nor a title"),
        Some("- [ ] saves\n- [ ] cancels"),
    );
    let markdown = original.to_markdown("PEG-5");
    assert!(
        markdown.starts_with("<!-- peg: editing PEG-5."),
        "{markdown}"
    );
    assert!(markdown.contains("# Ship the editor\n"), "{markdown}");
    assert_eq!(TaskText::parse(&markdown).unwrap(), original);
}

#[test]
fn markdown_of_empty_fields_reads_back_as_none() {
    let original = text("Bare", None, None);
    assert_eq!(
        TaskText::parse(&original.to_markdown("PEG-1")).unwrap(),
        original
    );
}

#[test]
fn parse_accepts_crlf_a_title_without_hash_and_blank_lines() {
    let markdown = format!(
        "\r\n  Plain title  \r\n\r\n{DESCRIPTION}\r\n\r\nBody\r\n\r\n{CRITERIA}\r\n- [ ] one\r\n"
    );
    assert_eq!(
        TaskText::parse(&markdown).unwrap(),
        text("Plain title", Some("Body"), Some("- [ ] one"))
    );
}

#[test]
fn parse_explains_what_to_fix() {
    let cases = [
        (
            format!("# T\n{CRITERIA}\n"),
            "description -->` line is missing",
        ),
        (
            format!("# T\n{DESCRIPTION}\n"),
            "criteria -->` line is missing",
        ),
        (format!("#\n{DESCRIPTION}\n{CRITERIA}\n"), "title is empty"),
        (
            format!("# A\n# B\n{DESCRIPTION}\n{CRITERIA}\n"),
            "must be one line",
        ),
        (
            format!("# T\n{CRITERIA}\n{DESCRIPTION}\n"),
            "must come before",
        ),
    ];
    for (markdown, problem) in cases {
        let error = TaskText::parse(&markdown).unwrap_err();
        assert!(error.contains(problem), "{error:?} for {markdown:?}");
    }
}

// The edit loop

/// What the user does in one visit to the editor: the file's new contents from its old ones.
type Step = Box<dyn Fn(&str) -> String>;

/// Runs `edit_with` on `start`, letting each scripted step rewrite the file in turn.
fn run_edit(
    start: &TaskText,
    steps: Vec<Step>,
) -> (io::Result<Option<peg::editor::Edited>>, usize) {
    let opened = Cell::new(0);
    let result = edit_with("PEG-5", start, |path: &Path| {
        let step = &steps[opened.get()];
        opened.set(opened.get() + 1);
        let before = fs::read_to_string(path)?;
        fs::write(path, step(&before))
    });
    (result, opened.get())
}

#[test]
fn edit_returns_the_saved_text_in_a_file_the_caller_deletes() {
    let start = text("Title", None, None);
    let (result, opened) = run_edit(
        &start,
        vec![Box::new(|md| {
            with_section(md, DESCRIPTION, "Written in the editor")
        })],
    );
    let edited = result.unwrap().expect("changed");
    assert_eq!(opened, 1);
    assert_eq!(
        edited.text,
        text("Title", Some("Written in the editor"), None)
    );
    assert!(edited.file.is_file(), "kept until the text is stored");
    fs::remove_file(&edited.file).unwrap();
}

#[test]
fn quitting_unchanged_or_emptying_the_file_cancels() {
    let start = text("Title", Some("Body"), None);
    let (result, _) = run_edit(&start, vec![Box::new(|md| md.to_owned())]);
    assert!(result.unwrap().is_none());

    let (result, _) = run_edit(&start, vec![Box::new(|_| "\n  \n".to_owned())]);
    assert!(result.unwrap().is_none());

    // Reformatting alone, such as an editor saving CRLF, changes nothing.
    let (result, _) = run_edit(&start, vec![Box::new(|md| md.replace('\n', "\r\n"))]);
    assert!(result.unwrap().is_none());
}

#[test]
fn an_unreadable_file_reopens_with_the_problem_noted_until_fixed() {
    let start = text("Title", None, None);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let seen_by_fix = seen.clone();
    let (result, opened) = run_edit(
        &start,
        vec![
            Box::new(|md| md.replace(DESCRIPTION, "")),
            Box::new(move |md| {
                *seen_by_fix.borrow_mut() = md.to_owned();
                md.replacen("# Title\n", &format!("# Title\n{DESCRIPTION}\nFixed\n"), 1)
            }),
        ],
    );
    assert_eq!(opened, 2);
    let reopened = seen.borrow();
    assert!(
        reopened.starts_with("<!-- peg: error: the `<!-- peg: description -->` line is missing"),
        "{reopened}"
    );
    let edited = result.unwrap().expect("fixed");
    assert_eq!(edited.text, text("Title", Some("Fixed"), None));
    fs::remove_file(&edited.file).unwrap();
}

#[test]
fn giving_up_on_an_unreadable_file_keeps_it_and_names_it() {
    let start = text("Title", None, None);
    let (result, opened) = run_edit(
        &start,
        vec![
            Box::new(|md| md.replace(DESCRIPTION, "my notes")),
            Box::new(|md| md.to_owned()),
        ],
    );
    assert_eq!(opened, 2, "reopened once, then gave up");
    let error = result.unwrap_err().to_string();
    let path = error
        .split("your text is in ")
        .nth(1)
        .unwrap_or_else(|| panic!("{error}"));
    assert!(fs::read_to_string(path).unwrap().contains("my notes"));
    fs::remove_file(path).unwrap();
}

#[test]
fn a_failing_editor_stops_the_edit() {
    let failed = edit_with("PEG-5", &text("Title", None, None), |_| {
        Err(io::Error::other("editor exited with 1"))
    });
    assert!(failed.unwrap_err().to_string().contains("exited with 1"));
}

// Picking the editor

#[test]
fn editor_settings_split_like_git_reads_them() {
    let parse = |s| Editor::parse(s).map(|e| (e.program, e.args));
    assert_eq!(
        parse(r#""C:\Users\me\AppData\Local\Programs\Microsoft VS Code\bin\code" --wait"#),
        Some((
            r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\bin\code".to_owned(),
            vec!["--wait".to_owned()]
        ))
    );
    assert_eq!(
        parse("nvim  -c 'set spell'"),
        Some((
            "nvim".to_owned(),
            vec!["-c".to_owned(), "set spell".to_owned()]
        ))
    );
    assert_eq!(parse("   "), None);
}

/// A directory laid out like VS Code's `bin`: a Git Bash script `code` beside `code.cmd`,
/// which edits the file it is given.
fn vs_code_bin() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("code"), "#!/usr/bin/env sh\nexit 1\n").unwrap();
    fs::write(
        dir.path().join("code.cmd"),
        "@echo off\r\necho edited by code.cmd> \"%~1\"\r\n",
    )
    .unwrap();
    dir
}

const VS_CODE: &str = r#""C:\Programs\Microsoft VS Code\bin\code" --wait"#;

/// The program `Editor::choose` picks with `installed` editors on the path.
fn chosen(variables: [Option<&str>; 3], installed: &[&str], git: Option<&str>) -> String {
    Editor::choose(
        variables.map(|v| v.map(str::to_owned)),
        |name| installed.contains(&name),
        || git.map(str::to_owned),
    )
    .program
}

#[test]
fn peg_editor_wins_over_visual_and_editor() {
    assert_eq!(
        chosen(
            [Some("nano"), Some("hx"), Some("vim")],
            &["nvim"],
            Some(VS_CODE)
        ),
        "nano"
    );
    // So someone who sets VISUAL to a GUI editor can still pick a terminal one for Peg.
    assert_eq!(
        chosen([Some("nvim"), Some(VS_CODE), None], &[], None),
        "nvim"
    );
}

#[test]
fn visual_then_editor_win_over_everything_installed() {
    let all = ["nvim", "nano"];
    assert_eq!(
        chosen([None, Some("hx"), Some("nano")], &all, Some(VS_CODE)),
        "hx"
    );
    assert_eq!(
        chosen([None, None, Some("nano")], &all, Some(VS_CODE)),
        "nano"
    );
    // A blank variable counts as unset.
    assert_eq!(
        chosen([None, Some("  "), None], &all, Some(VS_CODE)),
        "nvim"
    );
}

#[test]
fn a_terminal_editor_wins_over_gits_gui_editor() {
    assert_eq!(
        chosen([None, None, None], &["vim", "nvim"], Some(VS_CODE)),
        "nvim"
    );
    assert_eq!(
        chosen([None, None, None], &["nano", "vi"], Some(VS_CODE)),
        "nano"
    );
    assert_eq!(chosen([None, None, None], &["vi"], Some(VS_CODE)), "vi");
}

#[test]
fn gits_editor_serves_only_when_no_terminal_editor_is_installed() {
    assert_eq!(
        chosen([None, None, None], &[], Some(VS_CODE)),
        r"C:\Programs\Microsoft VS Code\bin\code"
    );
    let fallback = if cfg!(windows) { "notepad" } else { "vi" };
    assert_eq!(chosen([None, None, None], &[], None), fallback);
}

#[test]
fn a_program_with_an_extension_is_found_as_written() {
    let dir = vs_code_bin();
    let cmd = dir.path().join("code.cmd");
    assert_eq!(
        peg::editor::find_program(cmd.to_str().unwrap()),
        Some(cmd.clone())
    );
}

#[cfg(windows)]
#[test]
fn on_windows_a_bare_editor_path_runs_its_cmd_not_the_shell_script_beside_it() {
    let dir = vs_code_bin();
    let bare = dir.path().join("code");
    assert_eq!(
        peg::editor::find_program(bare.to_str().unwrap()),
        Some(dir.path().join("code.cmd"))
    );

    let file = dir.path().join("task.md");
    fs::write(&file, "before").unwrap();
    let editor = Editor {
        program: bare.to_str().unwrap().to_owned(),
        args: Vec::new(),
    };
    editor.open(&file).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap().trim(),
        "edited by code.cmd"
    );
}

// Saving the result

#[test]
fn replace_text_saves_only_changed_fields() {
    let fx = Fx::new();
    let task = fx.task_with("Title", |t| t.description = Some("Old".into()));
    let started = TaskText::of(&task);
    let edited = text("Title", Some("New"), Some("- [ ] works"));

    let saved = fx
        .task_service()
        .replace_text(&task.id, &started, &edited)
        .unwrap();

    assert_eq!(TaskText::of(&saved), edited);
    let history = fx.tasks().history(&task.id, 10).unwrap();
    let edit = history.last().unwrap();
    let detail = edit.detail.as_ref().unwrap().to_string();
    assert!(detail.contains("description"), "{detail}");
    assert!(detail.contains("acceptance_criteria"), "{detail}");
    assert!(
        !detail.contains("\"title\""),
        "an unchanged title is not rewritten: {detail}"
    );
}

#[test]
fn replace_text_refuses_to_overwrite_a_change_made_meanwhile() {
    let fx = Fx::new();
    let task = fx.task("Title");
    let started = TaskText::of(&task);
    fx.tasks()
        .update(
            &task.id,
            peg::task::model::UpdateTask {
                description: Some(Some("Someone else's".into())),
                ..Default::default()
            },
        )
        .unwrap();

    let refused =
        fx.task_service()
            .replace_text(&task.id, &started, &text("Title", Some("Mine"), None));

    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert_eq!(
        fx.tasks()
            .find_by_id(&task.id)
            .unwrap()
            .description
            .as_deref(),
        Some("Someone else's")
    );
}
