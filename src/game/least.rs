//! The delay of the line itself: the smallest one seen lately.
use std::time::{Duration, Instant};

/// The smallest value of the last 3 to 6 seconds.
pub struct Least<T>([Option<T>; 2], Instant);

impl<T: Ord + Copy> Least<T> {
    pub fn new(now: Instant) -> Self {
        Self([None; 2], now)
    }

    pub fn add(&mut self, now: Instant, value: T) {
        if now - self.1 > Duration::from_secs(3) {
            *self = Self([None, self.0[0]], now);
        }
        self.0[0] = Some(self.0[0].map_or(value, |v| v.min(value)));
    }

    pub fn get(&self) -> Option<T> {
        self.0.iter().flatten().min().copied()
    }
}
