//! [`Picker`] is the checklist the details panel opens over the tasks panel to choose what a
//! task depends on or blocks. `j`/`k` or the arrows move through it, Enter links or unlinks
//! the highlighted task at once, `/` searches by ID or title, Tab switches between the two
//! lists, and Esc closes it. Done and canceled tasks are left out unless already linked, and
//! a task that would close a loop of dependencies shows but cannot be picked.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::Command;
use super::text_area::TextArea;
use super::view::{TaskDetail, TaskRow};
use super::widgets::{MUTED, task_row};

/// Keys the picker shows in its bottom border, and while searching.
const HINT: &str = " j/k: move  Enter: toggle  /: search  Tab: switch  Esc: done ";
const SEARCH_HINT: &str = " Enter: keep  Esc: clear ";
/// Columns the linked bar and its space take before each task.
const MARK_WIDTH: usize = 2;
/// What ends a task that linking would close a loop with.
const LOOP: &str = " ↺";
/// Purple of the linked bar and the highlighted task's trail while picking what a task
/// depends on, and the backgrounds the highlighted task fades through from its left.
const DEPENDS_ON: Color = Color::Indexed(92);
const DEPENDS_ON_FADE: [Color; 5] = [
    Color::Indexed(92),
    Color::Indexed(91),
    Color::Indexed(55),
    Color::Indexed(54),
    Color::Indexed(235),
];
/// Red of the same while picking what a task blocks.
const BLOCKS: Color = Color::Indexed(160);
/// How long a toggled task's bar flashes, and the bright backgrounds it flashes in.
const FLASH: Duration = Duration::from_millis(150);
const DEPENDS_ON_FLASH: Color = Color::Indexed(135);
const BLOCKS_FLASH: Color = Color::Indexed(196);
const BLOCKS_FADE: [Color; 5] = [
    Color::Indexed(160),
    Color::Indexed(124),
    Color::Indexed(88),
    Color::Indexed(52),
    Color::Indexed(235),
];

/// [`Step`] is what a key or click in the picker asks of the board.
pub(super) enum Step {
    /// Keep the picker open.
    Stay,
    /// Close the picker.
    Done,
    /// Make this change and keep the picker open.
    Apply(Command),
}

/// [`Shade`] is how a choice's line is filled behind it.
#[derive(Clone, Copy)]
enum Shade<'a> {
    Plain,
    /// The highlighted choice: fading from the list's color through these backgrounds.
    Fade(&'a [Color]),
    /// The highlighted choice just toggled: one bright background across the line.
    Flash(Color),
}

/// [`Choice`] is a task the picker lists, whether it is linked on the list being edited, and
/// whether linking it would close a loop.
struct Choice<'a> {
    row: &'a TaskRow,
    linked: bool,
    loops: bool,
}

/// [`Picker`] is the open checklist for the task with key `key`.
pub(super) struct Picker {
    key: String,
    label: String,
    /// Whether it edits the tasks this one blocks, rather than those it depends on.
    blocking: bool,
    query: TextArea,
    /// Whether keys type into the query, after `/`.
    searching: bool,
    /// Index of the highlighted task among those matching the query.
    cursor: usize,
    /// Where the tasks were drawn at the last render and the first one shown, which clicks
    /// map onto.
    list: Rect,
    offset: usize,
    /// When the highlighted task was last toggled, while its bar still flashes.
    flash: Option<Instant>,
}

impl Picker {
    /// Opens the checklist for what `detail` depends on, or with `blocking` what it blocks.
    pub fn new(detail: &TaskDetail, blocking: bool) -> Self {
        Self {
            key: detail.row.key.clone(),
            label: detail.row.label.clone(),
            blocking,
            query: TextArea::new(""),
            searching: false,
            cursor: 0,
            list: Rect::default(),
            offset: 0,
            flash: None,
        }
    }

    /// Applies a key: `j`/`k`, the arrows, and `g`/`G` move, Enter toggles the highlighted
    /// task, `/` starts searching, Tab switches lists, and Esc closes. While searching, keys
    /// type into the query, Enter keeps it, and Esc clears it. `rows` are the board's tasks in
    /// display order and `data` their details.
    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Step {
        let last = self.choices(rows, data).len().saturating_sub(1);
        if self.searching {
            match key.code {
                KeyCode::Enter => self.searching = false,
                KeyCode::Esc => {
                    self.searching = false;
                    self.query = TextArea::new("");
                    self.cursor = 0;
                }
                KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
                KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
                _ => {
                    if self.query.handle_key(key) {
                        self.cursor = 0;
                    }
                }
            }
            return Step::Stay;
        }
        match key.code {
            KeyCode::Esc => return Step::Done,
            KeyCode::Enter => return self.toggle(rows, data),
            KeyCode::Tab | KeyCode::BackTab => self.blocking = !self.blocking,
            KeyCode::Char('/') => self.searching = true,
            KeyCode::Char('k') | KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('j') | KeyCode::Down => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = last,
            _ => {}
        }
        Step::Stay
    }

    /// Toggles the task drawn at `position`, if any.
    pub fn click(
        &mut self,
        position: Position,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Step {
        if !self.list.contains(position) {
            return Step::Stay;
        }
        let index = self.offset + usize::from(position.y - self.list.y);
        if index >= self.choices(rows, data).len() {
            return Step::Stay;
        }
        self.cursor = index;
        self.toggle(rows, data)
    }

    /// Returns when the picker next needs drawing on its own, as when a flash ends.
    pub fn redraw_at(&self) -> Option<Instant> {
        self.flash.map(|started| started + FLASH)
    }

    /// Returns the change linking or unlinking the highlighted task, flashing its bar, unless
    /// it would close a loop.
    fn toggle(&mut self, rows: &[&TaskRow], data: &HashMap<String, TaskDetail>) -> Step {
        let choices = self.choices(rows, data);
        let Some(choice) = choices.get(self.cursor).filter(|c| !c.loops) else {
            return Step::Stay;
        };
        let picked = choice.row.key.clone();
        let (key, depends_on) = if self.blocking {
            (picked, self.key.clone())
        } else {
            (self.key.clone(), picked)
        };
        let linked = choice.linked;
        self.flash = Some(Instant::now());
        Step::Apply(if linked {
            Command::Unlink { key, depends_on }
        } else {
            Command::Link { key, depends_on }
        })
    }

    /// Returns the tasks matching the query, in `rows` order, leaving out the task itself and
    /// done or canceled tasks not already linked.
    fn choices<'a>(
        &self,
        rows: &[&'a TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) -> Vec<Choice<'a>> {
        let query = self.query.text().trim().to_lowercase();
        let linked: HashSet<&str> = data
            .get(&self.key)
            .map(|detail| {
                let side = if self.blocking {
                    &detail.blocking
                } else {
                    &detail.dependencies
                };
                side.iter().map(|row| row.key.as_str()).collect()
            })
            .unwrap_or_default();
        let loops = loops(&self.key, self.blocking, data);
        rows.iter()
            .filter(|row| row.key != self.key)
            .filter(|row| !row.status.is_closed() || linked.contains(row.key.as_str()))
            .filter(|row| {
                row.label.to_lowercase().contains(&query)
                    || row.title.to_lowercase().contains(&query)
            })
            .map(|&row| Choice {
                row,
                linked: linked.contains(row.key.as_str()),
                loops: loops.contains(&row.key),
            })
            .collect()
    }

    /// Draws the picker over `area`, the tasks panel, keeping the highlighted task in view.
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        rows: &[&TaskRow],
        data: &HashMap<String, TaskDetail>,
    ) {
        let choices = self.choices(rows, data);
        self.cursor = self.cursor.min(choices.len().saturating_sub(1));
        let (relation, color, fade, bright) = if self.blocking {
            ("blocks", BLOCKS, &BLOCKS_FADE, BLOCKS_FLASH)
        } else {
            ("depends on", DEPENDS_ON, &DEPENDS_ON_FADE, DEPENDS_ON_FLASH)
        };
        // A flash that has run its course ends here, so `redraw_at` stops asking for frames.
        if self.flash.is_some_and(|started| started.elapsed() >= FLASH) {
            self.flash = None;
        }
        let hint = if self.searching { SEARCH_HINT } else { HINT };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(color))
            .padding(Padding::horizontal(1))
            .title(Line::from(format!(" {} {relation}… ", self.label)).fg(color).bold())
            .title_bottom(Line::from(hint).fg(MUTED));
        let body = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        if body.height < 2 {
            return;
        }
        let room = usize::from(body.width);
        // The query takes the first row while searching or filtering.
        let query_rows = u16::from(self.searching || !self.query.text().is_empty());
        if query_rows == 1 {
            let query = self.query.layout(room.saturating_sub(1), 1);
            frame.render_widget(
                Paragraph::new(format!("/{}", query.rows.concat())),
                Rect { height: 1, ..body },
            );
            if self.searching {
                frame.set_cursor_position(Position::new(
                    body.x + (1 + query.cursor.1).min(room.saturating_sub(1)) as u16,
                    body.y,
                ));
            }
        }

        self.list = Rect {
            y: body.y + query_rows,
            height: body.height - query_rows,
            ..body
        };
        let page = usize::from(self.list.height);
        self.offset = self
            .offset
            .clamp((self.cursor + 1).saturating_sub(page), self.cursor);
        let lines: Vec<Line> = if choices.is_empty() {
            vec![Line::from("No tasks match").fg(MUTED)]
        } else {
            choices
                .iter()
                .enumerate()
                .skip(self.offset)
                .take(page)
                .map(|(i, choice)| {
                    let shade = match (i == self.cursor, self.flash) {
                        (false, _) => Shade::Plain,
                        (true, Some(_)) => Shade::Flash(bright),
                        (true, None) => Shade::Fade(fade),
                    };
                    choice_line(choice, room, color, shade)
                })
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), self.list);
    }
}

/// Draws a choice `width` columns wide: a bar in the list's `color` when linked, then the
/// task as the tasks panel draws it, or dimmed and struck through with `↺` when linking it
/// would close a loop. The highlighted choice fades from the list's color behind its text into
/// a dotted trail, or into a grey one when it cannot be picked, and flashes bright across the
/// line just after it is toggled.
fn choice_line(choice: &Choice, width: usize, color: Color, shade: Shade) -> Line<'static> {
    let looping = choice.loops && !choice.linked;
    let mark = if choice.linked {
        Span::raw("▌ ").fg(color)
    } else {
        Span::raw("  ")
    };
    let suffix = if looping { LOOP.width() } else { 0 };
    let room = width.saturating_sub(MARK_WIDTH + suffix) as u16;
    let mut row = task_row(choice.row, room, 0).spans;
    if choice.linked {
        // The row starts with its indent, then the ID.
        if let Some(id) = row.get_mut(1) {
            id.style = id.style.bold();
        }
    }
    if looping {
        let struck = Style::new().fg(MUTED).add_modifier(Modifier::DIM | Modifier::CROSSED_OUT);
        for span in &mut row {
            span.style = struck;
        }
    }
    let mut spans = vec![mark];
    spans.extend(row);
    if looping {
        spans.push(Span::raw(LOOP).fg(MUTED));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    let rest = width.saturating_sub(used);
    match shade {
        Shade::Plain => spans.push(Span::raw(" ".repeat(rest))),
        Shade::Flash(bright) => {
            spans.push(Span::raw(" ".repeat(rest)));
            for span in &mut spans {
                span.style = span.style.bg(bright);
            }
        }
        Shade::Fade(_) if looping => spans.push(trail(rest, MUTED)),
        Shade::Fade(fade) => {
            spans = faded(spans, fade, used);
            spans.push(trail(rest, color));
        }
    }
    Line::from(spans)
}

/// Splits `spans` into one span per character, their backgrounds stepping through `fade`
/// across `width` columns.
fn faded(spans: Vec<Span<'static>>, fade: &[Color], width: usize) -> Vec<Span<'static>> {
    let mut cells = Vec::new();
    let mut column = 0;
    for span in spans {
        for c in span.content.chars() {
            let step = (column * fade.len() / width.max(1)).min(fade.len() - 1);
            cells.push(Span::styled(c.to_string(), span.style.bg(fade[step])));
            column += c.width().unwrap_or(0);
        }
    }
    cells
}

/// Draws `width` columns of dots in `color`, dense at the left and thinning out to the right.
fn trail(width: usize, color: Color) -> Span<'static> {
    let dots: String = (0..width)
        .map(|i| match i * 3 / width.max(1) {
            0 => '░',
            1 if i % 2 == 0 => '·',
            2 if i % 3 == 0 => '·',
            _ => ' ',
        })
        .collect();
    Span::raw(dots).fg(color)
}

/// Returns the keys of the tasks that linking to the task with key `key` would close a loop
/// with: for what it depends on, the tasks that already depend on it, however indirectly;
/// for what it blocks, the tasks it already depends on.
fn loops(key: &str, blocking: bool, data: &HashMap<String, TaskDetail>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut stack = vec![key.to_owned()];
    while let Some(next) = stack.pop() {
        let Some(detail) = data.get(&next) else {
            continue;
        };
        let onward = if blocking {
            &detail.dependencies
        } else {
            &detail.blocking
        };
        for row in onward {
            if seen.insert(row.key.clone()) {
                stack.push(row.key.clone());
            }
        }
    }
    seen
}
