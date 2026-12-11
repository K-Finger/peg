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
    status_label,
};
use crate::task::model::Priority;

use super::dependencies::{DependencyLine, Slot, dependency_lines, join};
use super::text_area::TextArea;
pub use super::view::TaskDetail;
use super::view::TaskRow;

/// Color of section headings.
pub(super) const HEADING: Color = Color::LightBlue;
/// Keys the panel shows in its bottom border while focused.
const VIEW_HINT: &str = " h/j/k/l: move  Enter: edit ";
/// Color of the border around the description and criteria, as on an unfocused edit box.
const BOX_BORDER: Color = Color::DarkGray;

/// [`Field`] is the part of a task the details cursor is on, which Enter edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Status,
    Priority,
    Description,
    Criteria,
    DependsOn,
    Blocking,
}

/// [`DetailLine`] holds one display line.
enum DetailLine<'a> {
    Decoration(Line<'static>),
    /// A line the cursor rests on, and the field it shows, if any.
    Text(Line<'static>, Option<Field>),
    /// A row of the Dependencies section: each list's cell, what it holds, and the list's
    /// width, what the task depends on first. The cursor rests on each task and `+ Add`.
    Task {
        cells: [Line<'static>; 2],
        slots: [Slot<'a>; 2],
        widths: [usize; 2],
    },
    /// Any other line of the Dependencies section, such as its headings.
    Dependency(Line<'static>),
}

impl DetailLine<'_> {
    /// Draws the line, `highlight` naming the cell of a Dependencies row to mark.
    fn into_line(self, highlight: Option<(usize, Style)>) -> Line<'static> {
        match self {
            Self::Text(line, _) | Self::Decoration(line) | Self::Dependency(line) => line,
            Self::Task { cells, widths, .. } => join(cells, widths, highlight),
        }
    }
}

/// [`Stop`] is a cell of the grid the details cursor moves on: a line, and the list of a
/// Dependencies row, `0` for what the task depends on and on any other line.
type Stop = (usize, usize);

/// Returns the cells of the grid in `lines`, top to bottom and left to right: each text line,
/// and each task in a Dependencies row.
fn stops(lines: &[DetailLine]) -> Vec<Stop> {
    lines
        .iter()
        .enumerate()
        .flat_map(|(i, line)| match line {
            DetailLine::Task { slots, .. } => [0, 1].map(|c| slots[c].is_stop().then_some((i, c))),
            DetailLine::Text(..) => [Some((i, 0)), None],
            DetailLine::Decoration(_) | DetailLine::Dependency(_) => [None, None],
        })
        .flatten()
        .collect()
}

/// Returns the cell of `line` in `stops` nearest `column`: that column if the line has it,
/// else its other one.
fn on_line(stops: &[Stop], line: usize, column: usize) -> Option<Stop> {
    let cells: Vec<Stop> = stops.iter().copied().filter(|s| s.0 == line).collect();
    let same = cells.iter().copied().find(|s| s.1 == column);
    same.or(cells.first().copied())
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
    /// Inside of the panel at its last render, which `dependency_task_at` maps clicks in.
    body: Rect,
    /// The list of the Dependencies row the cursor is on, `0` on any other line.
    column: usize,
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
        self.place(Some((0, 0)));
    }

    /// Puts the cursor at `stop`, or removes it with `None`.
    fn place(&mut self, stop: Option<Stop>) {
        self.state.select(stop.map(|(line, _)| line));
        self.column = stop.map_or(0, |(_, column)| column);
    }

    /// Keeps the cursor on the task it named before `before` was reloaded as `after`,
    /// wherever that task moved. A cursor on any other line keeps its index.
    pub fn reanchor(&mut self, before: &TaskDetail, after: &TaskDetail) {
        let Some(key) = self.target(before) else {
            return;
        };
        let lines = self.lines(after);
        let found = stops(&lines).into_iter().find(|&(line, column)| match &lines[line] {
            DetailLine::Task { slots, .. } => slots[column].task().is_some_and(|row| row.key == key),
            _ => false,
        });
        if found.is_some() {
            self.place(found);
        }
    }

    /// Moves the cursor up or down `detail`'s grid, keeping its column where the line has
    /// one, and staying put at either end. With no cursor, after scrolling past every cell, it
    /// lands on the first cell from the top of the view, else the last one above it.
    pub fn move_cursor(&mut self, motion: Motion, detail: &TaskDetail) {
        let stops = stops(&self.lines(detail));
        let Some(current) = self.state.selected() else {
            let top = self.state.offset();
            let target = stops.iter().find(|s| s.0 >= top);
            self.place(target.or_else(|| stops.last()).copied());
            return;
        };
        let line = match motion {
            Motion::Next => stops.iter().map(|s| s.0).find(|&line| line > current),
            Motion::Previous => stops.iter().map(|s| s.0).rfind(|&line| line < current),
            Motion::First => stops.first().map(|s| s.0),
            Motion::Last => stops.last().map(|s| s.0),
        };
        if let Some(line) = line {
            self.place(on_line(&stops, line, self.column));
        }
    }

    /// Moves the cursor to the other list of a Dependencies row, `right` toward what the task
    /// blocks, staying put where that cell is empty or the line has one cell.
    pub fn move_column(&mut self, right: bool, detail: &TaskDetail) {
        let Some(current) = self.state.selected() else {
            return;
        };
        let column = usize::from(right);
        let stops = stops(&self.lines(detail));
        if stops.contains(&(current, column)) {
            self.place(Some((current, column)));
        }
    }

    /// Returns the field the cursor is on, which Enter edits.
    pub fn field(&self, detail: &TaskDetail) -> Option<Field> {
        match self.lines(detail).get(self.state.selected()?)? {
            DetailLine::Text(_, field) => *field,
            DetailLine::Task { .. } if self.column == 1 => Some(Field::Blocking),
            DetailLine::Task { .. } => Some(Field::DependsOn),
            _ => None,
        }
    }

    /// Scrolls `detail`'s lines one line, or to either end, as the mouse wheel does, whether
    /// or not the cursor would move. A cursor scrolled out of view moves to the nearest stop
    /// in view, or to none while no stop is in view.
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
        let in_view = stops(&lines).into_iter().filter(|s| view.contains(&s.0));
        match self.state.selected() {
            Some(cursor) if view.contains(&cursor) => {}
            // Off the top, the first stop in view is nearest; off the bottom, the last.
            Some(cursor) if cursor < offset => self.place(in_view.clone().next()),
            _ => self.place(in_view.last()),
        }
    }

    /// Returns the key of the task the cursor line names.
    pub fn target(&self, detail: &TaskDetail) -> Option<String> {
        let lines = self.lines(detail);
        match lines.get(self.state.selected()?)? {
            DetailLine::Task { slots, .. } => slots[self.column].task().map(|row| row.key.clone()),
            _ => None,
        }
    }

    /// Returns the key of the task in `detail`'s dependency lists at `position`, if any.
    pub fn dependency_task_at(&self, detail: &TaskDetail, position: Position) -> Option<String> {
        let (side, slots) = self.dependency_at(detail, position)?;
        slots[usize::from(side)].task().map(|row| row.key.clone())
    }

    /// Returns which list's `+ Add` is at `position`, `true` for blocking, if any.
    pub fn dependency_add_at(&self, detail: &TaskDetail, position: Position) -> Option<bool> {
        let (side, slots) = self.dependency_at(detail, position)?;
        matches!(slots[usize::from(side)], Slot::Add).then_some(side)
    }

    /// Returns which list `position` is over, `true` for blocking, and what its row holds,
    /// or `None` off the Dependencies section.
    fn dependency_at<'a>(
        &self,
        detail: &'a TaskDetail,
        position: Position,
    ) -> Option<(bool, [Slot<'a>; 2])> {
        if !self.body.contains(position) {
            return None;
        }
        let index = self.state.offset() + usize::from(position.y - self.body.y);
        let tasks = match self.lines(detail).get(index)? {
            DetailLine::Task { slots, .. } => *slots,
            DetailLine::Dependency(_) => [Slot::Blank; 2],
            _ => return None,
        };
        Some((position.x >= self.body.x + self.body.width / 2, tasks))
    }

    /// Draws the panel into `area`, highlighting the cursor line and showing the keys that
    /// move it only while focused.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        detail: Option<&TaskDetail>,
        focused: bool,
    ) {
        let mut block = panel("[2]-Task Details", focused);
        if focused {
            block = block.title_bottom(Line::from(VIEW_HINT).fg(Color::DarkGray).right_aligned());
        }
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
        render_lines(frame, body, lines, &mut self.state, highlight, self.column);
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
        let hint = Line::from(hint).fg(Color::DarkGray).right_aligned();
        let block = panel("[2]-Task Details", true).title_bottom(hint);
        let body = block.inner(area);
        frame.render_widget(block, area);
        self.width = body.width;
        if body.is_empty() {
            return;
        }
        let (width, page) = (body.width, body.height as usize);
        let (lines, line, column) = match editing {
            Editing::Title(title) => {
                let row = &detail.row;
                let layout = title.layout(title_room(row, width), page);
                let rows = title_grid(row, layout.rows, FOCUS);
                let boxes = shown_boxes(detail, width);
                let (lines, _) = assemble(detail, width, rows, boxes);
                // The title starts the panel, its text in the grid's value column.
                let (line, column) = layout.cursor;
                (lines, line, value_column(row) + column)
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
                let (lines, starts) = assemble(detail, width, title, boxes);
                // The box's text starts on the line after its top border, and its border and
                // padding come before the text.
                (lines, starts[focused] + 1 + row, 2 + column)
            }
        };
        // Selecting the cursor line, with no highlight, scrolls the list to keep it in view.
        self.editing.select(Some(line));
        render_lines(frame, body, lines, &mut self.editing, Style::new(), 0);
        let y = line.saturating_sub(self.editing.offset());
        if y < body.height as usize {
            let x = body.x + column.min(usize::from(body.width - 1)) as u16;
            frame.set_cursor_position(Position::new(x, body.y + y as u16));
        }
    }

    /// Lays out task details using the panel's last rendered width.
    fn lines<'a>(&self, detail: &'a TaskDetail) -> Vec<DetailLine<'a>> {
        build_lines(detail, self.width.max(1))
    }
}

/// Draws the visible lines and records the first line for cursor placement. The cursor's
/// line takes `highlight`, or on a Dependencies row only its cell in list `column` does.
fn render_lines(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<DetailLine<'_>>,
    state: &mut ListState,
    highlight: Style,
    column: usize,
) {
    let cursor = state.selected();
    let on_row = matches!(cursor.and_then(|i| lines.get(i)), Some(DetailLine::Task { .. }));
    let (line_highlight, cell) = if on_row {
        (Style::new(), Some((column, highlight)))
    } else {
        (highlight, None)
    };
    render_rows(frame, area, state, lines.len(), line_highlight, |range| {
        lines
            .into_iter()
            .enumerate()
            .skip(range.start)
            .take(range.len())
            .map(move |(i, line)| line.into_line(cell.filter(|_| Some(i) == cursor)))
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

/// Lays out the whole panel for an inner width of `width` columns.
fn build_lines(detail: &TaskDetail, width: u16) -> Vec<DetailLine<'_>> {
    let title = shown_title(detail, width);
    assemble(detail, width, title, shown_boxes(detail, width)).0
}

/// Wraps the title as renaming does, so starting to rename moves nothing.
fn shown_title(detail: &TaskDetail, width: u16) -> Vec<DetailLine<'static>> {
    let row = &detail.row;
    let rows = TextArea::new(&row.title)
        .layout(title_room(row, width), 1)
        .rows;
    title_grid(row, rows, Color::White)
}

/// Labels of the fields under the title, right-aligned against the grid's gutter.
const FIELDS: [&str; 3] = ["Status", "Priority", "Assignee"];
/// Columns between a label and its value.
const GUTTER: usize = 3;

/// Returns the column where the grid's values start for `row`: past the widest label, or the
/// task's ID, which labels the title, and the gutter.
fn value_column(row: &TaskRow) -> usize {
    let widest = FIELDS.iter().map(|label| label.width()).max().unwrap_or(0);
    widest.max(row.label.width()) + GUTTER
}

/// Returns the columns the title wraps to beside the ID in a panel `width` columns wide.
fn title_room(row: &TaskRow, width: u16) -> usize {
    usize::from(width).saturating_sub(value_column(row)).max(1)
}

/// Draws a grid label right-aligned against the gutter for `row`, in `color`.
fn grid_label(row: &TaskRow, label: &str, color: Color) -> [Span<'static>; 2] {
    let width = value_column(row) - GUTTER;
    [
        Span::raw(format!("{label:>width$}")).fg(color),
        Span::raw(" ".repeat(GUTTER)),
    ]
}

/// Lays out the title's `rows` in the grid's value column, in bold `color`, the first beside
/// the task's ID in its status color.
fn title_grid(row: &TaskRow, rows: Vec<String>, color: Color) -> Vec<DetailLine<'static>> {
    rows.into_iter()
        .enumerate()
        .map(|(i, text)| {
            let label = if i == 0 { row.label.as_str() } else { "" };
            let mut spans = grid_label(row, label, status_color(row.status)).to_vec();
            spans.push(Span::raw(text).fg(color).bold());
            DetailLine::Text(Line::from(spans), None)
        })
        .collect()
}

/// Lays out the status, priority, and assignee under the title in a panel `width` columns
/// wide, each label right-aligned against the gutter and each value in its color. Enter on
/// the status or priority asks for a new one.
fn field_lines(row: &TaskRow, priority: Priority, width: u16) -> Vec<DetailLine<'static>> {
    let room = usize::from(width).saturating_sub(value_column(row));
    let assignee = match &row.assignee {
        Some(name) => Span::raw(abbreviate(name, room.min(NAME_WIDTH))),
        None => Span::raw("Unassigned").fg(Color::DarkGray),
    };
    let values = [
        (
            Span::raw(status_label(row.status)).fg(status_color(row.status)),
            Some(Field::Status),
        ),
        (
            Span::raw(priority_name(priority)).fg(priority_color(priority)),
            Some(Field::Priority),
        ),
        (assignee, None),
    ];
    FIELDS
        .iter()
        .zip(values)
        .map(|(label, (value, field))| {
            let mut spans = grid_label(row, label, Color::Gray).to_vec();
            spans.push(value);
            DetailLine::Text(Line::from(spans), field)
        })
        .collect()
}

/// Boxes the description and criteria as stored, an empty one saying `None` in grey so it
/// can still be pointed at and edited.
fn shown_boxes(detail: &TaskDetail, width: u16) -> [Vec<DetailLine<'static>>; 2] {
    let texts = [&detail.description, &detail.acceptance_criteria];
    [0, 1].map(|i| {
        let text = texts[i].as_deref().map(str::trim).unwrap_or_default();
        if text.is_empty() {
            let none = Style::new().fg(BOX_BORDER);
            return boxed(BOX_TITLES[i], vec!["None".into()], width, None, none);
        }
        let rows = TextArea::new(text).layout(box_room(width), 1).rows;
        boxed(BOX_TITLES[i], rows, width, None, Style::new())
    })
}

/// Puts `title` beside the task's ID and its status, priority, and assignee under it, then
/// the description box, the Dependencies section, and the criteria box, a blank line before
/// each, skipping any that is empty. Returns the lines and the index of each box's top border.
fn assemble<'a>(
    detail: &'a TaskDetail,
    width: u16,
    title: Vec<DetailLine<'a>>,
    [description, criteria]: [Vec<DetailLine<'a>>; 2],
) -> (Vec<DetailLine<'a>>, [usize; 2]) {
    let mut lines = tagged(title, Field::Title);
    lines.extend(field_lines(&detail.row, detail.priority, width));
    let mut starts = [0; 2];
    let sections = [
        (Some(0), tagged(description, Field::Description)),
        (None, dependencies_section(detail, width)),
        (Some(1), tagged(criteria, Field::Criteria)),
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

/// Marks the text lines of `lines` as showing `field`.
fn tagged(lines: Vec<DetailLine<'_>>, field: Field) -> Vec<DetailLine<'_>> {
    lines
        .into_iter()
        .map(|line| match line {
            DetailLine::Text(line, _) => DetailLine::Text(line, Some(field)),
            other => other,
        })
        .collect()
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
        DetailLine::Text(
            Line::from(vec![
                border("│ ".into()),
                Span::styled(row, text),
                Span::raw(format!("{} ", " ".repeat(gap))),
                border("│".into()),
            ]),
            None,
        )
    }));
    lines.push(DetailLine::Decoration(Line::from(border(format!(
        "╰{}╯",
        "─".repeat(width.saturating_sub(2))
    )))));
    lines
}

/// Lays out the Dependencies section: what `detail` depends on beside the tasks it blocks,
/// each task a stop for the cursor.
fn dependencies_section(detail: &TaskDetail, width: u16) -> Vec<DetailLine<'_>> {
    dependency_lines(&detail.dependencies, &detail.blocking, width)
        .into_iter()
        .map(|dependency| match dependency {
            DependencyLine::Plain(line) => DetailLine::Dependency(line),
            DependencyLine::Row {
                cells,
                slots,
                widths,
            } => DetailLine::Task {
                cells,
                slots,
                widths,
            },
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
