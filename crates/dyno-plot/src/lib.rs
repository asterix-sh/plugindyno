//! What a picture shows, apart from how it is drawn: the window draws it with GPUI, and the command line's files
//! will draw the same model, so the two cannot drift apart.

mod scale;
mod thin;

pub use scale::{Scale, Tick};
pub use thin::{Column, thin};
