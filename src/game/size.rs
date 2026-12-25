//! Which picture size suits the bits.
use std::time::{Duration, Instant};

/// Video bits per pixel below which a smaller picture looks better.
const PER_PIXEL: f64 = 0.05;
/// This much more than needed, for this long, before the picture grows again.
const ROOMY: f64 = 1.3;
const CALM: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

pub struct Steps {
    /// Full, two thirds, half, and half at half the rate.
    all: [Size; 4],
    now: usize,
    roomy: Option<Instant>,
}

impl Steps {
    pub fn new(full: Size) -> Self {
        let at = |part: u32, of: u32, fps| Size {
            width: (full.width * part / of) & !1,
            height: (full.height * part / of) & !1,
            fps,
        };
        let fps = full.fps;
        Self {
            all: [full, at(2, 3, fps), at(1, 2, fps), at(1, 2, fps / 2)],
            now: 0,
            roomy: None,
        }
    }

    pub fn now(&self) -> Size {
        self.all[self.now]
    }

    /// The largest size that `video` bits per second are enough for.
    fn fitting(&self, video: f64) -> usize {
        let enough =
            |s: &Size| video >= f64::from(s.width * s.height) * f64::from(s.fps) * PER_PIXEL;
        self.all.iter().position(enough).unwrap_or(3)
    }

    /// Down at once, up only after a calm while: each step costs a key picture.
    pub fn follow(&mut self, now: Instant, video: u32) {
        let smaller = self.fitting(video.into());
        let larger = self.fitting(f64::from(video) / ROOMY);
        if smaller > self.now {
            self.now = smaller;
        } else if larger < self.now {
            if now - *self.roomy.get_or_insert(now) <= CALM {
                return;
            }
            self.now = larger;
        }
        self.roomy = None;
    }
}
