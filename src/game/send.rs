//! The host's half: cuts pictures into pieces, spaces them out, answers requests
//! for more and tells the encoder what to make next.
use super::{
    kept::{Kept, Sent},
    order::{Order, Picture, Repair},
    pieces::cut,
    queue::Queue,
    rate::Rate,
    size::Size,
    wire::{PIECE_HEAD, Piece, ToHost},
};
use bytes::Bytes;
use std::time::{Duration, Instant};

/// How far a picture may be behind the line's own delay before new ones wait.
const BEHIND: Duration = Duration::from_millis(50);

pub struct Sender {
    start: Instant,
    rate: Rate,
    number: u32,
    kept: Kept,
    queue: Queue,
    total: u32,
    /// Newest picture the viewer has told us about, and when it did.
    heard: Option<u32>,
    heard_at: Instant,
    /// Last closed picture and the viewer's count at that point.
    closed: (u32, u32),
    probe: Instant,
    /// The way loses nothing, but may stand still. More than needed only fills it.
    pub sure: bool,
    repair: Option<Repair>,
    repaired: Option<Instant>,
}

impl Sender {
    pub fn new(now: Instant, full: Size, most: u32) -> Self {
        Self {
            start: now,
            rate: Rate::new(now, full, most),
            number: 0,
            kept: Kept::default(),
            queue: Queue::new(now),
            total: 0,
            heard: None,
            heard_at: now,
            closed: (0, 0),
            probe: now,
            sure: false,
            repair: Some(Repair::Key),
            repaired: None,
        }
    }

    /// Ask this when a new picture is on the screen.
    pub fn order(&mut self, now: Instant) -> Order {
        let oldest = self.kept.oldest_after(self.heard);
        let late = self.rate.shortest() + BEHIND;
        let mut skip = oldest.is_some_and(|at| now - at > late)
            || self.queue.is_long() && self.repair.is_none();
        // One now and then finds out if the viewer is back. A full channel stops the sound.
        let wait = Duration::from_millis(if self.sure { 1000 } else { 100 });
        if skip && now - self.heard_at.max(self.probe) > wait {
            self.probe = now;
            skip = false;
        }
        Order {
            skip,
            bitrate: self.rate.video(),
            size: self.rate.size(),
            repair: self.repair,
            loss: self.rate.loss(),
        }
    }

    /// The encoder's answer to the last order. `room` is what fits into a datagram.
    pub fn picture(&mut self, now: Instant, picture: &Picture, room: usize) {
        let length = picture.data.len().max(1);
        let data = length.div_ceil((room - PIECE_HEAD) & !1);
        // Pieces of equal size, without filling. The code for spare ones wants it even.
        let size = length.div_ceil(data).next_multiple_of(2);
        let some = (data as f64 * self.rate.spare()).round() as usize + 1;
        let spare = if self.sure { 0 } else { some };
        let head = Piece {
            picture: self.number,
            base: picture.base,
            index: 0,
            data: data as u16,
            // Enough to replace the whole picture later, without repeating a piece.
            spare: (spare + data) as u16,
            len: picture.data.len() as u32,
            again: false,
        };
        let kept = cut(head, &picture.data, size);
        if picture.base.is_none_or(|b| b + 1 != self.number) {
            // What the viewer lacks from before is of no use any more.
            self.queue.clear();
            self.repair = None;
            self.repaired = Some(now);
        }
        let count = data + spare;
        self.rate.cut(picture.data.len(), count, size + PIECE_HEAD);
        self.total += count as u32;
        self.queue.add(self.number, count);
        let sent = Sent::new(now, self.number, kept, count, self.total);
        self.kept.add(now, sent);
        self.number += 1;
    }

    /// The next datagram, if it is time for one. Call until it returns None.
    pub fn next(&mut self, now: Instant) -> Option<Bytes> {
        loop {
            let (number, index, again) = self.queue.next(now)?;
            let bits = self.kept.piece() as f64 * 8.;
            let step = Duration::from_secs_f64(bits / self.rate.pace());
            let Some(sent) = self.kept.get(number) else {
                continue;
            };
            if !again {
                if sent.first.is_none() {
                    self.queue.begin(now, step);
                    sent.first = Some(now);
                }
                sent.last = now;
            }
            self.queue.left(step);
            return sent.piece(index, again);
        }
    }

    /// When `next` has something again.
    pub fn wake(&self) -> Option<Instant> {
        self.queue.wake()
    }

    pub fn heard(&mut self, now: Instant, message: ToHost, rtt: Duration) {
        self.rate.round_trip(now, rtt);
        match message {
            ToHost::Report {
                picture,
                got,
                once,
                over,
                first,
                last,
                total,
            } => self.report(now, picture, (got, once), over, (first, last), total),
            ToHost::More { .. } if self.sure => {}
            ToHost::More { picture, count } => {
                let spare = self.rate.spare();
                let more = self.kept.get(picture).map(|s| s.more(count, spare));
                for index in more.unwrap_or_default() {
                    self.queue.again(picture, index);
                }
            }
            ToHost::Repair { good } => {
                let next = good.map_or(0, |g| g.wrapping_add(1));
                if self.sure && self.kept.under_way(now, next) {
                    return;
                }
                // The answer to an earlier request is still on its way.
                let wait = rtt + Duration::from_millis(30);
                if self.repaired.is_none_or(|at| now - at > wait) {
                    let recent = good.filter(|g| self.number.wrapping_sub(*g) < 60_000);
                    self.repair = Some(recent.map_or(Repair::Key, Repair::From));
                    // Nothing is under way any more that is worth waiting for.
                    self.heard = self.number.checked_sub(1);
                }
            }
        }
    }

    fn report(
        &mut self,
        now: Instant,
        picture: u32,
        got: (u16, u16),
        over: bool,
        times: (u32, u32),
        total: u32,
    ) {
        if picture < self.number && self.heard.is_none_or(|h| picture > h) {
            self.heard = Some(picture);
        }
        self.heard_at = now;
        let Some(sent) = self.kept.get(picture) else {
            return;
        };
        sent.got(got.0);
        if let Some(trip) = sent.trip(self.start, got, times) {
            self.rate.trip(now, &trip);
        }
        if over && !self.sure && sent.total > self.closed.0 {
            let before = std::mem::replace(&mut self.closed, (sent.total, total));
            let (count, got) = (sent.total - before.0, total.wrapping_sub(before.1));
            self.rate.arrived(now, count, got);
        }
    }
}
