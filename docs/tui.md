# Ratatui design findings for Peg

## Rendering and navigation

bottom's table computes the first and last visible row before converting data to cells. It keeps the selected index in the full dataset and passes a page-relative index to Ratatui. In Peg, each task and section header occupies one line. Counting the heights of the seven workflow sections locates a row even at the bottom of a large board. Both panels use `render_rows` to reveal the selection and fill the page after a resize or reload. Related tasks retain their keys for navigation and acquire display spans when visible. [bottom table drawing](https://github.com/ClementTsang/bottom/blob/main/src/canvas/components/data_table/draw.rs#L201-L233)

bottom also shortens a table title when the scroll position would crowd it. Apply that same choice of priority to Peg's rows. The task ID and title identify the work. The assignee or prerequisite cue gets its own column when at least twelve columns remain for the title. Focus belongs to a panel border and selection belongs to a row background, so a user reading the details can still see which task they opened. [bottom table titles and selection styles](https://github.com/ClementTsang/bottom/blob/main/src/canvas/components/data_table/draw.rs#L69-L128)

## Events and extension

GitUI gives input, refresh notifications, and spinner updates distinct paths through its event loop. Peg has a simpler source of changes. Its one-second deadline checks SQLite even while keys are queued. A reload that returns fresh data, a change in the visible error, and a terminal resize each warrant a draw. An idle poll returning the same data can go straight back to waiting. [GitUI event loop](https://github.com/gitui-org/gitui/blob/master/src/gitui.rs#L79-L135)

Ratatui's consuming setters work well for independent options such as a border, padding, or title. Peg's `panel` helper returns an ordinary `Block`, so the details editor can add a bottom hint using the existing widget API. Named constructors such as `Prompt::confirm` suit interactions whose appearance and accepted keys must agree. For a new task operation, `Board` emits a typed `Command` and `Source` applies it. A screen test can exercise that operation without a database. [Ratatui builder pattern](https://ratatui.rs/concepts/builder-lite-pattern/)

## Where a new behavior belongs

Follow a status change from keypress to commit. Each step owns a different decision.

| Decision | Owner | Example |
| --- | --- | --- |
| What did the user choose? | `Prompt` | Each menu entry pairs a shortcut and label with a typed answer. The answer carries the task key from when the prompt opened. |
| What should happen given the current board? | `Board` | When the answer arrives, the board checks the latest row and asks before a move that would end a lease. Confirmation yields the pending `Command`. |
| Which effect runs? | `tui::run` | The runtime dispatches writes to `Source` and handles operations that take over the terminal, including the external editor. |
| How does a successful write reach the screen? | `cli::board::Database` | The adapter invalidates its loaded version after a successful write. A create or move also returns the key for the board to select after the reload. |

Use an enum when each interaction needs different data. A title prompt owns editable text and a target section. A question owns its displayed options and accepted answers. Both use the same modal drawing code. Ratatui's update-and-message pattern provides the same separation between interpreting input and acting on the resulting message. [Rust enums with associated data](https://doc.rust-lang.org/book/ch06-01-defining-an-enum.html) · [Ratatui application architecture](https://ratatui.rs/concepts/application-patterns/the-elm-architecture/)

Put rules that must hold across callers at the write boundary. For example, the board can display a draft during a reload. `TaskService::replace_text` compares the original text and writes the edit in one transaction, so another writer's intervening change is detected at save time. The board's prompt tests can then concentrate on what Enter, Esc, and confirmation do. [Task service](../src/service/task.rs) · [Board tests](../tests/peg/tui.rs)

## Verification

Keep rustdoc focused on observable behavior. For a scrolling helper, the caller needs to know which rows it formats, how it follows selection, and what happens when the viewport grows. A module summary can point to the type that owns the interaction. [Peg commenting conventions](commenting.md) · [Rustdoc guide](https://doc.rust-lang.org/rustdoc/how-to-write-documentation.html)

The ignored `board_navigation_and_draw` benchmark alternates between the final two tasks and draws the full board 100 times on a 100×24 `TestBackend`. It times input handling, widget construction, and in-memory drawing. Database loading and physical terminal output fall outside the measurement.

| Tasks | Before, one run | After, median of five runs |
| ---: | ---: | ---: |
| 100 | 0.133 ms | 0.148 ms |
| 10,000 | 6.996 ms | 0.152 ms |

Run the same measurement locally with `cargo test --locked --release board_navigation_and_draw -- --ignored --nocapture`. Long descriptions still wrap in full, so editing a very large description is a separate workload.
