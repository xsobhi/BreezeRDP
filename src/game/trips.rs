//! How the last pictures came over the line, and the speed that shows.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How a picture made the trip.
pub struct Trip {
    pub picture: u32,
    /// Viewer's clock at the first piece minus ours when it left. Only differences count.
    pub delay: u32,
    /// Viewer's clock at the last piece.
    pub end: u32,
    /// Bytes on the line that arrived together with the first piece.
    pub at_once: usize,
    /// Bytes that arrived after that, and how long it took here and there.
    pub bytes: usize,
    pub sending: Duration,
    pub arriving: Duration,
}

struct Seen {
    picture: u32,
    at: Instant,
    end: u32,
    bits: f64,
    /// How long the line worked on it.
    seconds: f64,
    /// It arrived more slowly than it left.
    limited: bool,
}

#[derive(Default)]
pub struct Trips(VecDeque<Seen>);

impl Trips {
    /// `queue`: how much later than possible the first piece came, in microseconds.
    pub fn add(&mut self, now: Instant, trip: &Trip, queue: i32) {
        // Reports about a picture that is still arriving count once, the last one.
        if self.0.back().is_some_and(|t| t.picture == trip.picture) {
            self.0.pop_back();
        }
        let first = trip.end.wrapping_sub(trip.arriving.as_micros() as u32);
        let gap = |t: &Seen| first.wrapping_sub(t.end) as i32;
        let waited = self.0.back().map_or(queue, gap).min(queue).max(0);
        // The line's work on this picture, seen two ways: what followed the first
        // moment, or everything since the earliest moment it could have begun. The
        // first is too fast when the viewer woke up late, the second when little waited.
        let bits = |bytes: usize| bytes as f64 * 8.;
        let arriving = trip.arriving.as_secs_f64();
        let later = (bits(trip.bytes), arriving.max(50e-6));
        let all = arriving + f64::from(waited) / 1e6;
        let all = (bits(trip.at_once + trip.bytes), all.max(1e-3));
        let slower = trip.bytes > 0 && later.0 / later.1 < all.0 / all.1;
        let (bits, seconds) = if slower { later } else { all };
        if all.0 < 16_000. {
            return; // Too little to tell anything.
        }
        self.0.push_back(Seen {
            picture: trip.picture,
            at: now,
            end: trip.end,
            bits,
            seconds,
            limited: trip.arriving > trip.sending.mul_f64(1.25) + Duration::from_millis(1),
        });
        if self.0.len() > 15 {
            self.0.pop_front();
        }
    }

    /// The line's speed over the last 15 pictures, in bit/s. Together, because a
    /// program that wakes up late sees single ones arrive too fast or too slowly.
    pub fn speed(&self) -> Option<f64> {
        (self.0.len() == 15).then(|| together(self.0.iter()))
    }

    /// The same, if the line held up most of them, over those. The others were
    /// slow because this computer was.
    pub fn held_up(&self) -> Option<f64> {
        let held = self.0.iter().filter(|t| t.limited);
        (self.0.len() == 15 && held.clone().count() > 7).then(|| together(held))
    }

    /// The fastest of the last three, if the line held up all of them just now. A
    /// computer that stands still for a moment slows one, a slow line all.
    pub fn fastest(&self, now: Instant) -> Option<f64> {
        let last = self.0.iter().rev().take(3);
        let held = last.filter(|t| t.limited && now - t.at < Duration::from_secs(1));
        let mut speeds = held.map(|t| t.bits / t.seconds);
        let three = [speeds.next()?, speeds.next()?, speeds.next()?];
        three.into_iter().reduce(f64::max)
    }
}

fn together<'a>(trips: impl Iterator<Item = &'a Seen>) -> f64 {
    let (bits, seconds) = trips.fold((0., 0.), |s, t| (s.0 + t.bits, s.1 + t.seconds));
    bits / seconds
}
