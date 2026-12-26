//! One picture as pieces: cut on the host, put together on the viewer.
use super::wire::{PIECE_HEAD, Piece, ToHost};
use bytes::Bytes;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// The picture in pieces of `size` bytes, each with its head, spare ones last.
pub fn cut(head: Piece, data: &[u8], size: usize) -> Vec<Bytes> {
    let count = usize::from(head.data);
    let mut out: Vec<Vec<u8>> = Vec::with_capacity(count + usize::from(head.spare));
    let with_head = |index: usize, part: &[u8]| {
        let index = index as u16;
        let mut piece = Vec::with_capacity(PIECE_HEAD + size);
        piece.extend(Piece { index, ..head }.head());
        piece.extend(part);
        piece.resize(PIECE_HEAD + size, 0);
        piece
    };
    for index in 0..count {
        let part = data.chunks(size).nth(index).unwrap_or_default();
        out.push(with_head(index, part));
    }
    let originals = out.iter().map(|p| &p[PIECE_HEAD..]);
    let spare = reed_solomon_simd::encode(count, head.spare.into(), originals)
        .expect("counts and sizes are in range");
    for (index, part) in spare.iter().enumerate() {
        out.push(with_head(count + index, part));
    }
    out.into_iter().map(Bytes::from).collect()
}

/// A picture of which something has arrived.
pub struct Open {
    pub head: Piece,
    pieces: BTreeMap<u16, Bytes>,
    /// Pieces that were not sent again, and when the first and last came.
    got: u16,
    once: u16,
    pub first: Instant,
    pub last: Instant,
    pub whole: bool,
    /// Put together, but the decoder lacks what it builds on.
    pub waiting: Option<Vec<u8>>,
    /// Last report about it, and whether that was the final one.
    pub reported: Instant,
    pub over: bool,
}

impl Open {
    pub fn new(now: Instant, head: Piece) -> Self {
        Self {
            head,
            pieces: BTreeMap::new(),
            got: 0,
            once: 0,
            first: now,
            last: now,
            whole: false,
            waiting: None,
            reported: now,
            over: false,
        }
    }

    /// Ignores pieces that do not fit the ones before.
    pub fn add(&mut self, now: Instant, head: Piece, datagram: Bytes) {
        let same = Piece {
            index: self.head.index,
            again: self.head.again,
            ..head
        };
        let mut lengths = self.pieces.values().map(Bytes::len);
        if same != self.head || lengths.next().is_some_and(|l| l != datagram.len()) {
            return;
        }
        let new = self.pieces.insert(head.index, datagram).is_none();
        if new && !head.again {
            if self.got == 0 {
                self.first = now;
            }
            self.got += 1;
            // Wi-Fi and network cards hand over several at once.
            self.once += u16::from(now - self.first < Duration::from_micros(200));
            self.last = now;
        }
        if !self.whole && self.lacks() == 0 {
            self.waiting = join(&self.head, &self.pieces);
            self.whole = self.waiting.is_some();
        }
    }

    /// Pieces still needed.
    pub fn lacks(&self) -> u16 {
        self.head.data.saturating_sub(self.pieces.len() as u16)
    }

    pub fn report(&self, start: Instant, total: u32) -> ToHost {
        let since = |at: Instant| (at - start).as_micros() as u32;
        ToHost::Report {
            picture: self.head.picture,
            got: self.got,
            once: self.once,
            over: self.over,
            first: since(self.first),
            last: since(self.last),
            total,
        }
    }

    /// Silence that means the rest is not coming: longer on a slow line.
    pub fn pause(&self) -> Duration {
        let steps = u32::from(self.got).saturating_sub(1).max(1);
        ((self.last - self.first) / steps * 3).max(Duration::from_millis(5))
    }
}

/// The picture from any `data` of its pieces. None if the pieces contradict each other.
fn join(head: &Piece, pieces: &BTreeMap<u16, Bytes>) -> Option<Vec<u8>> {
    let count = usize::from(head.data);
    let size = pieces.values().next()?.len() - PIECE_HEAD;
    let mut out = vec![0; count * size];
    let split = pieces.range(..head.data).count();
    for (&index, piece) in pieces.range(..head.data) {
        let at = usize::from(index) * size;
        out[at..at + size].copy_from_slice(&piece[PIECE_HEAD..]);
    }
    if split < count {
        let body =
            |(i, p): (&u16, &Bytes), from: u16| (usize::from(i - from), p.slice(PIECE_HEAD..));
        let restored = reed_solomon_simd::decode(
            count,
            head.spare.into(),
            pieces.range(..head.data).map(|p| body(p, 0)),
            pieces.range(head.data..).map(|p| body(p, head.data)),
        )
        .ok()?;
        for (index, part) in restored {
            out[index * size..][..size].copy_from_slice(&part);
        }
    }
    out.truncate(head.len as usize);
    Some(out)
}
