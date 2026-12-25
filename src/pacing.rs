//! How much may be on its way to the client. Frames the client has confirmed
//! give the speed of the line and its delay; no more is sent than the line
//! holds plus a few milliseconds, so a key press never waits behind a picture.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Bytes on their way before anything is known about the line.
const FIRST_WINDOW: f64 = 16_000.;
/// How long the shortest delay seen stays valid. Then the line is left to
/// drain for a moment, or a queue in it would pass for a longer line.
const DELAY_AGE: Duration = Duration::from_secs(10);

struct Flight {
    frame: u32,
    bytes: usize,
    sent: Instant,
    /// Bytes confirmed, and when, at the time this left.
    delivered: u64,
    delivered_at: Instant,
    /// The window was not full, so the measured speed can be too low.
    spare: bool,
    /// Nothing was in front of it.
    alone: bool,
}

pub struct Pacer {
    flights: VecDeque<Flight>,
    inflight: usize,
    delivered: u64,
    delivered_at: Instant,
    /// Bytes per second.
    speed: Option<f64>,
    delay: Option<(Duration, Instant)>,
    draining: bool,
    growing: bool,
    /// The client stopped confirming frames: go by the clock instead.
    pub blind: bool,
}

impl Pacer {
    pub fn new(now: Instant) -> Self {
        Self {
            flights: VecDeque::new(),
            inflight: 0,
            delivered: 0,
            delivered_at: now,
            speed: None,
            delay: None,
            draining: false,
            growing: true,
            blind: false,
        }
    }

    pub fn sent(&mut self, frame: u32, bytes: usize, now: Instant) {
        let alone = self.flights.is_empty();
        if alone {
            self.delivered_at = now;
        }
        self.inflight += bytes;
        self.flights.push_back(Flight {
            frame,
            bytes,
            sent: now,
            delivered: self.delivered,
            delivered_at: self.delivered_at,
            spare: self.draining || (self.inflight as f64) < self.window(true) - 1500.,
            alone,
        });
    }

    /// The client has drawn `frame` and everything before it.
    pub fn confirmed(&mut self, frame: u32, now: Instant) {
        while let Some(flight) = self.flights.front() {
            if frame.wrapping_sub(flight.frame) > u32::MAX / 2 {
                break;
            }
            let flight = self.flights.pop_front().unwrap();
            self.inflight -= flight.bytes;
            self.delivered += flight.bytes as u64;
            self.delivered_at = now;
            if flight.frame == frame {
                self.measure(&flight, now);
            }
        }
    }

    fn measure(&mut self, flight: &Flight, now: Instant) {
        let took = now - flight.sent;
        match &mut self.delay {
            Some((delay, since)) if took > *delay => {
                if took < delay.mul_f64(1.1) + Duration::from_millis(5) {
                    *since = now;
                } else if now - *since >= DELAY_AGE {
                    self.draining = !flight.alone;
                    if flight.alone {
                        self.delay = Some((took, now));
                    }
                }
            }
            _ => {
                self.delay = Some((took, now));
                self.draining = false;
            }
        }
        let seconds = (now - flight.delivered_at).as_secs_f64().max(0.001);
        let sample = (self.delivered - flight.delivered) as f64 / seconds;
        match self.speed {
            Some(speed) if sample < speed => {
                if !flight.spare {
                    self.growing &= sample > speed * 1.2;
                    self.speed = Some(speed * 0.8 + sample * 0.2);
                }
            }
            // A few bytes say nothing about speed, only that it is not lower.
            None if flight.spare && flight.bytes < 2000 => {}
            Some(speed) => {
                self.growing &= flight.spare || sample > speed * 1.2;
                self.speed = Some(sample);
            }
            None => self.speed = Some(sample),
        }
    }

    pub fn speed(&self) -> Option<f64> {
        self.speed
    }

    pub fn delay(&self) -> Duration {
        self.delay.map_or(Duration::from_millis(100), |d| d.0)
    }

    fn window(&self, urgent: bool) -> f64 {
        let Some(speed) = self.speed else {
            return FIRST_WINDOW;
        };
        let delay = self.delay().as_secs_f64();
        // The margin keeps the line busy and finds out when it got faster.
        // Work for idle moments takes no more than that needs.
        let margin = if urgent { (delay / 4.).max(0.02) } else { 0.02 };
        let gain = if self.growing && urgent { 2. } else { 1. };
        speed * (delay * gain + margin) + if urgent { 2000. } else { 1000. }
    }

    /// Bytes that may leave now, at most one frame's worth.
    pub fn room(&mut self, urgent: bool, now: Instant) -> usize {
        if self.blind {
            let speed = self.speed.unwrap_or(250_000.);
            while let Some(first) = self.flights.front() {
                let due = Duration::from_secs_f64(first.bytes as f64 / speed);
                if now < first.sent.max(self.delivered_at) + due {
                    break;
                }
                self.delivered_at = first.sent.max(self.delivered_at) + due;
                self.inflight -= first.bytes;
                self.flights.pop_front();
            }
        }
        if self.draining {
            return if self.flights.is_empty() { 2000 } else { 0 };
        }
        let window = self.window(urgent);
        let room = window - self.inflight as f64;
        // A frame takes 30 ms of the line at most, so newer work gets a turn,
        // and there are always some on the way to be confirmed.
        let frame = self
            .speed
            .map_or(FIRST_WINDOW / 2., |s| (s * 0.03).min(window / 3.))
            .clamp(2000., 400_000.);
        if room < frame.min(1500.) {
            0
        } else {
            room.min(frame) as usize
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line with `speed` bytes/s and a fixed delay. Returns the bytes that
    /// arrived and the longest time a new frame would have waited in line.
    fn drive(
        pacer: &mut Pacer,
        start: Instant,
        speed: f64,
        delay: f64,
        seconds: f64,
        urgent: bool,
    ) -> (f64, f64) {
        let mut line: VecDeque<(u32, f64)> = VecDeque::new();
        let (mut free, mut frame, mut total, mut longest) = (0f64, 0u32, 0f64, 0f64);
        for tick in 0..(seconds * 1000.) as u32 {
            let t = f64::from(tick) / 1000.;
            let now = start + Duration::from_secs_f64(t);
            while line.front().is_some_and(|f| f.1 <= t) {
                pacer.confirmed(line.pop_front().unwrap().0, now);
            }
            loop {
                let bytes = pacer.room(urgent, now);
                if bytes == 0 {
                    break;
                }
                frame += 1;
                if t > seconds / 2. {
                    longest = longest.max(free - t);
                }
                free = free.max(t) + bytes as f64 / speed;
                pacer.sent(frame, bytes, now);
                line.push_back((frame, free + delay));
                total += bytes as f64;
            }
        }
        (total, longest)
    }

    #[test]
    fn fills_the_line_without_a_queue() {
        for (speed, delay) in [(64_000., 0.1), (250_000., 0.15), (2_500_000., 0.03)] {
            for urgent in [true, false] {
                let now = Instant::now();
                let mut pacer = Pacer::new(now);
                let (bytes, wait) = drive(&mut pacer, now, speed, delay, 8., urgent);
                assert!(bytes > speed * 8. * 0.8, "{speed}: only {bytes} bytes");
                assert!(wait < 0.12, "{speed}: a key press waits {wait} s");
            }
        }
    }

    #[test]
    fn follows_a_line_that_gets_slower_and_faster() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        drive(&mut pacer, now, 1_000_000., 0.05, 4., true);
        pacer.confirmed(u32::MAX / 4, now + Duration::from_secs(5));
        let mut pacer2 = pacer;
        assert_eq!(pacer2.inflight, 0);
        let later = now + Duration::from_secs(6);
        // Frame numbers start again in the helper, so take only the speed over.
        let (_, wait) = drive(&mut pacer2, later, 100_000., 0.05, 10., true);
        assert!(wait < 0.2, "{wait}");
        pacer2.flights.clear();
        pacer2.inflight = 0;
        let again = later + Duration::from_secs(20);
        let (bytes, _) = drive(&mut pacer2, again, 1_000_000., 0.05, 6., true);
        assert!(bytes > 6_000_000. * 0.6, "{bytes}");
    }

    #[test]
    fn typing_does_not_make_the_line_look_slow() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        drive(&mut pacer, now, 500_000., 0.1, 4., true);
        pacer.confirmed(u32::MAX / 4, now + Duration::from_secs(5));
        let before = pacer.speed().unwrap();
        for i in 1..50u32 {
            let at = now + Duration::from_secs(5) + Duration::from_millis(u64::from(i) * 200);
            pacer.sent(u32::MAX / 4 + i, 300, at);
            pacer.confirmed(u32::MAX / 4 + i, at + Duration::from_millis(101));
        }
        assert!(pacer.speed().unwrap() > before * 0.95);
    }

    #[test]
    fn a_client_without_confirmations_is_paced_by_the_clock() {
        let now = Instant::now();
        let mut pacer = Pacer::new(now);
        pacer.blind = true;
        let mut sent = 0;
        for tick in 0..2000 {
            let at = now + Duration::from_millis(tick);
            let bytes = pacer.room(true, at);
            if bytes > 0 {
                pacer.sent(tick as u32, bytes, at);
                sent += bytes;
            }
        }
        assert!((400_000..700_000).contains(&sent), "{sent}");
    }
}
