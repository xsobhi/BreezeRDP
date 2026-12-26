//! The viewer's half: puts pictures together again, asks for what is missing and
//! hands on only what the decoder can use, in order.
use super::{
    pieces::Open,
    wire::{Piece, ToHost},
};
use bytes::Bytes;
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

/// Pictures that may be open at the same time. More means the line was away.
const OPEN: usize = 64;

/// A picture for the decoder.
pub struct Whole {
    pub number: u32,
    pub key: bool,
    pub data: Vec<u8>,
    /// When its first piece came, and when it was whole.
    pub came: (Instant, Instant),
}

pub struct Receiver {
    start: Instant,
    open: BTreeMap<u32, Open>,
    /// First number not handed on yet.
    next: u32,
    /// When a picture was found to lack something, and when we last asked.
    missing: BTreeMap<u32, (Instant, Option<Instant>)>,
    total: u32,
    repair: Option<Instant>,
    /// The decoder lost the thread: only a key picture helps.
    refused: bool,
    ready: VecDeque<Whole>,
    say: VecDeque<ToHost>,
}

impl Receiver {
    pub fn new(now: Instant) -> Self {
        Self {
            start: now,
            open: BTreeMap::new(),
            next: 0,
            missing: BTreeMap::new(),
            total: 0,
            repair: None,
            refused: false,
            ready: VecDeque::new(),
            say: VecDeque::new(),
        }
    }

    pub fn picture(&mut self) -> Option<Whole> {
        self.ready.pop_front()
    }

    /// The decoder could not take a picture that was handed on.
    pub fn refuse(&mut self) {
        self.refused = true;
        self.ready.clear();
    }

    pub fn message(&mut self) -> Option<ToHost> {
        self.say.pop_front()
    }

    pub fn piece(&mut self, now: Instant, datagram: Bytes) {
        let Some(head) = Piece::read(&datagram) else {
            return;
        };
        let number = head.picture;
        if number < self.next && !self.open.contains_key(&number) {
            self.total += u32::from(!head.again);
            return;
        }
        if !self.open.contains_key(&number) {
            self.begin(now, head);
        }
        self.total += u32::from(!head.again);
        let Some(open) = self.open.get_mut(&number) else {
            return;
        };
        let before = open.whole;
        open.add(now, head, datagram);
        if open.whole {
            self.missing.remove(&number);
        }
        if before || !open.whole && now - open.reported < Duration::from_millis(10) {
            return;
        }
        open.reported = now;
        self.say.push_back(open.report(self.start, self.total));
        self.hand_on();
    }

    fn begin(&mut self, now: Instant, head: Piece) {
        let newest = self.open.last_key_value().map(|(n, _)| *n);
        if newest.is_none_or(|n| head.picture > n) {
            // Pieces leave in order: whatever older pictures still lack got lost.
            for (_, open) in self.open.iter_mut().filter(|(_, o)| !o.over) {
                open.over = true;
                self.say.push_back(open.report(self.start, self.total));
            }
            let from = newest.map_or(self.next, |n| n.max(self.next));
            // After a long gap the oldest ones only lead to a repair, once is enough.
            for number in from.max(head.picture.saturating_sub(OPEN as u32))..head.picture {
                if !self.open.get(&number).is_some_and(|o| o.whole) {
                    self.missing.entry(number).or_insert((now, None));
                }
            }
        }
        self.open.insert(head.picture, Open::new(now, head));
        while self.open.len() > OPEN {
            self.open.pop_first();
        }
    }

    /// Whole pictures leave as soon as the decoder has what they build on.
    fn hand_on(&mut self) {
        for (&number, open) in &mut self.open {
            if number < self.next || open.head.base.is_some_and(|b| b >= self.next) {
                continue;
            }
            if let Some(data) = open.waiting.take() {
                self.next = number + 1;
                if self.refused && open.head.base.is_some() {
                    continue;
                }
                self.refused = false;
                self.repair = None;
                self.ready.push_back(Whole {
                    number,
                    key: open.head.base.is_none(),
                    data,
                    came: (open.first, open.last),
                });
            }
        }
        self.missing = self.missing.split_off(&self.next);
        let next = self.next;
        self.open.retain(|n, o| *n >= next || !o.over);
    }

    /// Call when `wake` says so and after every piece. `rtt`: the present round trip.
    pub fn tick(&mut self, now: Instant, rtt: Duration) {
        if let Some((&number, open)) = self.open.last_key_value() {
            let quiet = now - open.last;
            if !open.whole && quiet >= open.pause() {
                self.missing.entry(number).or_insert((now, None));
            }
        }
        if let Some(mut open) = self.open.last_entry()
            && !open.get().over
            && now - open.get().last >= Duration::from_millis(15)
        {
            open.get_mut().over = true;
            self.say
                .push_back(open.get().report(self.start, self.total));
        }
        let give_up = (rtt.mul_f64(1.5) + Duration::from_millis(10)).max(Duration::from_millis(50));
        let again = rtt.mul_f64(1.2) + Duration::from_millis(8);
        let mut lost = self.repair.is_some() || self.refused;
        for (&number, (since, asked)) in &mut self.missing {
            if now - *since >= give_up {
                lost = true;
            }
            // Packets may overtake each other a little.
            let early = now - *since < Duration::from_millis(1);
            if lost || early || asked.is_some_and(|at| now - at < again) {
                continue;
            }
            *asked = Some(now);
            let count = self.open.get(&number).map_or(0, Open::lacks);
            self.say.push_back(ToHost::More {
                picture: number,
                count,
            });
        }
        let wait = rtt + Duration::from_millis(30);
        if lost && self.repair.is_none_or(|at| now - at >= wait) {
            self.repair = Some(now);
            self.say.push_back(ToHost::Repair {
                good: self.next.checked_sub(1).filter(|_| !self.refused),
            });
        }
    }

    /// `tick` has nothing to do for longer than this only while nothing is open.
    pub fn wake(&self, now: Instant) -> Option<Instant> {
        let open = self.open.values().any(|o| !o.over);
        let busy = open || self.refused || !self.missing.is_empty() || self.repair.is_some();
        busy.then(|| now + Duration::from_millis(2))
    }
}
