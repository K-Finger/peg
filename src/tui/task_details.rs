//! `task_details.rs` is the `[2]` Task Details panel. [`TaskDetails`] shows one `TaskDetail` as
//! scrollable lines. `Board` selects the task named by the row under its cursor.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState};

use super::Motion;
use unicode_width::UnicodeWidthStr;

use super::widgets::{FOCUS, SELECTED, panel, status_color, status_label, task_row, truncate};
use crate::task::model::Priority;

use super::text_area::{Layout, TextArea};
pub use super::view::TaskDetail;
use super::view::TaskRow;

/// Color of section headings.
const HEADING: Color = Color::LightBlue;
/// Color of the border around the description and criteria, as on an unfocused edit box.
const BOX_BORDER: Color = Color::DarkGray;
/// Prefixes whose wrapped lines indent to align with the text after them.
const HANGING_PREFIXES: [&str; 5] = ["[ ] ", "[x] ", "[X] ", "- ", "* "];

/// [`Kind`] is what a [`DetailLine`] holds. The cursor rests only on text and task rows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Blank,
    Heading,
    Text,
    /// A row naming another task, by [`TaskRow::key`].
    Task(String),
}

/// [`DetailLine`] is one rendered line of the panel.
struct DetailLine {
    kind: Kind,
    line: Line<'static>,
}

impl DetailLine {
    fn blank() -> Self {
        Self {
            kind: Kind::Blank,
            line: Line::default(),
        }
    }

    fn heading(title: &str) -> Self {
        Self {
            kind: Kind::Heading,
            line: Line::from(title.to_owned()).fg(HEADING).bold(),
        }
    }

    fn text(line: impl Into<Line<'static>>) -> Self {
        Self {
            kind: Kind::Text,
            line: line.into(),
        }
    }

    fn task(row: &TaskRow, line: Line<'static>) -> Self {
        Self {
            kind: Kind::Task(row.key.clone()),
            line,
        }
    }

    /// Returns whether the details cursor can rest on this line.
    fn selectable(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::Task(_))
    }
}

/// [`TaskDetails`] is the details panel's cursor and scroll position for one task.
#[derive(Default)]
pub struct TaskDetails {
    state: ListState,
    /// Inner width from the last render, which `move_cursor` and `target` wrap to.
    width: u16,
    /// Key of the shown task, so `show` resets the cursor only on a new task.
    shown: Option<String>,
    /// Scroll position while the task's text is edited, which follows the text cursor.
    editing: ListState,
}

impl TaskDetails {
    /// Creates a details panel with its cursor at the start.
    pub fn new() -> Self {
        Self::default()
    }

    /// Points the panel at `detail`, resetting the cursor when the task changes.
    pub fn show(&mut self, detail: Option<&TaskDetail>) {
        let key = detail.map(|d| d.row.key.clone());
        if key == self.shown {
            return;
        }
        self.shown = key;
        self.state = ListState::default();
        self.state.select(Some(0));
    }

    /// Keeps the cursor on the task row it named before `before` was reloaded as `after`,
    /// wherever that row moved. A cursor on any other line keeps its index.
    pub fn reanchor(&mut self, before: &TaskDetail, after: &TaskDetail) {
        let Some(key) = self.target(before) else {
            return;
        };
        let target = Kind::Task(key);
        if let Some(i) = self.lines(after).iter().position(|l| l.kind == target) {
            self.state.select(Some(i));
        }
    }

    /// Moves the cursor over `detail`'s selectable lines, staying put at either end.
    pub fn move_cursor(&mut self, motion: Motion, detail: &TaskDetail) {
        let lines = self.lines(detail);
        // A reload can shrink the details before the next draw clamps the cursor.
        let current = self.state.selected().unwrap_or(0).min(lines.len());
        let target = match motion {
            Motion::Next => (current + 1..lines.len()).find(|&i| lines[i].selectable()),
            Motion::Previous => (0..current).rev().find(|&i| lines[i].selectable()),
            Motion::First => lines.iter().position(DetailLine::selectable),
            Motion::Last => lines.iter().rposition(DetailLine::selectable),
        };
        if target.is_some() {
            self.state.select(target);
        }
    }

    /// Returns the key of the task the cursor line names.
    pub fn target(&self, detail: &TaskDetail) -> Option<String> {
        let lines = self.lines(detail);
        match &lines.get(self.state.selected()?)?.kind {
            Kind::Task(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// Draws the panel into `area`, highlighting the cursor line only while focused.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        detail: Option<&TaskDetail>,
        focused: bool,
    ) {
        let block = panel("[2]-Task Details", focused);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.width = body.width;
        let Some(detail) = detail else {
            return;
        };
        let lines = self.lines(detail);
        if let Some(i) = self.state.selected() {
            self.state
                .select(Some(i.min(lines.len().saturating_sub(1))));
        }
        let items: Vec<ListItem> = lines.into_iter().map(|l| ListItem::new(l.line)).collect();
        let highlight = if focused {
            Style::new().bg(SELECTED)
        } else {
            Style::new()
        };
        let list = List::new(items).highlight_style(highlight);
        frame.render_stateful_widget(list, body, &mut self.state);
    }

    /// Draws the panel as [`TaskDetails::render`] does while `boxes` (the description and
    /// criteria) are edited: the same lines in the same places, the box at `focused` outlined
    /// in the focus color with the terminal cursor in it, and `hint` in the bottom border.
    pub fn render_editing(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        detail: &TaskDetail,
        boxes: &mut [TextArea; 2],
        focused: usize,
        hint: &str,
    ) {
        let block =
            panel("[2]-Task Details", true).title_bottom(Line::from(hint).fg(Color::DarkGray));
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.width = body.width;
        let page = body.height as usize;
        let layouts = boxes
            .each_mut()
            .map(|b| b.layout(box_room(body.width), page));
        let (lines, line, column) = build_edit_lines(detail, body.width, &layouts, focused);
        // Selecting the cursor line, with no highlight, scrolls the list to keep it in view.
        self.editing.select(Some(line));
        let items: Vec<ListItem> = lines.into_iter().map(|l| ListItem::new(l.line)).collect();
        frame.render_stateful_widget(List::new(items), body, &mut self.editing);
        let y = line.saturating_sub(self.editing.offset());
        if y < body.height as usize {
            // The box's border and padding come before the text.
            let x = body.x + 2 + column as u16;
            frame.set_cursor_position(Position::new(x, body.y + y as u16));
        }
    }

    /// Lays out task details using the panel's last rendered width.
    fn lines(&self, detail: &TaskDetail) -> Vec<DetailLine> {
        build_lines(detail, self.width.max(1))
    }
}

/// Titles of the boxes holding a task's text, description first.
const BOX_TITLES: [&str; 2] = ["Description", "Acceptance Criteria"];

/// Lays out the whole panel for an inner width of `width` columns.
fn build_lines(detail: &TaskDetail, width: u16) -> Vec<DetailLine> {
    let texts = [&detail.description, &detail.acceptance_criteria];
    let boxes = [0, 1].map(|i| {
        let text = texts[i].as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            return Vec::new();
        }
        let rows = TextArea::new(text).layout(box_room(width), 1).rows;
        boxed(BOX_TITLES[i], rows, width, None)
    });
    assemble(detail, width, boxes).0
}

/// Lays out the panel as [`build_lines`] does, with `layouts` in its boxes and the box at
/// `focused` drawn focused. Both boxes show even when empty, so either can be filled in.
/// Returns the lines with the cursor's line and column.
fn build_edit_lines(
    detail: &TaskDetail,
    width: u16,
    layouts: &[Layout; 2],
    focused: usize,
) -> (Vec<DetailLine>, usize, usize) {
    let boxes = [0, 1].map(|i| {
        let color = (i == focused).then_some(FOCUS);
        boxed(BOX_TITLES[i], layouts[i].rows.clone(), width, color)
    });
    let (lines, starts) = assemble(detail, width, boxes);
    let (row, column) = layouts[focused].cursor;
    // The box's text starts on the line after its top border.
    (lines, starts[focused] + 1 + row, column)
}

/// Puts the header, the description box, the dependency and blocking rows, and the criteria
/// box in order, a blank line before each, skipping any that is empty. Returns the lines and
/// the index of each box's top border.
fn assemble(
    detail: &TaskDetail,
    width: u16,
    [description, criteria]: [Vec<DetailLine>; 2],
) -> (Vec<DetailLine>, [usize; 2]) {
    let mut lines = header(&detail.row, detail.priority, width);
    let mut starts = [0; 2];
    let sections = [
        (Some(0), description),
        (
            None,
            headed("Dependencies", task_rows(&detail.dependencies, width, "← ")),
        ),
        (
            None,
            headed(
                "Blocking",
                task_rows(&detail.blocking, width, "also needs "),
            ),
        ),
        (Some(1), criteria),
    ];
    for (box_index, section) in sections {
        if section.is_empty() {
            continue;
        }
        lines.push(DetailLine::blank());
        if let Some(i) = box_index {
            starts[i] = lines.len();
        }
        lines.extend(section);
    }
    (lines, starts)
}

/// Columns of text a box holds in a panel `width` columns wide: border and padding take two
/// on each side.
fn box_room(width: u16) -> usize {
    (width as usize).saturating_sub(4).max(1)
}

/// Puts a heading over `body`, or returns nothing when `body` is empty.
fn headed(title: &str, body: Vec<DetailLine>) -> Vec<DetailLine> {
    if body.is_empty() {
        return body;
    }
    std::iter::once(DetailLine::heading(title))
        .chain(body)
        .collect()
}

/// Draws `rows` inside a box titled `title`, its border in `color` or grey and its title in
/// `color` or the heading blue. The text lines take the cursor; the borders do not.
fn boxed(title: &str, rows: Vec<String>, width: u16, color: Option<Color>) -> Vec<DetailLine> {
    let room = box_room(width);
    let width = width as usize;
    let border = |s: String| Span::raw(s).fg(color.unwrap_or(BOX_BORDER));
    let top = Line::from(vec![
        border("╭ ".into()),
        Span::raw(title.to_owned())
            .fg(color.unwrap_or(HEADING))
            .bold(),
        border(format!(
            " {}╮",
            "─".repeat(width.saturating_sub(title.width() + 4))
        )),
    ]);
    let mut lines = vec![DetailLine {
        kind: Kind::Heading,
        line: top,
    }];
    lines.extend(rows.into_iter().map(|text| {
        let gap = room.saturating_sub(text.width());
        DetailLine::text(Line::from(vec![
            border("│".into()),
            Span::raw(format!(" {text}{} ", " ".repeat(gap))),
            border("│".into()),
        ]))
    }));
    lines.push(DetailLine {
        kind: Kind::Blank,
        line: Line::from(border(format!("╰{}╯", "─".repeat(width.saturating_sub(2))))),
    });
    lines
}

/// Lays out the ID, status, and assignee, then the wrapped title and the priority.
fn header(row: &TaskRow, priority: Priority, width: u16) -> Vec<DetailLine> {
    let color = status_color(row.status);
    let left = vec![
        Span::raw(row.label.clone()).fg(color),
        Span::raw("  "),
        Span::raw(status_label(row.status)).fg(color),
    ];
    let left_width: usize = left.iter().map(Span::width).sum();
    let room = (width as usize).saturating_sub(left_width + 1);
    let assignee = match &row.assignee {
        Some(name) => Span::raw(truncate(name, room)),
        None => Span::raw(truncate("Unassigned", room)).fg(Color::DarkGray),
    };
    let gap = (width as usize).saturating_sub(left_width + assignee.width());
    let mut top = left;
    top.extend([Span::raw(" ".repeat(gap)), assignee]);

    let mut lines = vec![DetailLine::text(top)];
    lines.extend(
        wrap(&row.title, width as usize)
            .into_iter()
            .map(|title| DetailLine::text(Line::from(title).bold())),
    );
    lines.push(DetailLine::blank());
    lines.push(DetailLine::text(
        Line::from(priority_label(priority)).fg(priority_color(priority)),
    ));
    lines
}

/// Builds selectable dependency rows that retain the target task key.
fn task_rows(rows: &[TaskRow], width: u16, waiting_prefix: &str) -> Vec<DetailLine> {
    rows.iter()
        .map(|row| DetailLine::task(row, task_row(row, width, 0, waiting_prefix)))
        .collect()
}

fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "Urgent Priority",
        Priority::High => "High Priority",
        Priority::Medium => "Medium Priority",
        Priority::Low => "Low Priority",
    }
}

fn priority_color(priority: Priority) -> Color {
    match priority {
        Priority::Urgent => Color::Red,
        Priority::High => FOCUS,
        Priority::Medium => Color::Yellow,
        Priority::Low => Color::DarkGray,
    }
}

/// Word-wraps `text` to `width` columns, giving bullets and checkboxes a hanging indent.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    text.lines()
        .flat_map(|line| {
            let hang = HANGING_PREFIXES
                .iter()
                .find(|prefix| line.starts_with(*prefix))
                .map_or(0, |prefix| prefix.len());
            let indent = " ".repeat(if hang * 2 < width { hang } else { 0 });
            let options = textwrap::Options::new(width).subsequent_indent(&indent);
            textwrap::wrap(line.trim_end(), options)
                .into_iter()
                .map(|line| line.into_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}
