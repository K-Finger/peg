//! `editor.rs` edits a task's text in the user's own editor. [`edit`] writes the title,
//! description, and acceptance criteria to a temporary Markdown file, opens it with the editor
//! [`Editor::resolve`] picks, and reads the [`TaskText`] back. `peg board` and `peg task edit`
//! both use it.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::task::model::Task;

/// Marker lines that split the file into its fields. Comments keep them out of rendered
/// Markdown, and their exact text keeps headings a user writes from splitting a field.
const DESCRIPTION: &str = "<!-- peg: description -->";
const CRITERIA: &str = "<!-- peg: acceptance criteria -->";
/// Starts the lines Peg writes for the user, which reading the file back skips.
const NOTE: &str = "<!-- peg:";
/// Environment variables naming the user's editor, strongest first: one for Peg alone, then
/// the two every terminal tool reads.
pub const EDITOR_VARIABLES: [&str; 3] = ["PEG_EDITOR", "VISUAL", "EDITOR"];
/// Editors that run in a terminal, in the order [`Editor::choose`] looks for them.
pub const TERMINAL_EDITORS: [&str; 4] = ["nvim", "vim", "nano", "vi"];

/// [`TaskText`] is the part of a task edited as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskText {
    pub title: String,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
}

impl TaskText {
    /// Returns the text of `task`.
    pub fn of(task: &Task) -> Self {
        Self {
            title: task.title.clone(),
            description: task.description.clone(),
            acceptance_criteria: task.acceptance_criteria.clone(),
        }
    }

    /// Writes the fields as the Markdown file the user edits, headed by a note naming `key`.
    pub fn to_markdown(&self, key: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{NOTE} editing {key}. Save and quit to apply; quit without saving to cancel. -->"
        );
        let _ = writeln!(out, "# {}\n", self.title.trim());
        for (marker, body) in [
            (DESCRIPTION, &self.description),
            (CRITERIA, &self.acceptance_criteria),
        ] {
            let _ = writeln!(out, "{marker}");
            if let Some(body) = body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
                let _ = writeln!(out, "{body}");
            }
            out.push('\n');
        }
        out
    }

    /// Reads the fields back from an edited file. The title is the one line before the
    /// description marker, with or without its `#`. Empty sections become `None`. Fails with
    /// a message for the user when a marker is missing or the title is not one line.
    pub fn parse(markdown: &str) -> Result<Self, String> {
        let lines: Vec<&str> = markdown
            .lines()
            .filter(|line| {
                let line = line.trim();
                line == DESCRIPTION || line == CRITERIA || !line.starts_with(NOTE)
            })
            .collect();
        let find = |marker: &str| {
            lines
                .iter()
                .position(|line| line.trim() == marker)
                .ok_or_else(|| format!("the `{marker}` line is missing; put it back to save"))
        };
        let (description, criteria) = (find(DESCRIPTION)?, find(CRITERIA)?);
        if criteria < description {
            return Err("the description marker must come before the criteria marker".into());
        }
        let titles: Vec<&str> = lines[..description]
            .iter()
            .map(|line| line.trim().trim_start_matches('#').trim())
            .filter(|line| !line.is_empty())
            .collect();
        let title = match titles.as_slice() {
            [title] => title.to_string(),
            [] => return Err("the title is empty; write it on the `# ` line".into()),
            _ => return Err("the title must be one line, above the description marker".into()),
        };
        let section =
            |range: &[&str]| Some(range.join("\n").trim().to_owned()).filter(|s| !s.is_empty());
        Ok(Self {
            title,
            description: section(&lines[description + 1..criteria]),
            acceptance_criteria: section(&lines[criteria + 1..]),
        })
    }
}

/// [`Edited`] is the text the user saved and the file holding it. The caller deletes the
/// file once the text is stored, and otherwise names it so the user can recover the text.
#[derive(Debug)]
pub struct Edited {
    pub text: TaskText,
    pub file: PathBuf,
}

/// Opens `text` in the user's editor and returns what they saved, or `None` when they
/// changed nothing. A file that cannot be read back reopens with the problem noted at the top,
/// so nothing typed is lost; deleting everything cancels.
pub fn edit(key: &str, text: &TaskText) -> io::Result<Option<Edited>> {
    let editor = Editor::resolve();
    edit_with(key, text, |path| editor.open(path))
}

/// Runs the edit loop of [`edit`] with `open` in place of the editor, so tests can script
/// what the user types.
pub fn edit_with(
    key: &str,
    text: &TaskText,
    mut open: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<Option<Edited>> {
    let original = text.to_markdown(key);
    // Board labels such as `#7` make poor file names.
    let name: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let file = tempfile::Builder::new()
        .prefix(&format!("peg-{name}-"))
        .suffix(".md")
        .tempfile()?;
    std::fs::write(file.path(), &original)?;
    // What the file held when the editor last opened, to tell a fix from giving up.
    let mut shown = original.clone();
    loop {
        open(file.path())?;
        let saved = std::fs::read_to_string(file.path())?;
        if saved == original || saved.trim().is_empty() {
            return Ok(None);
        }
        let problem = match TaskText::parse(&saved) {
            Ok(edited) if edited == *text => return Ok(None),
            Ok(edited) => {
                let file = file.into_temp_path().keep().map_err(|e| e.error)?;
                return Ok(Some(Edited { text: edited, file }));
            }
            Err(problem) => problem,
        };
        if saved == shown {
            // Quit without fixing it: keep the text rather than reopen forever.
            let file = file.into_temp_path().keep().map_err(|e| e.error)?;
            return Err(io::Error::other(format!(
                "{problem}; your text is in {}",
                file.display()
            )));
        }
        let error_note = format!("{NOTE} error");
        let unmarked: String = saved
            .lines()
            .filter(|line| !line.trim_start().starts_with(&error_note))
            .map(|line| format!("{line}\n"))
            .collect();
        shown = format!("{NOTE} error: {problem} -->\n{unmarked}");
        std::fs::write(file.path(), &shown)?;
    }
}

/// [`Editor`] is the program and arguments that open a file for editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub program: String,
    pub args: Vec<String>,
}

impl Editor {
    /// Picks the editor for this machine, as [`Editor::choose`] describes.
    pub fn resolve() -> Self {
        let variables = EDITOR_VARIABLES.map(|var| std::env::var(var).ok());
        Self::choose(variables, |name| find_program(name).is_some(), git_editor)
    }

    /// Picks the editor. A choice the user made wins: the first of `variables`
    /// ([`EDITOR_VARIABLES`]) that is set. Without one, the first of [`TERMINAL_EDITORS`] that
    /// is `installed`, then the `git_editor` setting, then Notepad on Windows or `vi`
    /// elsewhere. Git's setting is a choice for commit messages, often made by an installer,
    /// and a terminal editor opens in the board's own terminal where a GUI editor such as VS
    /// Code would take the user to another window.
    pub fn choose(
        variables: [Option<String>; 3],
        installed: impl Fn(&str) -> bool,
        git_editor: impl FnOnce() -> Option<String>,
    ) -> Self {
        let bare = |program: &str| Self {
            program: program.to_owned(),
            args: Vec::new(),
        };
        variables
            .iter()
            .flatten()
            .find_map(|command| Self::parse(command))
            .or_else(|| {
                TERMINAL_EDITORS
                    .iter()
                    .find(|name| installed(name))
                    .map(|name| bare(name))
            })
            .or_else(|| git_editor().and_then(|command| Self::parse(&command)))
            .unwrap_or_else(|| bare(if cfg!(windows) { "notepad" } else { "vi" }))
    }

    /// Splits an editor setting such as `"C:\Program Files\Code\code" --wait` into a program
    /// and arguments. Quotes group words; backslashes stay literal, since they separate
    /// Windows paths. Returns `None` for a blank setting.
    pub fn parse(command: &str) -> Option<Self> {
        let mut words = Vec::new();
        let mut word: Option<String> = None;
        let mut quote = None;
        for c in command.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => word.get_or_insert_default().push(c),
                (None, '"' | '\'') => {
                    quote = Some(c);
                    word.get_or_insert_default();
                }
                (None, c) if c.is_whitespace() => words.extend(word.take()),
                (None, c) => word.get_or_insert_default().push(c),
            }
        }
        words.extend(word);
        let mut words = words.into_iter();
        Some(Self {
            program: words.next()?,
            args: words.collect(),
        })
    }

    /// Runs the editor on `path` and waits for it to exit. A failed exit is an error, as
    /// Git treats it, since the file may hold half an edit.
    pub fn open(&self, path: &Path) -> io::Result<()> {
        let program = find_program(&self.program).unwrap_or_else(|| PathBuf::from(&self.program));
        let status = Command::new(&program)
            .args(&self.args)
            .arg(path)
            .status()
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("cannot run editor `{}`: {e}", self.program),
                )
            })?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "editor `{}` exited with {status}",
                self.program
            )));
        }
        Ok(())
    }
}

/// Returns `git config core.editor`, if Git is installed and sets one.
fn git_editor() -> Option<String> {
    let output = Command::new("git")
        .args(["config", "core.editor"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Finds `program` as a path or on `PATH`. On Windows a name without an extension gets the
/// ones a shell would try, and never itself: VS Code's `...\bin\code`, which Git's
/// `core.editor` names, is a shell script for Git Bash beside the `code.cmd` Windows runs.
pub fn find_program(program: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) && Path::new(program).extension().is_none() {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let candidates = |base: PathBuf| {
        extensions.iter().map(move |ext| {
            let mut path = base.clone().into_os_string();
            path.push(ext);
            PathBuf::from(path)
        })
    };
    let as_path = Path::new(program);
    if as_path.components().count() > 1 {
        return candidates(as_path.to_path_buf()).find(|p| p.is_file());
    }
    let dirs = std::env::var_os("PATH")?;
    std::env::split_paths(&dirs)
        .flat_map(|dir| candidates(dir.join(program)))
        .find(|p| p.is_file())
}
