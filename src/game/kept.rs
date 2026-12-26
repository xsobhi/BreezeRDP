//! Pictures that went out, kept for a moment in case the viewer lacks something.
use super::{
    rate::AROUND,
    trips::Trip,
    wire::{PIECE_HEAD, Piece},
};
use bytes::Bytes;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const KEEP: Duration = Duration::from_secs(1);

pub struct Sent {
    pub number: u32,
    /// Data pieces, then spare ones.
    pieces: Vec<Bytes>,
    /// How many went out with the picture, and the next to send on request.
    count: usize,
    next: usize,
    pub first: Option<Instant>,
    pub last: Instant,
    /// Pieces sent up to and including this picture, without repeats.
    pub total: u32,
    /// The viewer could put it together.
    whole: bool,
}

impl Sent {
    pub fn new(now: Instant, number: u32, pieces: Vec<Bytes>, count: usize, total: u32) -> Self {
        Self {
            number,
            pieces,
            count,
            next: count,
            first: None,
            last: now,
            total,
            whole: false,
        }
    }

    pub fn piece(&self, index: usize, again: bool) -> Option<Bytes> {
        let piece = &self.pieces[index];
        if !again {
            return Some(piece.clone());
        }
        let mut head = Piece::read(piece)?;
        head.again = true;
        Some([&head.head()[..], &piece[PIECE_HEAD..]].concat().into())
    }

    /// The viewer has `got` pieces of it.
    pub fn got(&mut self, got: u16) {
        // Beside those that went out there is one spare piece for each of data.
        self.whole |= usize::from(got) >= self.pieces.len() - self.count;
    }

    /// Which pieces to send when `wanted` are missing (0: all). `spare`: share on top.
    pub fn more(&mut self, wanted: u16, spare: f64) -> Vec<usize> {
        let most = self.pieces.len() - self.count;
        let wanted = if wanted == 0 { most } else { wanted.into() };
        let extra = (wanted as f64 * spare).ceil() as usize + 1;
        let next = |at: &mut usize| std::mem::replace(at, (*at + 1) % self.pieces.len());
        (0..(wanted + extra).min(most))
            .map(|_| next(&mut self.next))
            .collect()
    }

    /// The viewer has `got` pieces, `once` of them at `first` on its clock, the end at `last`.
    pub fn trip(
        &self,
        start: Instant,
        (got, once): (u16, u16),
        (first, last): (u32, u32),
    ) -> Option<Trip> {
        let left = self.first?;
        let piece = self.pieces[0].len() + AROUND;
        Some(Trip {
            picture: self.number,
            delay: first.wrapping_sub((left - start).as_micros() as u32),
            end: last,
            at_once: usize::from(once) * piece,
            bytes: usize::from(got.checked_sub(once)?) * piece,
            sending: self.last - left,
            arriving: Duration::from_micros(last.wrapping_sub(first).into()),
        })
    }
}

#[derive(Default)]
pub struct Kept(VecDeque<Sent>);

impl Kept {
    pub fn add(&mut self, now: Instant, sent: Sent) {
        self.0.push_back(sent);
        while self.0.front().is_some_and(|s| now - s.last > KEEP) {
            self.0.pop_front();
        }
    }

    pub fn get(&mut self, number: u32) -> Option<&mut Sent> {
        self.0.iter_mut().find(|s| s.number == number)
    }

    /// Only late, if the way loses nothing.
    pub fn under_way(&mut self, now: Instant, number: u32) -> bool {
        (self.get(number)).is_some_and(|s| !s.whole && now - s.last < KEEP)
    }

    /// When the first picture after `number` left.
    pub fn oldest_after(&self, number: Option<u32>) -> Option<Instant> {
        let after = |s: &&Sent| number.is_none_or(|n| s.number > n);
        self.0.iter().find(after)?.first
    }

    /// Bytes of a datagram at present.
    pub fn piece(&self) -> usize {
        self.0.back().map_or(1200, |s| s.pieces[0].len())
    }
}
