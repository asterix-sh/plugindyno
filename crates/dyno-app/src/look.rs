//! Asterix Audio's colours and type, from the brand kit: paper and ink, one blue, amber for what is out of its
//! limits (never red).

use gpui::{Hsla, rgb};

pub const PAPER: u32 = 0xf7f4ef;
pub const INK: u32 = 0x141519;
pub const BORDER: u32 = 0xe5e0d7;
pub const QUIET: u32 = 0x66625b;
pub const BLUE: u32 = 0x315de3;
pub const SOFT_BLUE: u32 = 0xa9bcf5;

pub const FONT: &str = "Figtree";

pub fn colour(hex: u32) -> Hsla {
    rgb(hex).into()
}
