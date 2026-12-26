//! How many bits the line takes.
//!
//! A picture leaves in one go, faster than its share of the line. The spread of
//! its arrival therefore shows the speed of the line, and the delay of its first
//! piece shows what was still queueing. Loss alone does not count as a full
//! line: Wi-Fi loses packets with plenty of room.
use super::{
    least::Least,
    loss::Loss,
    size::{Size, Steps},
    trips::{Trip, Trips},
};
use std::time::{Duration, Instant};

/// Share of the line's proven speed that is used.
const USE: f64 = 0.85;
/// Bytes around each datagram: address, UDP, QUIC and its seal.
pub const AROUND: usize = 60;
const LEAST: f64 = 600_000.;
const START: f64 = 10_000_000.;
/// A queue this long is ours to remove, in microseconds.
const QUEUE: i32 = 25_000;

pub struct Rate {
    /// Everything we put on the line, in bit/s.
    line: f64,
    most: f64,
    trips: Trips,
    /// Smallest delay lately, counted from the first one.
    zero: Option<u32>,
    least: Least<i32>,
    /// Shortest round trip lately.
    rtt: Least<Duration>,
    /// Bits on the line per bit of video lately. Small pictures cost more.
    cost: f64,
    /// Since when more than `QUEUE` waits.
    queued: Option<Instant>,
    /// How often that made us slower, and how much waited the first time.
    stuck: (u8, i32),
    lowered: Option<Instant>,
    raised: Instant,
    /// No growth before this.
    hold: Instant,
    loss: Loss,
    steps: Steps,
}

impl Rate {
    pub fn new(now: Instant, full: Size, most: u32) -> Self {
        let mut rate = Self {
            line: START,
            most: most.into(),
            trips: Trips::default(),
            zero: None,
            least: Least::new(now),
            rtt: Least::new(now),
            cost: 1.2,
            queued: None,
            stuck: (0, 0),
            lowered: None,
            raised: now,
            hold: now,
            loss: Loss::default(),
            steps: Steps::new(full),
        };
        rate.line = START.min(rate.ceiling());
        rate.steps.follow(now, rate.video());
        rate
    }

    /// Spare pieces per piece of video.
    pub fn spare(&self) -> f64 {
        (0.05 + 4. * self.loss.worst).min(0.5)
    }

    pub fn loss(&self) -> f64 {
        self.loss.worst
    }

    /// A picture was cut into `pieces` datagrams of `size` bytes.
    pub fn cut(&mut self, video: usize, pieces: usize, size: usize) {
        let cost = (pieces * (size + AROUND)) as f64 / video.max(1) as f64;
        self.cost += (cost.clamp(1., 3.) - self.cost) * 0.05;
    }

    pub fn round_trip(&mut self, now: Instant, rtt: Duration) {
        self.rtt.add(now, rtt);
    }

    /// The round trip without any queue.
    pub fn shortest(&self) -> Duration {
        self.rtt.get().unwrap_or(Duration::from_millis(100))
    }

    fn ceiling(&self) -> f64 {
        self.most * self.cost
    }

    /// Bits per second for the encoder.
    pub fn video(&self) -> u32 {
        (self.line / self.cost).min(self.most) as u32
    }

    /// Bits per second while a picture is leaving.
    pub fn pace(&self) -> f64 {
        self.line * 4.
    }

    pub fn size(&self) -> Size {
        self.steps.now()
    }

    pub fn trip(&mut self, now: Instant, trip: &Trip) {
        let queue = self.queue(now, trip.delay);
        self.trips.add(now, trip, queue);
        if queue <= QUEUE {
            self.queued = None;
            self.stuck = (0, 0);
        } else {
            self.queued.get_or_insert(now);
        }
        self.lower(now, queue);
        self.raise(now, queue);
        self.steps.follow(now, self.video());
    }

    fn queue(&mut self, now: Instant, delay: u32) -> i32 {
        let delay = delay.wrapping_sub(*self.zero.get_or_insert(delay)) as i32;
        self.least.add(now, delay);
        delay.saturating_sub(self.least.get().unwrap_or(delay))
    }

    fn lower(&mut self, now: Instant, queue: i32) {
        let since = |ms| {
            let long = Duration::from_millis(ms);
            self.lowered.is_none_or(|at| now - at >= long)
        };
        // Do not wait for certainty when it is this clear.
        let much_slower = self.trips.fastest(now).filter(|s| *s < self.line / 2.);
        if let Some(speed) = much_slower {
            return self.set_lower(now, speed * USE);
        }
        let speed = self.trips.held_up().filter(|s| s * 0.95 < self.line);
        // A few large pictures in a row are gone again by then.
        let long = |at| now - at >= Duration::from_millis(250);
        if !since(300) || speed.is_none() && !self.queued.is_some_and(long) {
            return;
        }
        if self.stuck.0 == 2 && queue > QUEUE.max(self.stuck.1 / 4 * 3) {
            // Less was sent and it is as late as before: the way became longer.
            self.least = Least::new(now);
            self.rtt = Least::new(now);
            self.queued = None;
            self.stuck = (0, 0);
            return;
        }
        if self.stuck.0 == 0 {
            self.stuck.1 = queue;
        }
        self.stuck.0 = (self.stuck.0 + 1).min(2);
        self.set_lower(now, speed.unwrap_or(self.line) * USE);
    }

    fn set_lower(&mut self, now: Instant, line: f64) {
        self.line = line.min(self.line).max(LEAST);
        self.lowered = Some(now);
        self.hold = self.hold.max(now + Duration::from_millis(500));
    }

    fn raise(&mut self, now: Instant, queue: i32) {
        let passed = (now - self.raised).min(Duration::from_millis(100));
        self.raised = now;
        if now < self.hold || queue > QUEUE / 2 {
            return;
        }
        // Doubles within a second, but never beyond what the line has shown.
        if let Some(proven) = self.trips.speed() {
            let next = self.line * (1. + passed.as_secs_f64());
            let limit = (proven * USE).min(self.ceiling());
            self.line = next.min(limit).max(self.line.min(self.ceiling()));
        }
    }

    /// Pieces sent and arrived since the last call.
    pub fn arrived(&mut self, now: Instant, sent: u32, got: u32) {
        let Some(loss) = self.loss.add(now, sent, got) else {
            return;
        };
        if now < self.hold {
            return; // The line was too full: spare pieces do not help against that.
        }
        self.loss.learn(loss);
        // More than chance: a line that throws away what is too much.
        if loss > 0.1 {
            self.set_lower(now, self.line * (1. - loss / 2.));
            self.hold = now + Duration::from_secs(1);
        }
    }
}
