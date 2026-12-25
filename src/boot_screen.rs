//! The boot screen: a plain boot log with a progress bar.
//!
//! ```text
//!   rust-os 0.1.0
//!   x86_64 kernel written in Rust
//!   ────────────────────────────────────────────────────────────────────────────
//!
//!   [ ok ] CPU tables          GDT, TSS with fault stacks, IDT
//!   [ ok ] Interrupts          8259 PIC: timer and keyboard IRQs
//!   ...
//!   [ -- ] Programs            working...                (a step in progress)
//!
//!   Booting           ████████████████████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░  42%
//! ```
//!
//! Boot is split across two kernel threads (see `src/main.rs`): one does
//! the slow loading (mounting the disk, installing programs) and reports
//! it, the other runs [`play`], which keeps the screen moving meanwhile.
//!
//! - [`begin`] loads the palette and draws the static parts.
//! - [`step`] adds a finished step (the fast ones in early boot);
//!   [`start_step`] adds a running one, and [`finish_step`] or
//!   [`fail_step`] completes it. [`loading_done`] says everything is loaded.
//! - [`play`] redraws every tick: the running step's dots and the bar,
//!   which follows the steps' progress. It returns once loading is done.
//! - [`finish`] clears the screen.
//!
//! Everything is drawn at fixed cells with [`Writer::draw`] (raw CP437), so
//! nothing scrolls. [`step`] works before the heap exists. Only
//! `src/main.rs` uses this; test kernels boot silently.

use core::fmt::{self, Write as _};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::sync::IrqSafeMutex;

use crate::theme::{self, BG, BRIGHT, DIM, ERROR, OK, TEXT, WARN};
use crate::vga_buffer::{Color, LineBuffer, Writer, SCREEN_HEIGHT, SCREEN_WIDTH, WRITER};

// Layout.
const LEFT: usize = 2;
const TITLE_ROW: usize = 1;
const SUBTITLE_ROW: usize = 2;
const RULE_ROW: usize = 3;
const STEPS_ROW: usize = 5;
/// Room for step lines; more are dropped (the kernel log still has them).
const STEP_LINES: usize = 14;
const BAR_ROW: usize = 22;

const MARK_COLUMN: usize = LEFT;
const NAME_COLUMN: usize = LEFT + 7;
const DETAIL_COLUMN: usize = NAME_COLUMN + 20;
const DETAIL_WIDTH: usize = SCREEN_WIDTH - DETAIL_COLUMN - 2;

const BAR_COLUMN: usize = LEFT + 18;
/// The bar, then a space and "100%", up to two columns from the edge.
const BAR_WIDTH: usize = SCREEN_WIDTH - BAR_COLUMN - 2 - 5;

/// Ticks the finished screen stays up before the shell starts.
const HOLD_TICKS: u64 = 8;

// CP437 characters.
const FULL: u8 = 0xdb; // █
const LIGHT: u8 = 0xb0; // ░
const RULE: u8 = 0xc4; // ─

/// What a step line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepState {
    /// Finished: `[ ok ]` and its detail.
    Done,
    /// In progress: `[ -- ]` and "working...".
    Running,
    /// Failed: `[fail]` and the error.
    Failed,
}

struct StepLine {
    name: LineBuffer,
    detail: LineBuffer,
    state: StepState,
}

/// The step lines and the progress they add up to. Static, because
/// [`step`] runs before the heap exists.
///
/// An `IrqSafeMutex`, not a spin lock: the loader thread updates it while
/// the animation thread draws it with interrupts off (inside the VGA
/// writer's lock). If the loader could be preempted while holding a plain
/// spin lock, the animation thread would spin on it forever.
struct StepLog {
    lines: [StepLine; STEP_LINES],
    count: usize,
    /// The bar measures work, not lines: each step has a weight (fast
    /// steps 1, slow ones more, see [`start_step`]). `total` is the sum of
    /// all weights expected ([`begin`]), `done` of the finished ones.
    total: usize,
    done: usize,
    /// The running step's weight, and the tick it started at (the bar
    /// creeps through its share meanwhile).
    running_weight: usize,
    running_since: u64,
}

static STEPS: IrqSafeMutex<StepLog> = IrqSafeMutex::new(StepLog {
    lines: [const {
        StepLine {
            name: LineBuffer::new(),
            detail: LineBuffer::new(),
            state: StepState::Done,
        }
    }; STEP_LINES],
    count: 0,
    total: 1,
    done: 0,
    running_weight: 0,
    running_since: 0,
});

/// Set by [`loading_done`]: everything is loaded, the bar may reach 100%.
static LOADED: AtomicBool = AtomicBool::new(false);

/// While a step runs, the bar creeps through a tenth of its weight every
/// this many ticks, up to nine tenths, so a slow step doesn't look stuck.
const CREEP_TICKS: u64 = 3;

fn with_writer<R>(f: impl FnOnce(&mut Writer) -> R) -> R {
    x86_64::instructions::interrupts::without_interrupts(|| f(&mut WRITER.lock()))
}

/// What the boot screen last wrote to each cell (`encode`d), so a frame
/// only writes the cells that changed. Under emulation every write to VGA
/// memory is expensive, and the redraw on every tick would take CPU time
/// away from the disk work it runs beside. `UNKNOWN` forces a write (after
/// `begin` cleared the screen).
static SHOWN: IrqSafeMutex<[[u32; SCREEN_WIDTH]; SCREEN_HEIGHT]> =
    IrqSafeMutex::new([[UNKNOWN; SCREEN_WIDTH]; SCREEN_HEIGHT]);
const UNKNOWN: u32 = u32::MAX;

fn encode(byte: u8, fg: Color) -> u32 {
    byte as u32 | (fg as u32) << 8
}

/// Draw `bytes` from a cell on, skipping cells that already show the same.
fn text(w: &mut Writer, row: usize, column: usize, bytes: &[u8], fg: Color) {
    let mut shown = SHOWN.lock();
    for (i, &byte) in bytes.iter().enumerate() {
        let col = column + i;
        if col >= SCREEN_WIDTH {
            break;
        }
        let cell = encode(byte, fg);
        if shown[row][col] != cell {
            shown[row][col] = cell;
            w.draw(row, col, &[byte], fg, BG);
        }
    }
}

/// One screen row being composed in memory, then written with `text` (so
/// cells that didn't change aren't touched).
struct RowBuffer {
    cells: [(u8, Color); SCREEN_WIDTH],
}

impl RowBuffer {
    fn blank() -> Self {
        RowBuffer {
            cells: [(b' ', TEXT); SCREEN_WIDTH],
        }
    }

    fn text(&mut self, column: usize, text: &[u8], fg: Color) {
        for (i, &byte) in text.iter().enumerate() {
            if let Some(cell) = self.cells.get_mut(column + i) {
                *cell = (byte, fg);
            }
        }
    }

    fn flush(&self, w: &mut Writer, row: usize) {
        for (column, &(byte, fg)) in self.cells.iter().enumerate() {
            text(w, row, column, &[byte], fg);
        }
    }
}

/// Draw the step lines. `phase` (ticks) animates a running step's dots.
fn draw_steps(w: &mut Writer, log: &StepLog, phase: usize) {
    for (i, line) in log.lines.iter().enumerate().take(log.count) {
        let detail = &line.detail.as_bytes()[..line.detail.as_bytes().len().min(DETAIL_WIDTH)];
        let mut row = RowBuffer::blank();
        row.text(MARK_COLUMN, b"[    ]", TEXT);
        row.text(NAME_COLUMN, line.name.as_bytes(), TEXT);
        match line.state {
            StepState::Done => {
                row.text(MARK_COLUMN + 2, b"ok", OK);
                row.text(DETAIL_COLUMN, detail, DIM);
            }
            StepState::Running => {
                row.text(MARK_COLUMN + 2, b"--", WARN);
                let dots = &b"..."[..(phase / 4) % 4];
                row.text(DETAIL_COLUMN, b"working", DIM);
                row.text(DETAIL_COLUMN + 7, dots, DIM);
            }
            StepState::Failed => {
                row.text(MARK_COLUMN + 1, b"fail", ERROR);
                row.text(DETAIL_COLUMN, detail, ERROR);
            }
        }
        row.flush(w, STEPS_ROW + i);
    }
}

/// Load the palette, clear the screen, hide the cursor, and draw the
/// static parts: the title and the empty bar. `total_weight` is the sum of
/// the weights of all steps that will be reported (1 for each [`step`],
/// plus each [`start_step`]'s); it scales the progress bar.
pub fn begin(total_weight: usize) {
    theme::apply();
    {
        let mut log = STEPS.lock();
        log.count = 0;
        log.done = 0;
        log.total = total_weight.max(1);
    }
    LOADED.store(false, Ordering::SeqCst);
    with_writer(|w| {
        w.reset();
        w.set_cursor_visible(false);
        // The screen was just written behind SHOWN's back.
        *SHOWN.lock() = [[UNKNOWN; SCREEN_WIDTH]; SCREEN_HEIGHT];
        draw_title(w);
    });
    draw_frame(&Frame {
        phase: 0,
        percent: 0,
        ready: false,
    });
}

/// "rust-os 0.1.0", a line about it, and a rule under both.
fn draw_title(w: &mut Writer) {
    let mut title = LineBuffer::new();
    let _ = write!(title, "rust-os {}", env!("CARGO_PKG_VERSION"));
    text(w, TITLE_ROW, LEFT, title.as_bytes(), BRIGHT);
    text(w, SUBTITLE_ROW, LEFT, b"x86_64 kernel written in Rust", DIM);
    for column in LEFT..SCREEN_WIDTH - LEFT {
        text(w, RULE_ROW, column, &[RULE], DIM);
    }
}

/// Add a line. Once all rows are used, lines are dropped (the kernel log
/// still has them).
fn push_line(log: &mut StepLog, name: &str, detail: fmt::Arguments, state: StepState) {
    if log.count >= STEP_LINES {
        return;
    }
    let line = &mut log.lines[log.count];
    line.name = LineBuffer::new();
    line.detail = LineBuffer::new();
    let _ = line.name.write_str(name);
    let _ = line.detail.write_fmt(detail);
    line.state = state;
    log.count += 1;
}

/// The running step's line, if the last line is one.
fn running_line(log: &mut StepLog) -> Option<&mut StepLine> {
    let last = log.count.checked_sub(1)?;
    let line = &mut log.lines[last];
    (line.state == StepState::Running).then_some(line)
}

/// Redraw the step lines now (the animation thread also does every frame).
fn redraw_steps(log: &StepLog) {
    let phase = crate::debug::uptime_ticks() as usize;
    with_writer(|w| draw_steps(w, log, phase));
}

/// Report a step that has already finished (the fast ones, during early
/// boot): a new line, and an info log message.
pub fn step(name: &str, detail: fmt::Arguments) {
    crate::log_info!("{}: {}", name, detail);
    let mut log = STEPS.lock();
    push_line(&mut log, name, detail, StepState::Done);
    log.done += 1;
    redraw_steps(&log);
}

/// Start a slow step: a new line marked as running, until [`finish_step`]
/// (or [`fail_step`]). `weight` is its share of the progress bar, relative
/// to the fast steps' 1 (roughly: how much longer it takes).
pub fn start_step(name: &str, weight: usize) {
    crate::log_info!("{}: started", name);
    let mut log = STEPS.lock();
    push_line(&mut log, name, format_args!(""), StepState::Running);
    log.running_weight = weight;
    log.running_since = crate::debug::uptime_ticks();
    redraw_steps(&log);
}

/// Finish the running step with its detail text.
pub fn finish_step(detail: fmt::Arguments) {
    let mut log = STEPS.lock();
    let ticks = crate::debug::uptime_ticks().wrapping_sub(log.running_since);
    if let Some(line) = running_line(&mut log) {
        crate::log_info!(
            "{}: {} ({} ms)",
            core::str::from_utf8(line.name.as_bytes()).unwrap_or("?"),
            detail,
            ticks * 55
        );
        line.detail = LineBuffer::new();
        let _ = line.detail.write_fmt(detail);
        line.state = StepState::Done;
    }
    log.done += log.running_weight;
    log.running_weight = 0;
    redraw_steps(&log);
}

/// Mark the running step as failed, with the error. The caller then panics
/// (or carries on without it).
pub fn fail_step(error: fmt::Arguments) {
    crate::log_error!("boot step failed: {}", error);
    let mut log = STEPS.lock();
    if let Some(line) = running_line(&mut log) {
        line.detail = LineBuffer::new();
        let _ = line.detail.write_fmt(error);
        line.state = StepState::Failed;
    }
    redraw_steps(&log);
}

/// Everything is loaded: the bar may fill up, and [`play`] can finish.
pub fn loading_done() {
    LOADED.store(true, Ordering::SeqCst);
}

/// Where the bar is heading, in percent: the finished steps' share, plus a
/// creep for the running one; 100 only once [`loading_done`].
fn progress_target(log: &StepLog, now: u64) -> usize {
    if LOADED.load(Ordering::SeqCst) {
        return 100;
    }
    let mut tenths = log.done * 10;
    if log.count > 0 && log.lines[log.count - 1].state == StepState::Running {
        let creep = (now.wrapping_sub(log.running_since) / CREEP_TICKS).min(9) as usize;
        tenths += creep * log.running_weight;
    }
    (tenths * 100 / (log.total * 10)).min(99)
}

/// One frame of the screen.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// Ticks since the screen came up: animates a running step's dots.
    pub phase: usize,
    /// The bar, 0–100.
    pub percent: usize,
    /// Loading is done: the label says the shell is starting.
    pub ready: bool,
}

/// Draw one frame: the step lines and the bar. Pure drawing, no waiting,
/// so tests can call it.
pub fn draw_frame(frame: &Frame) {
    with_writer(|w| {
        draw_bar(w, frame);
        draw_steps(w, &STEPS.lock(), frame.phase);
    });
}

/// The bottom line: a label, the bar, and the percentage.
fn draw_bar(w: &mut Writer, frame: &Frame) {
    let percent = frame.percent.min(100);
    let filled = BAR_WIDTH * percent / 100;

    let mut row = RowBuffer::blank();
    if frame.ready {
        row.text(LEFT, b"Starting /bin/sh", TEXT);
    } else {
        row.text(LEFT, b"Booting", TEXT);
    }
    for i in 0..BAR_WIDTH {
        if i < filled {
            row.text(BAR_COLUMN + i, &[FULL], TEXT);
        } else {
            row.text(BAR_COLUMN + i, &[LIGHT], DIM);
        }
    }
    let mut label = LineBuffer::new();
    let _ = write!(label, "{:3}%", percent);
    row.text(BAR_COLUMN + BAR_WIDTH + 1, label.as_bytes(), TEXT);
    row.flush(w, BAR_ROW);
}

/// Redraw every tick until loading is done, then hold the final picture
/// briefly. Runs in its own kernel thread (with interrupts on) while
/// another thread does the loading and reports steps.
///
/// The bar eases towards [`progress_target`] and never goes back. It ends
/// when loading is done and the bar is full.
pub fn play() {
    use crate::scheduler::scheduler::sleep;
    let start = crate::debug::uptime_ticks();
    let mut percent = 0usize;
    loop {
        let now = crate::debug::uptime_ticks();
        let target = progress_target(&STEPS.lock(), now);
        if percent < target {
            // An eighth of the way each frame (~18 frames a second), at
            // least one percent.
            percent += (target - percent + 7) / 8;
        }
        let ready = LOADED.load(Ordering::SeqCst) && percent >= 100;
        draw_frame(&Frame {
            phase: now.wrapping_sub(start) as usize,
            percent,
            ready,
        });
        if ready {
            break;
        }
        sleep(1);
    }
    sleep(HOLD_TICKS);
}

/// Clear the boot screen: an empty console with the cursor at the top.
pub fn finish() {
    with_writer(|w| w.reset());
}
