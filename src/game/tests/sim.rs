//! A made-up line in simulated time: the same every run, and no matter how busy
//! the machine is.
use super::synthetic::{FULL, Synthetic};
use crate::game::{recv::Receiver, send::Sender, size::Size, wire::ToHost};
use bytes::Bytes;
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// What happens to a packet, by time since the start.
pub struct Line {
    pub one_way: Duration,
    /// Bit/s at that time.
    pub speed: fn(Duration) -> f64,
    /// Bytes that may wait in front of it.
    pub room: f64,
    pub lost: fn(Duration, &mut StdRng) -> bool,
    /// Added to `one_way`.
    pub longer: fn(Duration) -> Duration,
    /// Both computers have other work: how often, per ms, one of them looks away
    /// for up to 12 ms.
    pub busy: f64,
    /// Like the channel of a signed-in session.
    pub sure: bool,
}

#[derive(Default)]
struct Way {
    free: Duration,
    sent: u32,
    lost: u32,
    under_way: VecDeque<(Duration, Bytes)>,
}

impl Way {
    fn send(&mut self, line: &Line, now: Duration, packet: Bytes, chance: &mut StdRng) {
        let speed = (line.speed)(now);
        let start = self.free.max(now);
        let waiting = (start - now).as_secs_f64() * speed / 8.;
        self.sent += 1;
        if (line.lost)(now, chance) || waiting > line.room {
            self.lost += 1;
            return;
        }
        // 60: address, UDP and QUIC around our datagram.
        self.free = start + Duration::from_secs_f64((packet.len() + 60) as f64 * 8. / speed);
        self.under_way
            .push_back((self.free + line.one_way + (line.longer)(now), packet));
    }

    fn arrived(&mut self, now: Duration) -> Option<Bytes> {
        self.under_way.pop_front_if(|p| p.0 <= now).map(|p| p.1)
    }
}

#[derive(Default)]
pub struct Outcome {
    /// Per picture handed on: when, and how much later than the line's own delay, in ms.
    pub shown: Vec<(f64, f64)>,
    pub skipped: usize,
    /// Percent of the packets towards the viewer.
    pub lost: f64,
    pub keys: usize,
    pub repairs: usize,
    /// When the encoder was given another size, in ms.
    pub sizes: Vec<(f64, Size)>,
    /// Video bitrate, at every picture.
    pub bitrate: Vec<u32>,
}

impl Outcome {
    pub fn delay(&self, percent: usize) -> f64 {
        let mut all: Vec<f64> = self.shown.iter().map(|s| s.1).collect();
        all.sort_by(f64::total_cmp);
        all[(all.len() - 1) * percent / 100]
    }

    /// Longest time without a new picture, in ms, from `from` on.
    pub fn freeze(&self, from: f64) -> f64 {
        let late: Vec<f64> = self
            .shown
            .iter()
            .map(|s| s.0)
            .filter(|t| *t >= from)
            .collect();
        late.windows(2).map(|w| w[1] - w[0]).fold(0., f64::max)
    }

    pub fn print(&self, name: &str) {
        println!(
            "{name:32} lost {:4.1} %  shown {:5} skipped {:4}  delay ms {:5.1}, p95 {:5.1}, p99 {:5.1}, most {:6.1}  freeze {:4.0} ms  keys {} repairs {}  {:.1} Mbit/s",
            self.lost,
            self.shown.len(),
            self.skipped,
            self.delay(50),
            self.delay(95),
            self.delay(99),
            self.delay(100),
            self.freeze(0.),
            self.keys,
            self.repairs,
            f64::from(*self.bitrate.last().unwrap()) / 1e6,
        );
        let sizes = self.sizes.iter();
        let sizes = sizes.map(|(at, s)| format!("{at:.0} ms: {}p{}", s.height, s.fps));
        println!("  {}", sizes.collect::<Vec<_>>().join(", "));
    }
}

/// Plays `seconds` of game mode over the line.
pub fn play(line: &Line, seconds: u64, repairs: bool) -> Outcome {
    let zero = Instant::now();
    let chance = &mut StdRng::seed_from_u64(1);
    let (mut down, mut up) = (Way::default(), Way::default());
    let mut encoder = Synthetic::new(repairs);
    let mut sender = Sender::new(zero, FULL, 20_000_000);
    sender.sure = line.sure;
    let mut receiver = Receiver::new(zero);
    let mut out = Outcome::default();
    let (mut next, mut size) = (Duration::ZERO, None);
    let mut usable = None;
    let mut away = [Duration::ZERO; 2];
    for tick in 0..seconds * 4000 {
        let at = Duration::from_micros(tick * 250);
        let now = zero + at;
        // The round trip as QUIC sees it: with what waits at the line.
        let rtt = (line.one_way + (line.longer)(at)) * 2 + down.free.saturating_sub(at);
        for until in &mut away {
            if line.busy > 0. && at >= *until && chance.random_bool(line.busy / 4.) {
                *until = at + Duration::from_micros(chance.random_range(1000..12_000));
            }
        }
        let [host, viewer] = away.map(|until| at >= until);
        if host && at >= next {
            let order = sender.order(now);
            if size.replace(order.size) != Some(order.size) {
                out.sizes.push((at.as_secs_f64() * 1e3, order.size));
            }
            next += Duration::from_secs(1) / order.size.fps;
            out.bitrate.push(order.bitrate);
            if order.skip {
                out.skipped += 1;
            } else {
                let picture = encoder.picture(&order, at);
                out.keys += usize::from(picture.base.is_none());
                sender.picture(now, &picture, 1200);
            }
        }
        while host && let Some(piece) = sender.next(now) {
            down.send(line, at, piece, chance);
        }
        while viewer && let Some(piece) = down.arrived(at) {
            receiver.piece(now, piece);
        }
        if viewer {
            receiver.tick(now, rtt);
        }
        while let Some(message) = receiver.message() {
            out.repairs += usize::from(matches!(message, ToHost::Repair { .. }));
            up.send(line, at, message.write().into(), chance);
        }
        while host && let Some(message) = up.arrived(at) {
            sender.heard(now, ToHost::read(&message).unwrap(), rtt);
        }
        while let Some(whole) = receiver.picture() {
            let taken = Synthetic::check(&whole);
            // Never one that the decoder lacks the base for, never an older one.
            assert!(usable.is_none_or(|u| whole.number > u));
            assert!(whole.key || usable.is_some());
            usable = Some(whole.number);
            let late = (at - taken).saturating_sub(line.one_way);
            out.shown
                .push((at.as_secs_f64() * 1e3, late.as_secs_f64() * 1e3));
        }
    }
    out.lost = f64::from(down.lost) * 100. / f64::from(down.sent);
    out
}
