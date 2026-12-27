//! H.264 for parts of the screen that keep changing.
#[cfg(target_os = "macos")]
#[path = "mac/film.rs"]
mod maker;
#[cfg(target_os = "linux")]
#[path = "film/openh264.rs"]
mod maker;
#[cfg(all(test, target_os = "macos"))]
pub use maker::MADE;
pub use maker::{Film, available};

/// The ways to make video. Only BreezeRDP itself takes HEVC.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    H264,
    Hevc,
}

/// What H.264 can have.
pub fn size(width: usize, height: usize) -> (usize, usize) {
    (width.next_multiple_of(16), height.next_multiple_of(16))
}

/// Most of the line, but the keys and the rest of the desktop need some too.
/// More than 12 bits a second for a pixel can hardly be seen.
fn bits(speed: f64, pixels: usize) -> i32 {
    let most = (pixels as f64 * 12.).clamp(1_000_000., 20_000_000.);
    (speed * 8. * 0.6).clamp(150_000., most) as i32
}
