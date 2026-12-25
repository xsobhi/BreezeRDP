//! Pieces that wait for their time on the line.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Pieces that may leave at once after a pause.
const BURST: u32 = 10;

/// A piece of a picture, and whether it is sent again.
type Waiting = (u32, usize, bool);

pub struct Queue {
    waiting: VecDeque<Waiting>,
    due: Instant,
}

impl Queue {
    pub fn new(now: Instant) -> Self {
        Self {
            waiting: VecDeque::new(),
            due: now,
        }
    }

    pub fn add(&mut self, picture: u32, count: usize) {
        self.waiting.extend((0..count).map(|i| (picture, i, false)));
    }

    /// Asked for again: before everything else.
    pub fn again(&mut self, picture: u32, index: usize) {
        self.waiting.push_front((picture, index, true));
    }

    pub fn clear(&mut self) {
        self.waiting.clear();
    }

    pub fn is_long(&self) -> bool {
        self.waiting.len() > 2 * BURST as usize
    }

    pub fn wake(&self) -> Option<Instant> {
        (!self.waiting.is_empty()).then_some(self.due)
    }

    pub fn next(&mut self, now: Instant) -> Option<Waiting> {
        (self.due <= now).then(|| self.waiting.pop_front())?
    }

    /// A picture begins. After a pause its first pieces go at once.
    pub fn begin(&mut self, now: Instant, step: Duration) {
        self.due = self.due.max(now - step * BURST);
    }

    /// One piece left; the next may follow after `step`.
    pub fn left(&mut self, step: Duration) {
        self.due += step;
    }
}
