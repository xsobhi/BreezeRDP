//! Words arrive all, once and in order, without waiting for anything lost: each
//! packet repeats every word that the other side has not confirmed yet, so the
//! next packet makes up for the last. Has no clock and no socket.
use super::{wire::TALK, word::Word};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A mouse reports up to 8000 times a second. This is often enough.
const GAP: Duration = Duration::from_millis(2);
/// How soon to repeat what is not confirmed. Doubles each time.
const AGAIN: Duration = Duration::from_millis(8);
const AGAIN_MOST: Duration = Duration::from_millis(32);
/// How long a confirmation may wait for words that take it along.
const CONFIRM: Duration = Duration::from_millis(4);
/// Something is sent this often in any case, so that silence means trouble.
const ALIVE: Duration = Duration::from_millis(100);
/// Bytes of words in one packet. Fits every line that QUIC accepts.
const ROOM: usize = 1000;
/// The longest word, a gamepad's state.
const LONGEST: usize = 14;
const HEAD: usize = 9;

pub struct Talk {
    /// Number of the first word in `open`.
    first: u32,
    /// Sent, but not confirmed.
    open: VecDeque<Word>,
    /// Not sent yet, so they can still be put together.
    fresh: VecDeque<Word>,
    sent: Instant,
    again: Duration,
    /// How many words of the other side have come in.
    heard: u32,
    heard_at: Instant,
    owes: Option<Instant>,
}

fn write(words: impl IntoIterator<Item = Word>) -> Vec<u8> {
    let mut out = Vec::new();
    words.into_iter().for_each(|word| word.write(&mut out));
    out
}

/// One word that says the same as these two in a row, for what was not sent yet.
fn both(last: Word, next: Word) -> Option<Word> {
    match (last, next) {
        (Word::Place { .. }, Word::Place { .. }) => Some(next),
        (
            Word::Slide { x, y },
            Word::Slide {
                x: more_x,
                y: more_y,
            },
        ) => Some(Word::Slide {
            x: x.checked_add(more_x)?,
            y: y.checked_add(more_y)?,
        }),
        // A button that was pressed in between must not get lost.
        (
            Word::Pad {
                which,
                state: Some(old),
            },
            Word::Pad {
                which: same,
                state: Some(new),
            },
        ) => (which == same && old.buttons == new.buttons).then_some(next),
        (Word::Rumble { which, .. }, Word::Rumble { which: same, .. }) => {
            (which == same).then_some(next)
        }
        _ => None,
    }
}

impl Talk {
    pub fn new(now: Instant) -> Self {
        Self {
            first: 0,
            open: VecDeque::new(),
            fresh: VecDeque::new(),
            sent: now,
            again: AGAIN,
            heard: 0,
            heard_at: now,
            owes: None,
        }
    }

    pub fn say(&mut self, word: Word) {
        let one = self.fresh.back().and_then(|last| both(*last, word));
        if one.is_some() {
            self.fresh.pop_back();
        }
        self.fresh.push_back(one.unwrap_or(word));
    }

    /// When to call `next` again if nothing else happens.
    pub fn wake(&self) -> Instant {
        let mut at = self.sent + ALIVE;
        if !self.open.is_empty() {
            at = at.min(self.sent + self.again);
        }
        // More than one packet full is under way: the repeats go on, new ones wait.
        if !self.fresh.is_empty() && self.room() >= LONGEST {
            let moves = |w: &Word| matches!(w, Word::Slide { .. } | Word::Place { .. });
            let wait = if self.fresh.iter().all(moves) {
                GAP
            } else {
                Duration::ZERO
            };
            at = at.min(self.sent + wait);
        }
        self.owes.map_or(at, |since| at.min(since + CONFIRM))
    }

    /// For words that are not under way yet.
    fn room(&self) -> usize {
        ROOM.saturating_sub(write(self.open.iter().copied()).len())
    }

    /// The packet to send now, if any.
    pub fn next(&mut self, now: Instant) -> Option<Vec<u8>> {
        if now < self.wake() {
            return None;
        }
        let mut room = self.room();
        let before = self.open.len();
        while let Some(word) = self.fresh.front() {
            let size = write([*word]).len();
            if size > room {
                break;
            }
            room -= size;
            self.open.extend(self.fresh.pop_front());
        }
        self.again = if self.open.len() > before {
            AGAIN
        } else {
            (self.again * 2).min(AGAIN_MOST)
        };
        self.sent = now;
        self.owes = None;
        let mut out = vec![TALK];
        out.extend(self.heard.to_le_bytes());
        out.extend(self.first.to_le_bytes());
        out.extend(write(self.open.iter().copied()));
        Some(out)
    }

    /// The new words in a packet from the other side.
    pub fn hear(&mut self, now: Instant, packet: &[u8]) -> Vec<Word> {
        let Some((head, mut rest)) = packet.split_at_checked(HEAD) else {
            return Vec::new();
        };
        let four = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| head[at + i]));
        let (confirmed, mut number) = (four(1), four(5));
        self.heard_at = now;
        let known = confirmed.saturating_sub(self.first) as usize;
        if known > 0 && known <= self.open.len() {
            self.open.drain(..known);
            self.first = confirmed;
            self.again = AGAIN;
        }
        if !rest.is_empty() {
            self.owes.get_or_insert(now);
        }
        let mut new = Vec::new();
        while let Some(word) = Word::read(&mut rest) {
            if number == self.heard {
                self.heard += 1;
                new.push(word);
            }
            number = number.saturating_add(1);
        }
        new
    }

    /// Since when nothing has come from the other side.
    pub fn quiet_since(&self) -> Instant {
        self.heard_at
    }
}
