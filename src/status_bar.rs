//! The console's status bar: the top row, kept out of the text area
//! (`Writer::set_scroll_top`), redrawn twice a second by a kernel thread.
//!
//! ```text
//!  rust-os  /bin/sh on tty0                              procs 1   up 00:01:23
//! ```
//!
//! Dark text on the normal text color, like the title bar of `nano`.

use core::fmt::Write as _;

use crate::process::process_manager::PROCESS_MANAGER;
use crate::theme::{BG, TEXT};
use crate::vga_buffer::{LineBuffer, Writer, SCREEN_WIDTH, WRITER};

pub const ROW: usize = 0;

/// Ticks between redraws (~0.5 s).
const REFRESH_TICKS: u64 = 9;

/// Reserve the top row for the bar and draw it.
pub fn install() {
    x86_64::instructions::interrupts::without_interrupts(|| {
        WRITER.lock().set_scroll_top(ROW + 1);
    });
    refresh();
}

/// Draw the bar for this uptime and process count. Pure drawing, so tests
/// can call it.
pub fn draw(w: &mut Writer, uptime_millis: u64, processes: usize) {
    w.fill(ROW, 0, SCREEN_WIDTH, b' ', BG, TEXT);
    w.draw(ROW, 1, b"rust-os  /bin/sh on tty0", BG, TEXT);

    let seconds = uptime_millis / 1000;
    let mut right = LineBuffer::new();
    let _ = write!(
        right,
        "procs {}   up {:02}:{:02}:{:02} ",
        processes,
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let column = SCREEN_WIDTH - right.as_bytes().len();
    w.draw(ROW, column, right.as_bytes(), BG, TEXT);
}

/// Redraw with the current uptime and process count.
pub fn refresh() {
    let processes = PROCESS_MANAGER.lock().live_user_process_count();
    let uptime = crate::debug::uptime_millis();
    x86_64::instructions::interrupts::without_interrupts(|| {
        draw(&mut WRITER.lock(), uptime, processes);
    });
}

/// Kernel thread: keep the bar up to date.
pub extern "C" fn run() -> ! {
    loop {
        refresh();
        crate::scheduler::scheduler::sleep(REFRESH_TICKS);
    }
}
