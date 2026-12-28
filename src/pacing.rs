//! How much may be on its way to the client. Frames the client has confirmed
//! give the speed of the line and its delay; bytes leave as fast as the line
//! takes them and hardly faster, so a key press never waits behind a picture.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Bytes on their way before anything is known about the line.
const FIRST_WINDOW: f64 = 16_000.;
/// How long the shortest delay seen stays valid. Then the line is left to
/// drain for a moment, or a queue in it would pass for a longer line.
const DELAY_AGE: Duration = Duration::from_secs(10);

/// The speed is the best one seen for this many delays. Confirmations are late
/// when the client or this machine is busy, which says nothing about the line.
const MEMORY: u32 = 10;
/// Delays from one probe for more speed to the next.
const PROBE: u32 = 8;
/// Delays without more speed until the line is taken for full.
const GROW: f64 = 2.;
/// Unconfirmed bytes over what the line holds.
const SLACK: f64 = 1.35;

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
    /// Less was on its way than the line holds.
    thin: bool,
}

pub struct Pacer {
    flights: VecDeque<Flight>,
    inflight: usize,
    delivered: u64,
    delivered_at: Instant,
    /// Bytes per second.
    speed: Option<f64>,
    /// Recent measurements, falling.
    samples: VecDeque<(Instant, f64)>,
    /// The speed before the last probe, and when that was.
    mark: (Instant, f64),
    /// When the speed last grew, and to what. None after the first time that
    /// the line was full.
    grown: Option<(Instant, f64)>,
    /// Bytes that wait in front of the line, as far as we know.
    backlog: f64,
    counted: Instant,
    delay: Option<(Duration, Instant)>,
    started: Instant,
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
            samples: VecDeque::new(),
            mark: (now, 0.),
            grown: Some((now, 0.)),
            backlog: 0.,
            counted: now,
            delay: None,
            started: now,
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
        self.drain(now);
        self.backlog += bytes as f64;
        // A large frame alone takes a delay to arrive, whatever the line can do.
        let holds = self.speed.unwrap_or(0.) * self.delay().as_secs_f64();
        self.flights.push_back(Flight {
            frame,
            bytes,
            sent: now,
            delivered: self.delivered,
            delivered_at: self.delivered_at,
            spare: self.draining
                || (self.inflight as f64) < self.window(true) - 1500.
                    && (self.growing || self.backlog < self.margin(true) - 1500.),
            alone,
            thin: (self.inflight as f64) < holds * 0.9,
        });
    }

    /// There is nothing more to send now, so what is on its way does not show
    /// how much the line can take.
    pub fn idle(&mut self) {
        for flight in &mut self.flights {
            flight.thin = true;
        }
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
        // What arrived does not wait any more.
        self.backlog = self.backlog.min(self.inflight as f64);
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
        let known = self.speed.unwrap_or(0.);
        // Less than possible was sent: it is not lower than this.
        if flight.thin && sample < known {
            return;
        }
        if flight.spare && (sample < known || flight.bytes < 2000 && self.speed.is_none()) {
            return;
        }
        if self.mark.1 == 0. || now - self.mark.0 > self.delay() * PROBE {
            self.mark = (now, known);
        }
        // Doubles until that brings nothing, and again when a probe does. The
        // first time one late confirmation, as after a loss, does not end it.
        if let Some(grown) = &mut self.grown
            && (flight.spare || sample > grown.1 * 1.2)
        {
            *grown = (now, sample.max(grown.1));
        }
        self.grown = self
            .grown
            .filter(|g| now - g.0 < self.delay().mul_f64(GROW));
        self.growing = if self.growing {
            flight.spare || self.grown.is_some() || sample > known * 1.2
        } else {
            !flight.spare && sample > self.mark.1 * 1.2
        };
        let memory = (self.delay() * MEMORY).max(Duration::from_secs(1));
        self.samples.retain(|s| s.1 > sample && now - s.0 < memory);
        self.samples.push_back((now, sample));
        self.speed = Some(self.samples[0].1);
    }

    pub fn speed(&self) -> Option<f64> {
        self.speed
    }

    /// What it may be, for work that is worth a try: until the line was full
    /// once, the measured speed is only what was needed so far.
    pub fn hoped(&self) -> Option<f64> {
        self.speed.map(|s| if self.growing { s * 2. } else { s })
    }

    pub fn delay(&self) -> Duration {
        self.delay.map_or(Duration::from_millis(100), |d| d.0)
    }

    fn drain(&mut self, now: Instant) {
        let passed = now.saturating_duration_since(self.counted).as_secs_f64();
        self.counted = self.counted.max(now);
        // A little faster at times finds out when the line got faster, then
        // slower to take the queue away again.
        let delay = self.delay().as_secs_f64().max(0.01);
        let phase = (now.saturating_duration_since(self.started).as_secs_f64() / delay) as u64
            % u64::from(PROBE);
        let gain = [1.25, 0.75].get(phase as usize).unwrap_or(&1.);
        let speed = self.speed.unwrap_or(f64::MAX);
        self.backlog = (self.backlog - speed * gain * passed).max(0.);
    }

    /// Bytes that may wait in front of the line to keep it busy. Work for
    /// idle moments takes no more than that needs.
    fn margin(&self, urgent: bool) -> f64 {
        let time = if urgent {
            (self.delay().as_secs_f64() / 4.).max(0.02)
        } else {
            0.02
        };
        // Always enough for one frame.
        self.speed.unwrap_or(0.) * time + 2000.
    }

    /// Bytes that may be unconfirmed.
    fn window(&self, urgent: bool) -> f64 {
        let Some(speed) = self.speed else {
            return FIRST_WINDOW;
        };
        // More than the line holds, for confirmations that are late.
        let gain = if self.growing && urgent { 2. } else { SLACK };
        speed * self.delay().as_secs_f64() * gain + self.margin(urgent)
    }

    /// How long the oldest one on its way has waited for the client.
    pub fn waited(&self, now: Instant) -> Duration {
        self.flights
            .front()
            .map_or(Duration::ZERO, |f| now.saturating_duration_since(f.sent))
    }

    /// How long until more may leave, if no confirmation is needed for that.
    pub fn pause(&self, urgent: bool) -> Option<Duration> {
        let urgent = urgent || self.grown.is_some();
        if self.blind {
            return Some(Duration::from_millis(5));
        }
        let over = self.backlog - self.margin(urgent) + 1500.;
        let full = self.inflight as f64 + 1500. > self.window(urgent);
        if self.growing || self.draining || full || over <= 0. {
            return None;
        }
        Some(Duration::from_secs_f64(
            (over / self.speed?).clamp(0.001, 1.),
        ))
    }

    /// Bytes that may leave now, at most one frame's worth.
    pub fn room(&mut self, urgent: bool, now: Instant) -> usize {
        // How much the line takes is worth knowing soon, whatever shows it.
        let urgent = urgent || self.grown.is_some();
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
        self.drain(now);
        let window = self.window(urgent);
        let mut room = window - self.inflight as f64;
        if !self.growing {
            room = room.min(self.margin(urgent) - self.backlog);
        }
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
        println!(
            "{speed} {delay}: {:.2} of the line, wait {longest:.3}",
            total / speed / seconds
        );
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

    /// A video that needs less than the line has must not make it look slow.
    #[test]
    fn a_line_that_is_not_full_does_not_look_slow() {
        let start = Instant::now();
        let mut pacer = Pacer::new(start);
        drive(&mut pacer, start, 1_000_000., 0.05, 3., true);
        let known = pacer.speed().unwrap();
        let mut line = VecDeque::new();
        for tick in 3_000..23_000u32 {
            let now = start + Duration::from_millis(tick.into());
            while line.front().is_some_and(|f: &(u32, Instant)| f.1 <= now) {
                pacer.confirmed(line.pop_front().unwrap().0, now);
            }
            if tick % 40 == 0 {
                pacer.room(true, now);
                pacer.sent(tick, 6000, now);
                pacer.idle();
                line.push_back((tick, now + Duration::from_millis(56)));
            }
        }
        let now = pacer.speed().unwrap();
        assert!(now > known * 0.9, "{known} became {now}");
    }

    #[test]
    fn late_confirmations_do_not_make_the_line_look_slow() {
        for (speed, delay) in [(75_000., 0.1), (125_000., 0.08), (1_250_000., 0.05)] {
            for (stall, late) in [(120, 0), (30, 60), (0, 40)] {
                let start = Instant::now();
                let mut pacer = Pacer::new(start);
                let mut line: VecDeque<(u32, f64)> = VecDeque::new();
                let (mut free, mut frame, mut total, mut wait) = (0f64, 0u32, 0f64, 0f64);
                let (mut done, mut seed) = (0f64, 7u32);
                for tick in 0..10_000u32 {
                    let t = f64::from(tick) / 1000.;
                    let now = start + Duration::from_secs_f64(t);
                    // The client is away for a part of every 250 ms.
                    let busy = tick % 250 < stall;
                    while !busy && line.front().is_some_and(|f| f.1 <= t) {
                        pacer.confirmed(line.pop_front().unwrap().0, now);
                    }
                    // And this machine for 40 ms of 170.
                    if tick % 170 >= 40 {
                        loop {
                            let bytes = pacer.room(true, now);
                            if bytes == 0 {
                                break;
                            }
                            frame += 1;
                            if tick > 2000 {
                                wait = wait.max(free - t);
                            }
                            free = free.max(t) + bytes as f64 / speed;
                            pacer.sent(frame, bytes, now);
                            // Each picture takes the client a while to draw.
                            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                            let extra = f64::from((seed >> 16) % (late + 1)) / 1000.;
                            done = done.max(free + delay + extra);
                            line.push_back((frame, done));
                            total += bytes as f64;
                        }
                    }
                }
                let share = total / speed / 10.;
                println!("{speed} {stall} {late}: {share:.2} of the line, wait {wait:.3}");
                assert!(share > 0.45, "{speed}: only {share}");
                assert!(wait < 0.2, "{speed}: a key press waits {wait} s");
            }
        }
    }

    #[test]
    fn an_idle_line_lets_the_machine_sleep() {
        for speed in [5_000., 20_000., 1_000_000.] {
            let start = Instant::now();
            let mut pacer = Pacer::new(start);
            drive(&mut pacer, start, speed, 0.05, 4., true);
            pacer.confirmed(u32::MAX / 4, start + Duration::from_secs(5));
            pacer.growing = false;
            for tick in 0..10 {
                let now = start + Duration::from_secs(6) + Duration::from_millis(tick * 100);
                assert!(pacer.room(false, now) > 0, "{speed}: nothing gets better");
                assert_eq!(pacer.pause(false), None, "{speed}");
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
