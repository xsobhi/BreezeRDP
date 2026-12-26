//! Pictures on Windows: taken, encoded, decoded and shown by the graphics card.
//! Without one, Windows does the same steps on the processor.
mod about;
mod audio;
mod check;
mod convert;
mod decode;
mod desk;
mod encode;
mod encoders;
mod events;
mod film;
mod game;
mod gpu;
mod inject;
mod kinds;
mod list;
mod listen;
mod media;
mod mouse;
mod nv12;
mod pads;
mod painted;
mod pane;
mod pattern;
mod play;
mod plugs;
mod screen;
mod seen;
mod settings;
mod show;
mod speak;
mod stand;
#[cfg(test)]
pub mod tests;
mod visit;
mod window;

pub use check::check;
pub use film::camera;
pub use game::Game;
pub use mouse::moved;
pub use pane::Pane;
pub use show::Label;
pub use visit::Visit;
