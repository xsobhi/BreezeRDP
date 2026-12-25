//! Loss of the last half second, and the worst of it lately.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Loss {
    /// When, pieces sent, pieces arrived.
    seen: VecDeque<(Instant, u32, u32)>,
    /// Fades slowly.
    pub worst: f64,
}

impl Loss {
    /// The share lost lately, once there is enough to tell.
    pub fn add(&mut self, now: Instant, sent: u32, got: u32) -> Option<f64> {
        self.seen.push_back((now, sent, got));
        while self.seen.front().is_some_and(|l| now - l.0 > WINDOW) {
            self.seen.pop_front();
        }
        let (sent, got) = (self.seen.iter()).fold((0, 0), |sum, l| (sum.0 + l.1, sum.1 + l.2));
        (sent >= 50).then(|| f64::from(sent.saturating_sub(got)) / f64::from(sent))
    }

    pub fn learn(&mut self, loss: f64) {
        self.worst = loss.max(self.worst * 0.997);
    }
}
