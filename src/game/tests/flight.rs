//! How long pictures take from the other computer's screen to here, although the two
//! clocks differ: the quickest one needed half a round trip on the line.
use crate::game::head::Head;
use std::{
    process::Command,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

static ZERO: LazyLock<Instant> = LazyLock::new(Instant::now);

#[derive(Default)]
pub struct Flight {
    pub rtt: Arc<Mutex<Duration>>,
    /// Bytes of game mode's connection so far, repeated and spare ones too.
    pub all: Arc<AtomicU64>,
    before: u64,
    loss: u16,
    asked: u32,
    /// The other clock against ours in ms, by the quickest picture so far, and
    /// the shortest round trip. A smoothed one still counts queues that are gone.
    clocks: Option<f64>,
    least: Option<f64>,
    /// When it changed there, and when it was here, each in ms on its own clock.
    times: Vec<(f64, f64)>,
    bytes: usize,
    waited: f64,
    worked: f64,
    /// From its first piece to its last.
    spread: f64,
    last: u32,
}

impl Flight {
    pub fn picture(&mut self, head: &Head, bytes: usize, (first, came): (Instant, Instant)) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let (there, here) = (f64::from(head.at) / 1000., ms(came.duration_since(*ZERO)));
        // A new film counts from zero again.
        if head.at < self.last {
            self.clocks = None;
            self.before = 0;
        }
        self.last = head.at;
        let rtt = ms(*self.rtt.lock().unwrap());
        if rtt > 0. {
            self.least = Some(self.least.map_or(rtt, |l| l.min(rtt)));
        }
        let clocks = here - there - ms(head.waited) - ms(head.worked);
        self.clocks = Some(self.clocks.map_or(clocks, |c| c.min(clocks)));
        self.times.push((there, here));
        self.bytes += bytes;
        self.loss = head.loss;
        self.asked = head.bitrate;
        self.waited += ms(head.waited);
        self.spread += ms(came - first);
        self.worked += ms(head.worked);
    }

    /// Since the last time.
    pub fn text(&mut self, long: Duration) -> String {
        let clocks = self.clocks.unwrap_or(0.) - self.least.unwrap_or(0.) / 2.;
        let mut times: Vec<_> = (self.times.drain(..))
            .map(|(there, here)| here - there - clocks)
            .collect();
        let (bytes, worked) = (
            std::mem::take(&mut self.bytes),
            std::mem::take(&mut self.worked),
        );
        let waited = std::mem::take(&mut self.waited);
        let spread = std::mem::take(&mut self.spread);
        let all = self.all.load(Relaxed);
        let before = std::mem::replace(&mut self.before, all);
        if times.is_empty() {
            return "no pictures".into();
        }
        times.sort_by(f64::total_cmp);
        let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
        format!(
            "{} pictures, {:.1} of {:.1} Mbit/s ({:.1} with all around it, {:.1} % lost), taken after {:.1}, encoded in {:.1} ms, first to last piece {:.1}, change to here {:.1} / {:.1} ms (middle / 95 %), round trip {:.1} ms",
            times.len(),
            bytes as f64 * 8e-6 / long.as_secs_f64(),
            f64::from(self.asked) / 1e6,
            all.saturating_sub(before) as f64 * 8e-6 / long.as_secs_f64(),
            f64::from(self.loss) / 100.,
            waited / times.len() as f64,
            worked / times.len() as f64,
            spread / times.len() as f64,
            at(0.5),
            at(0.95),
            self.rtt.lock().unwrap().as_secs_f64() * 1000.,
        )
    }
}

/// Bytes that came over TCP from there so far.
pub fn line(host: &str, port: u16) -> u64 {
    let to = format!("{host}:{port}");
    let out = Command::new("ss").args(["-tinH", "dst", &to]).output();
    let out = String::from_utf8(out.unwrap().stdout).unwrap();
    let all = out
        .split_whitespace()
        .filter_map(|w| w.strip_prefix("bytes_received:"));
    all.map(|n| n.parse::<u64>().unwrap()).sum()
}

#[test]
fn clocks_that_differ_do_not_count() {
    let mut flight = Flight::default();
    *flight.rtt.lock().unwrap() = Duration::from_millis(20);
    let start = *ZERO + Duration::from_secs(5);
    let head = |at| Head {
        at,
        waited: Duration::from_millis(1),
        worked: Duration::from_millis(4),
        ..Default::default()
    };
    // 15 ms, and once 25 because of a queue.
    for (at, came) in [(0, 15), (20_000, 45), (40_000, 55)] {
        let came = start + Duration::from_millis(came);
        flight.picture(&head(at), 1000, (came, came));
    }
    let text = flight.text(Duration::from_secs(1));
    assert!(text.contains("here 15.0 / 15.0 ms"), "{text}");
}
