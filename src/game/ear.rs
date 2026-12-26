//! Keeps as little sound ready as the line allows: enough for the packet that
//! comes late, and no more, or the sound would lag behind the picture. The two
//! computers' clocks differ a little, so it plays up to half a percent faster or
//! slower, which nobody hears.
use super::sound::{PIECE, Sound};
use std::collections::{BTreeMap, VecDeque};

pub trait Decode {
    /// The next piece into `out`. None: it is lost, make up something.
    fn piece(&mut self, data: Option<&[u8]>, out: &mut [f32]);
}

/// Kept ready beyond what the speakers take at once, in samples: a piece that comes
/// just after they took theirs, and 2 ms for the clocks.
const LEAST: f32 = 576.;
const MOST: f32 = 3840.;
/// More than this at once is left out, after the line stood still.
const FLOOD: f32 = 1920.;

pub struct Ear<D> {
    decoder: D,
    waiting: BTreeMap<u32, Vec<u8>>,
    /// The piece to play next, while playing.
    next: Option<u32>,
    /// The last one that came in time, to know a late one by.
    done: u32,
    samples: VecDeque<[f32; 2]>,
    /// How far between the first two of `samples`.
    between: f32,
    spare: f32,
    /// What was ready on average, and how much the speakers take at once.
    level: f32,
    takes: f32,
    /// Pieces in a row that were made up.
    made_up: u32,
}

impl<D: Decode> Ear<D> {
    pub fn new(decoder: D) -> Self {
        Self {
            decoder,
            waiting: BTreeMap::new(),
            next: None,
            done: 0,
            samples: VecDeque::new(),
            between: 0.,
            spare: LEAST,
            level: 0.,
            takes: LEAST,
            made_up: 0,
        }
    }

    pub fn hear(&mut self, sound: &Sound) {
        let Sound {
            number,
            first,
            data,
            before,
        } = *sound;
        // Late: it was made up, or all ran out and this is the first one since.
        let late = match self.next {
            Some(next) => number < next,
            None => self.done > 0 && self.waiting.is_empty(),
        };
        if !first && late && number > self.done {
            self.spare = (self.spare * 1.5).min(MOST);
        }
        let wanted = |n: u32| {
            self.next
                .map_or(n > self.done || self.done == 0, |next| n >= next)
        };
        if wanted(number) {
            self.waiting.insert(number, data.to_vec());
        }
        if !first && !before.is_empty() && number > 0 && wanted(number - 1) {
            let before = || before.to_vec();
            self.waiting.entry(number - 1).or_insert_with(before);
        }
        // Nobody listens, or the numbers are nonsense.
        while self.waiting.len() > 50 {
            self.waiting.pop_first();
        }
    }

    fn ready(&self) -> f32 {
        (self.samples.len() + self.waiting.len() * PIECE) as f32
    }

    /// Leaves out what is more than this.
    fn skip(&mut self, most: f32) {
        while self.ready() > most && self.waiting.len() > 1 {
            self.waiting.pop_first();
            self.next = self.waiting.keys().next().copied();
            self.level = most;
        }
    }

    fn decode(&mut self) -> bool {
        let Some(next) = self.next else { return false };
        let data = self.waiting.remove(&next);
        if data.is_some() {
            self.made_up = 0;
            self.done = next;
        } else {
            self.made_up += 1;
            // Lost, late, or the other computer plays nothing any more.
            if self.made_up > 2 {
                self.made_up = 0;
                self.next = self.waiting.keys().next().copied();
                self.level = 0.;
                return self.next.is_some() && self.decode();
            }
        }
        let mut out = [0.; PIECE * 2];
        self.decoder.piece(data.as_deref(), &mut out);
        let pairs = out.as_chunks::<2>().0;
        self.samples.extend(pairs);
        self.next = Some(next.saturating_add(1));
        true
    }

    /// The next samples for the speakers.
    pub fn fill(&mut self, out: &mut [[f32; 2]]) {
        self.takes += (out.len() as f32 - self.takes) / 16.;
        let target = self.takes.max(out.len() as f32) + self.spare;
        if self.next.is_none() && self.ready() >= target {
            self.next = self.waiting.keys().next().copied();
            self.level = self.ready();
            self.skip(target + PIECE as f32);
        }
        if self.next.is_some() {
            self.level += (self.ready() - self.level) / 32.;
            if self.ready() > target + FLOOD {
                self.skip(target);
            }
            // Comes down slowly while nothing is late.
            self.spare = (self.spare * 0.99995).max(LEAST);
        }
        let step = 1. + ((self.level - target) / 96_000.).clamp(-0.005, 0.005);
        for sample in out {
            while self.samples.len() < 2 {
                if !self.decode() {
                    break;
                }
            }
            let Some(&a) = self.samples.front() else {
                *sample = [0.; 2];
                continue;
            };
            let b = self.samples.get(1).copied().unwrap_or(a);
            *sample = [0, 1].map(|side| a[side] + (b[side] - a[side]) * self.between);
            self.between += step;
            while self.between >= 1. {
                self.between -= 1.;
                self.samples.pop_front();
            }
        }
    }
}
