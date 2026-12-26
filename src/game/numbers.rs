//! How long the pictures took lately, and where.
use super::head::Head;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// When a picture was where, on its way through the viewer.
#[derive(Clone, Copy)]
pub struct Way {
    pub head: Head,
    pub key: bool,
    pub bytes: usize,
    /// First piece, last piece.
    pub first: Instant,
    pub whole: Instant,
    pub taken: Instant,
    pub decoded: Instant,
    /// None: a newer one was there already.
    pub shown: Option<Instant>,
}

impl Way {
    /// Waiting for the encoder, encoder, line without its own delay, decoder with
    /// its queue, window. In milliseconds.
    pub fn steps(&self) -> [f64; 5] {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let shown = self.shown.unwrap_or(self.decoded);
        [
            ms(self.head.waited),
            ms(self.head.worked),
            ms(self.whole - self.first),
            ms(self.decoded.saturating_duration_since(self.whole)),
            ms(shown - self.decoded),
        ]
    }
}

/// The value that `share` percent of them do not exceed.
pub fn percent(values: &mut [f64], share: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    let last = values.len().saturating_sub(1);
    values.get(last * share / 100).copied().unwrap_or_default()
}

#[derive(Default)]
pub struct Numbers {
    ways: VecDeque<Way>,
}

const LATELY: Duration = Duration::from_secs(2);

impl Numbers {
    pub fn add(&mut self, way: Way) {
        while (self.ways.front()).is_some_and(|w| way.taken - w.taken > LATELY) {
            self.ways.pop_front();
        }
        self.ways.push_back(way);
    }

    #[cfg(all(test, windows))]
    pub fn shown(&self) -> usize {
        self.ways.iter().filter(|w| w.shown.is_some()).count()
    }

    /// Two short lines. `rtt`: there and back.
    pub fn text(&self, rtt: Duration) -> [String; 2] {
        let (Some(first), Some(last)) = (self.ways.front(), self.ways.back()) else {
            return ["Game mode is starting".into(), String::new()];
        };
        let seconds = (last.taken - first.taken).as_secs_f64().max(0.1);
        let shown = self.ways.iter().filter(|w| w.shown.is_some()).count();
        let bytes: usize = self.ways.iter().map(|w| w.bytes).sum();
        let (width, height) = last.head.size;
        let mut steps = [0.; 5];
        for (step, value) in steps.iter_mut().enumerate() {
            let mut all: Vec<_> = self.ways.iter().map(|w| w.steps()[step]).collect();
            *value = percent(&mut all, 50);
        }
        steps[2] += rtt.as_secs_f64() * 500.;
        let [wait, encode, line, decode, show] = steps;
        [
            format!(
                "{width}x{height}   {:.0} pictures/s   {:.1} of {:.1} Mbit/s   lost {:.1} %",
                shown as f64 / seconds,
                bytes as f64 * 8e-6 / seconds,
                f64::from(last.head.bitrate) / 1e6,
                f64::from(last.head.loss) / 100.,
            ),
            format!(
                "wait {wait:.1}   encode {encode:.1}   line {line:.1}   decode {decode:.1}   show {show:.1}   = {:.1} ms",
                steps.iter().sum::<f64>()
            ),
        ]
    }
}

#[test]
fn numbers_for_the_person() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut numbers = Numbers::default();
    // Three seconds of 50 pictures a second, of which every fifth came too late to show.
    for i in 0..150 {
        let first = i * 20;
        numbers.add(Way {
            head: Head {
                codec: Default::default(),
                size: (1280, 720),
                at: 0,
                waited: Duration::from_millis(1),
                worked: Duration::from_millis(5),
                bitrate: 10_000_000,
                loss: 150,
            },
            key: false,
            bytes: 25_000,
            first: at(first),
            whole: at(first + 4),
            taken: at(first + 5),
            decoded: at(first + 7),
            shown: (i % 5 != 0).then(|| at(first + 8)),
        });
    }
    let [first, second] = numbers.text(Duration::from_millis(20));
    let shows = "1280x720   40 pictures/s   10.1 of 10.0 Mbit/s   lost 1.5 %";
    assert_eq!(first, shows);
    let steps = "wait 1.0   encode 5.0   line 14.0   decode 3.0   show 1.0   = 24.0 ms";
    assert_eq!(second, steps);
}
