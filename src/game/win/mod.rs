//! Pictures on Windows: taken, encoded, decoded and shown by the graphics card.
//! Without one, Windows does the same steps on the processor.
mod about;
mod check;
mod convert;
mod decode;
mod encode;
mod events;
mod film;
mod gpu;
mod kinds;
mod list;
mod media;
mod nv12;
mod painted;
mod pane;
mod pattern;
mod play;
mod screen;
mod seen;
mod settings;
mod show;
mod stand;
#[cfg(test)]
pub mod tests;
mod visit;
mod window;

pub use check::check;
pub use film::camera;
pub use pane::{Game, Pane};
pub use show::Label;
pub use visit::Visit;
