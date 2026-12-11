//! `task_details.rs` is the `[2]` Task Details panel. [`TaskDetails`] shows one `TaskDetail` as
//! scrollable lines. `Board` selects the task named by the row under its cursor.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::ListState;

use super::Motion;
use unicode_width::UnicodeWidthStr;

use super::widgets::{
    FOCUS, NAME_WIDTH, SELECTED, abbreviate, panel, priority_name, render_rows, status_color,
    status_label, truncate,
};
use crate::task::model::Priority;

use super::dependencies::dependency_lines;
use super::text_area::TextArea;
pub use super::view::TaskDetail;
use super::view::TaskRow;

/// Color of section headings.
pub(super) const HEADING: Color = Color::LightBlue;
/// Color of the border around the description and criteria, as on an unfocused edit box.
const BOX_BORDER: Color = Color::DarkGray;

/// [`DetailLine`] holds one display line.
enum DetailLine<'a> {
    Decoration(Line<'static>),
    Text(Line<'static>),
    /// A row of the Dependencies section naming a task in either list, what the task depends
    /// on first. Enter jumps to the first it names.
    Task(Line<'static>, [Option<&'a TaskRow>; 2]),
    /// Any other line of the Dependencies section, such as its headings.
    Dependency(Line<'static>),
}

impl DetailLine<'_> {
    /// Returns whether the details cursor can rest on this line.
    fn selectable(&self) -> bool {
        !matches!(self, Self::Decoration(_) | Self::Dependency(_))
    }

    fn into_line(self) -> Line<'static> {
        match self {
            Self::Text(line)
            | Self::Decoration(line)
            | Self::Dependency(line)
            | Self::Task(line, _) => line,
        }
    }
}

/// [`TaskDetails`] is the details panel's cursor and scroll position for one task.
#[derive(Default)]
pub struct TaskDetails {
    state: ListState,
    /// Inner width from the last render, which `move_cursor` and `target` wrap to.
    width: u16,
    /// Lines the panel showed at its last render, which bounds `scroll`.
    page: usize,
    /// Key of the shown task, so `show` resets the cursor only on a new task.
    shown: Option<String>,
    /// The dependency list being edited, `true` for blocking, which shows the Dependencies
    /// section even with nothing in it.
    links: Option<bool>,
    /// Inside of the panel at its last render, which `dependency_side_at` maps clicks in.
    body: Rect,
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
        let key = detail.map(|d| d.row.key.as_str());
        if key == self.shown.as_deref() {
            return;
        }
        self.shown = key.map(str::to_owned);
        self.state = ListState::default();
        self.state.select(Some(0));
    }

    /// Keeps the cursor on the task row it named before `before` was reloaded as `after`,
    /// wherever that row moved. A cursor on any other line keeps its index.
    pub fn reanchor(&mut self, before: &TaskDetail, after: &TaskDetail) {
        let Some(key) = self.target(before) else {
            return;
        };
        if let Some(i) = self
            .lines(after)
            .iter()
            .position(|l| match l {
                DetailLine::Task(_, tasks) => tasks.iter().flatten().any(|row| row.key == key),
                _ => false,
            })
        {
            self.state.select(Some(i));
        }
    }

    /// Moves the cursor over `detail`'s selectable lines, staying put at either end. With no
    /// cursor, after scrolling past every selectable line, it lands on the first selectable
    /// line from the top of the view, else the last one above it.
    pub fn move_cursor(&mut self, motion: Motion, detail: &TaskDetail) {
        let lines = self.lines(detail);
        let Some(current) = self.state.selected() else {
            let top = self.state.offset().min(lines.len());
            let target = (top..lines.len())
                .find(|&i| lines[i].selectable())
                .or_else(|| (0..top).rev().find(|&i| lines[i].selectable()));
            self.state.select(target);
            return;
        };
        // A reload can shrink the details before the next draw clamps the cursor.
        let current = current.min(lines.len());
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

    /// Scrolls `detail`'s lines one line, or to either end, as the mouse wheel does, whether
    /// or not the cursor would move. A cursor scrolled out of view moves to the nearest
    /// selectable line in view, or to none while no such line is in view.
    pub fn scroll(&mut self, motion: Motion, detail: &TaskDetail) {
        let lines = self.lines(detail);
        let last = lines.len().saturating_sub(self.page);
        let offset = self.state.offset().min(last);
        let offset = match motion {
            Motion::Next => (offset + 1).min(last),
            Motion::Previous => offset.saturating_sub(1),
            Motion::First => 0,
            Motion::Last => last,
        };
        *self.state.offset_mut() = offset;
        let view = offset..(offset + self.page).min(lines.len());
        let cursor = match self.state.selected() {
            Some(cursor) if view.contains(&cursor) => Some(cursor),
            // Off the top, the first line in view is nearest; off the bottom, the last.
            Some(cursor) if cursor < offset => view.clone().find(|&i| lines[i].selectable()),
            _ => view.clone().rev().find(|&i| lines[i].selectable()),
        };
        self.state.select(cursor);
    }

    /// Returns the key of the task the cursor line names.
    pub fn target(&self, detail: &TaskDetail) -> Option<String> {
        let lines = self.lines(detail);
        match lines.get(self.state.selected()?)? {
            DetailLine::Task(_, [first, second]) => first.or(*second).map(|row| row.key.clone()),
            _ => None,
        }
    }

    /// Shows the Dependencies section with the list `side` being edited, `true` for blocking,
    /// or as usual when `None`.
    pub fn edit_links(&mut self, side: Option<bool>) {
        self.links = side;
    }

    /// Returns which of `detail`'s dependency lists `position` is over, `true` for blocking
    /// in the right half of the panel, or `None` off the Dependencies section.
    pub fn dependency_side_at(&self, detail: &TaskDetail, position: Position) -> Option<bool> {
        self.dependency_at(detail, position).map(|(side, _)| side)
    }

    /// Returns the key of the task in `detail`'s dependency lists at `position`, if any.
    pub fn dependency_task_at(&self, detail: &TaskDetail, position: Position) -> Option<String> {
        let (side, tasks) = self.dependency_at(detail, position)?;
        tasks[usize::from(side)].map(|row| row.key.clone())
    }

    /// Returns which list `position` is over, `true` for blocking, and the tasks its row
    /// names, or `None` off the Dependencies section.
    fn dependency_at<'a>(
        &self,
        detail: &'a TaskDetail,
        position: Position,
    ) -> Option<(bool, [Option<&'a TaskRow>; 2])> {
        if !self.body.contains(position) {
            return None;
        }
        let index = self.state.offset() + usize::from(position.y - self.body.y);
        let tasks = match self.lines(detail).get(index)? {
            DetailLine::Task(_, tasks) => *tasks,
            DetailLine::Dependency(_) => [None, None],
            _ => return None,
        };
        Some((position.x >= self.body.x + self.body.width / 2, tasks))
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
        self.body = body;
        self.page = usize::from(body.height);
        let Some(detail) = detail else {
            return;
        };
        let lines = self.lines(detail);
        let highlight = if focused {
            Style::new().bg(SELECTED)
        } else {
            Style::new()
        };
        render_lines(frame, body, lines, &mut self.state, highlight);
    }

    /// Draws the panel as [`TaskDetails::render`] does while `editing` changes some of its
    /// text: the same lines in the same places, the edited text in the focus color with the
    /// terminal cursor in it, and `hint` in the bottom border.
    pub fn render_editing(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        detail: &TaskDetail,
        editing: Editing,
        hint: &str,
    ) {
        let block =
            panel("[2]-Task Details", true).title_bottom(Line::from(hint).fg(Color::DarkGray));
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.width = body.width;
        if body.is_empty() {
            return;
        }
        let (width, page) = (body.width, body.height as usize);
        let (lines, line, column) = match editing {
            Editing::Title(title) => {
                let layout = title.layout(box_room(width), page);
                let rows = title_box(layout.rows, width, Some(FOCUS));
                let boxes = shown_boxes(detail, width);
                let (lines, _) = assemble(detail, width, rows, boxes, self.links);
                // The title's text starts after the ID and status, a blank line, and the box's
                // top border, and its border and padding come before the text.
                (
                    lines,
                    TITLE_START + 1 + layout.cursor.0,
                    2 + layout.cursor.1,
                )
            }
            Editing::Text { boxes, focused } => {
                let layouts = boxes.each_mut().map(|b| b.layout(box_room(width), page));
                let (row, column) = layouts[focused].cursor;
                let [description, criteria] = layouts;
                let boxes = [(0, description), (1, criteria)].map(|(i, layout)| {
                    let color = (i == focused).then_some(FOCUS);
                    boxed(BOX_TITLES[i], layout.rows, width, color, Style::new())
                });
                let title = shown_title(detail, width);
                let (lines, starts) = assemble(detail, width, title, boxes, self.links);
                // The box's text starts on the line after its top border, and its border and
                // padding come before the text.
                (lines, starts[focused] + 1 + row, 2 + column)
            }
        };
        // Selecting the cursor line, with no highlight, scrolls the list to keep it in view.
        self.editing.select(Some(line));
        render_lines(frame, body, lines, &mut self.editing, Style::new());
        let y = line.saturating_sub(self.editing.offset());
        if y < body.height as usize {
            let x = body.x + column.min(usize::from(body.width - 1)) as u16;
            frame.set_cursor_position(Position::new(x, body.y + y as u16));
        }
    }

    /// Lays out task details using the panel's last rendered width.
    fn lines<'a>(&self, detail: &'a TaskDetail) -> Vec<DetailLine<'a>> {
        build_lines(detail, self.width.max(1), self.links)
    }
}

/// Draws the visible lines and records the first line for cursor placement.
fn render_lines(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<DetailLine<'_>>,
    state: &mut ListState,
    highlight: Style,
) {
    render_rows(frame, area, state, lines.len(), highlight, |range| {
        lines
            .into_iter()
            .skip(range.start)
            .take(range.len())
            .map(DetailLine::into_line)
    });
}

/// [`Editing`] is the text of a task being changed in the details panel.
pub enum Editing<'a> {
    Title(&'a mut TextArea),
    /// The description and criteria, with the index of the box taking keys. Both boxes show
    /// even when empty, so either can be filled in.
    Text {
        boxes: &'a mut [TextArea; 2],
        focused: usize,
    },
}

/// Titles of the boxes holding a task's text, description first.
const BOX_TITLES: [&str; 2] = ["Description", "Acceptance Criteria"];

/// Lays out the whole panel for an inner width of `width` columns, the dependency list
/// `links` being edited.
fn build_lines(detail: &TaskDetail, width: u16, links: Option<bool>) -> Vec<DetailLine<'_>> {
    let title = shown_title(detail, width);
    assemble(detail, width, title, shown_boxes(detail, width), links).0
}

/// Wraps the title as renaming does, so starting to rename moves nothing.
fn shown_title(detail: &TaskDetail, width: u16) -> Vec<DetailLine<'static>> {
    let rows = TextArea::new(&detail.row.title)
        .layout(box_room(width), 1)
        .rows;
    title_box(rows, width, None)
}

/// Boxes the title's rows in bold white so the title stands out from the text below it, the
/// border in `color` or grey.
fn title_box(rows: Vec<String>, width: u16, color: Option<Color>) -> Vec<DetailLine<'static>> {
    boxed(
        "Title",
        rows,
        width,
        color,
        Style::new().fg(Color::White).bold(),
    )
}

/// Boxes the description and criteria as stored, leaving out an empty one.
fn shown_boxes(detail: &TaskDetail, width: u16) -> [Vec<DetailLine<'static>>; 2] {
    let texts = [&detail.description, &detail.acceptance_criteria];
    [0, 1].map(|i| {
        let text = texts[i].as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            return Vec::new();
        }
        let rows = TextArea::new(text).layout(box_room(width), 1).rows;
        boxed(BOX_TITLES[i], rows, width, None, Style::new())
    })
}

/// Index of the title box's top border: after the ID and status line and a blank line.
const TITLE_START: usize = 2;

/// Puts the ID, status, assignee, and priority over `title`, then the description box, the
/// Dependencies section with the list `links` being edited, and the criteria box, a blank
/// line before each, skipping any that is empty. Returns the lines and the index of each
/// box's top border.
fn assemble<'a>(
    detail: &'a TaskDetail,
    width: u16,
    title: Vec<DetailLine<'a>>,
    [description, criteria]: [Vec<DetailLine<'a>>; 2],
    links: Option<bool>,
) -> (Vec<DetailLine<'a>>, [usize; 2]) {
    let mut lines = vec![
        top_line(&detail.row, detail.priority, width),
        DetailLine::Decoration(Line::default()),
    ];
    lines.extend(title);
    let mut starts = [0; 2];
    let sections = [
        (Some(0), description),
        (None, dependencies_section(detail, width, links)),
        (Some(1), criteria),
    ];
    for (box_index, section) in sections {
        if section.is_empty() {
            continue;
        }
        lines.push(DetailLine::Decoration(Line::default()));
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

/// Draws `rows` in `text` style inside a box titled `title`, its border in `color` or grey and
/// its title in `color` or the heading blue. The text lines take the cursor; the borders do not.
fn boxed(
    title: &str,
    rows: Vec<String>,
    width: u16,
    color: Option<Color>,
    text: Style,
) -> Vec<DetailLine<'static>> {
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
    let mut lines = vec![DetailLine::Decoration(top)];
    lines.extend(rows.into_iter().map(|row| {
        let gap = room.saturating_sub(row.width());
        DetailLine::Text(Line::from(vec![
            border("│ ".into()),
            Span::styled(row, text),
            Span::raw(format!("{} ", " ".repeat(gap))),
            border("│".into()),
        ]))
    }));
    lines.push(DetailLine::Decoration(Line::from(border(format!(
        "╰{}╯",
        "─".repeat(width.saturating_sub(2))
    )))));
    lines
}

/// Lays out the ID and status on the left, the priority centered, and the assignee on the
/// right. When they do not fit, the priority drops the word "Priority", then the assignee is
/// cut short, and only a panel too narrow for even that leaves the assignee out. The priority
/// moves right of center rather than touch the status.
fn top_line(row: &TaskRow, priority: Priority, width: u16) -> DetailLine<'static> {
    let color = status_color(row.status);
    let mut line = vec![
        Span::raw(row.label.clone()).fg(color),
        Span::raw(" "),
        Span::raw(status_label(row.status)).fg(color),
    ];
    let width = width as usize;
    let left: usize = line.iter().map(Span::width).sum();
    let name = abbreviate(row.assignee.as_deref().unwrap_or("Unassigned"), NAME_WIDTH);
    // Where a priority label `label_width` columns wide starts: centered, or a column past
    // the status when centering would overlap it.
    let start_of = |label_width: usize| (width.saturating_sub(label_width) / 2).max(left + 1);
    let level = priority_name(priority);
    let long = format!("{level} Priority");
    let label = if start_of(long.width()) + long.width() + 1 + name.width() <= width {
        long
    } else {
        truncate(level, width.saturating_sub(left + 1))
    };
    let start = start_of(label.width());
    // The name keeps a column clear of the priority.
    let name_room = width.saturating_sub(start + label.width() + 1);
    line.push(Span::raw(" ".repeat(start.saturating_sub(left))));
    line.push(Span::raw(label).fg(priority_color(priority)));
    // Less room than a character and its `…` would name nobody.
    if name_room >= 2 {
        let name = abbreviate(&name, name_room);
        let used: usize = line.iter().map(Span::width).sum();
        line.push(Span::raw(" ".repeat(width.saturating_sub(used + name.width()))));
        let name = Span::raw(name);
        line.push(match row.assignee {
            Some(_) => name,
            None => name.fg(Color::DarkGray),
        });
    }
    DetailLine::Text(Line::from(line))
}

/// Lays out the Dependencies section: what `detail` depends on and the tasks it blocks, each
/// line naming a related task selectable. It is empty when the task has neither, unless
/// `links` names the list being edited.
fn dependencies_section(
    detail: &TaskDetail,
    width: u16,
    links: Option<bool>,
) -> Vec<DetailLine<'_>> {
    dependency_lines(&detail.dependencies, &detail.blocking, width, links)
        .into_iter()
        .map(|dependency| match dependency.tasks {
            [None, None] => DetailLine::Dependency(dependency.line),
            tasks => DetailLine::Task(dependency.line, tasks),
        })
        .collect()
}

fn priority_color(priority: Priority) -> Color {
    match priority {
        Priority::Urgent => Color::Red,
        Priority::High => FOCUS,
        Priority::Medium => Color::Yellow,
        Priority::Low => Color::DarkGray,
    }
}
