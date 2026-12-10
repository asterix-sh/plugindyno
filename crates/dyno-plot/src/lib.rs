//! What a picture shows, apart from how it is drawn: the window draws it with GPUI, and the command line's files
//! will draw the same model, so the two cannot drift apart.

mod figure;
mod scale;
mod svg;
mod thin;

pub use figure::{Axis, AxisKind, Figure, Heat, LimitLine, Mark, Role, Trace};
pub use scale::{Scale, Tick};
pub use svg::to_svg;
pub use thin::{Column, thin};
