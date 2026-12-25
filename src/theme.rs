//! The console's colors.
//!
//! VGA text mode has 16 colors, but the actual RGB values are up to us:
//! [`apply`] writes them into the DAC. [`PALETTE`] is a muted version of
//! the standard 16 colors, so ANSI colors from programs still mean what
//! they say (`ESC[31m` is red), just a little easier on the eyes. The boot
//! screen and the terminal both use it.

use crate::vga_buffer::{self, Color};

pub type Palette = [(u8, u8, u8); 16];

/// Slot comments: the VGA name of the slot.
pub const PALETTE: Palette = [
    (0, 0, 0),       // 0  Black       background
    (70, 110, 170),  // 1  Blue
    (110, 160, 90),  // 2  Green
    (80, 150, 160),  // 3  Cyan
    (190, 80, 70),   // 4  Red
    (150, 100, 160), // 5  Magenta
    (180, 140, 70),  // 6  Brown
    (228, 228, 228), // 7  LightGray   normal text
    (136, 136, 136), // 8  DarkGray    dim text
    (120, 160, 220), // 9  LightBlue
    (150, 200, 120), // 10 LightGreen
    (130, 200, 210), // 11 LightCyan
    (230, 110, 100), // 12 LightRed
    (200, 150, 210), // 13 Pink
    (230, 195, 110), // 14 Yellow
    (255, 255, 255), // 15 White
];

// Roles, used by the boot screen and the status bar.
/// Background.
pub const BG: Color = Color::Black;
/// Normal text.
pub const TEXT: Color = Color::LightGray;
/// Less important text: details, the empty part of the progress bar.
pub const DIM: Color = Color::DarkGray;
/// Titles and highlighted text.
pub const BRIGHT: Color = Color::White;
/// Done, success.
pub const OK: Color = Color::LightGreen;
/// In progress, warnings.
pub const WARN: Color = Color::Yellow;
/// Failures.
pub const ERROR: Color = Color::LightRed;

/// Load [`PALETTE`] into the VGA DAC.
pub fn apply() {
    vga_buffer::set_palette(&PALETTE);
}
