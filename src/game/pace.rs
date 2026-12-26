//! When the next picture of the screen is due.
use std::time::{Duration, Instant};

/// How many more pictures of a screen that stands still: the first one after a
/// change is coarse, and the end of the last one may get lost.
const SETTLE: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Due {
    /// The screen has changed.
    New,
    /// The viewer cannot go on without one.
    Repair,
    /// The same as before.
    Same,
}

pub struct Pace {
    /// Not before this.
    next: Instant,
    new: Instant,
    settled: u32,
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self {
            next: now,
            new: now,
            settled: SETTLE,
        }
    }

    /// Whether this picture is to be sent now, at `fps` pictures a second.
    pub fn now(&mut self, now: Instant, due: Due, fps: u32) -> bool {
        let step = Duration::from_secs(1) / fps.max(1);
        // Repeating never gets in the way of a slow game's next picture.
        let still = self.settled < SETTLE && now - self.new >= step * 3;
        if now < self.next {
            // One more in between, which makes no later one wait.
            return due == Due::Repair && now + step / 2 >= self.next;
        }
        if due == Due::Same && !still {
            return false;
        }
        match due {
            Due::New => (self.new, self.settled) = (now, 0),
            Due::Repair => {}
            Due::Same => self.settled += 1,
        }
        // A little faster than asked for. A screen of exactly this rate would
        // otherwise keep any delay it once got for good.
        let early = now.checked_sub(step / 2).unwrap_or(now);
        self.next = self.next.max(early) + step.mul_f64(0.95);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures at `rate` for a second: how many are sent, and how long the
    /// last of them waited, in ms.
    fn play(pace: &mut Pace, start: Instant, rate: f64, fps: u32) -> (u32, f64) {
        let (mut sent, mut late) = (0, 0.);
        let (mut number, mut waiting) = (0, None);
        for tick in 0..4000 {
            let now = start + Duration::from_micros(tick * 250);
            if now >= start + Duration::from_secs_f64(f64::from(number) / rate) {
                number += 1;
                waiting = Some(now);
            }
            if let Some(since) = waiting
                && pace.now(now, Due::New, fps)
            {
                sent += 1;
                late = (now - since).as_secs_f64() * 1e3;
                waiting = None;
            }
        }
        (sent, late)
    }

    #[test]
    fn a_hiccup_does_not_leave_a_delay_behind() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        // Two pictures shortly after each other, as a repair makes them.
        assert!(pace.now(start, Due::New, 60));
        let soon = start + Duration::from_millis(8);
        assert!(pace.now(soon, Due::Repair, 60));
        assert!(!pace.now(soon, Due::New, 60));
        // The first of these waits 7 ms, the last not at all.
        let (sent, late) = play(&mut pace, soon + Duration::from_millis(1), 60., 60);
        assert!((59..=60).contains(&sent), "{sent}");
        assert!(late == 0., "{late}");
        // A faster screen gets no more than about what was asked for.
        let (sent, late) = play(&mut pace, start + Duration::from_secs(2), 144., 60);
        assert!((58..=64).contains(&sent), "{sent}");
        assert!(late < 7., "{late}");
    }

    #[test]
    fn a_still_screen_gets_sharp_and_then_rests() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert!(!pace.now(start, Due::Same, 60));
        assert!(pace.now(start, Due::New, 60));
        let again: Vec<_> = (1..2000)
            .filter(|ms| pace.now(at(*ms), Due::Same, 60))
            .collect();
        assert_eq!(again.len(), 20);
        assert!((50..60).contains(&again[0]) && again[19] < 450, "{again:?}");
        assert!(pace.now(at(2000), Due::Repair, 60));
        assert!(!pace.now(at(2100), Due::Same, 60));
    }
}
