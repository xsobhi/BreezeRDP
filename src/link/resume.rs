//! One end of a session that outlives its connections. Every byte has a number.
//! What the other end has not confirmed is kept, and a new connection goes on
//! where the other end stopped. No clock and no socket in here.
use std::collections::VecDeque;

/// The most that one end may have under way; more from outside is a fault.
pub const MOST: usize = 4 << 20;
/// kind, place, length
pub const HEAD: usize = 11;
pub const PIECE: usize = 8 * 1024;

const DATA: u8 = 1;
const DONE: u8 = 2;
const END: u8 = 3;
const PING: u8 = 4;
const PONG: u8 = 5;

#[derive(Debug, PartialEq)]
pub struct Fault(pub &'static str);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Fault {}

#[derive(Default)]
pub struct Side {
    /// Taken from the program here and not confirmed; the first has number `base`.
    kept: VecDeque<u8>,
    base: u64,
    /// The next number to send on this connection. The end counts as one more byte.
    next: u64,
    ended: bool,
    confirmed_end: bool,
    /// Arrived and not yet given to the program here.
    inbox: VecDeque<u8>,
    got: u64,
    told: u64,
    far_ended: bool,
    ping: bool,
    pong: bool,
}

impl Side {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn waiting(&self) -> usize {
        self.kept.len()
    }

    /// Something is out that the other end has to answer.
    pub fn owed(&self) -> bool {
        self.base < self.next && !self.confirmed_end
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if !self.ended {
            self.kept.extend(bytes);
        }
    }

    pub fn end(&mut self) {
        self.ended = true;
    }

    /// For the program here.
    pub fn take(&mut self, most: usize) -> Vec<u8> {
        let n = most.min(self.inbox.len());
        self.inbox.drain(..n).collect()
    }

    /// The other end's program stopped, and all it sent was handed over.
    pub fn drained(&self) -> bool {
        self.far_ended && self.inbox.is_empty()
    }

    /// Nothing is left to do for either end.
    pub fn over(&self) -> bool {
        self.confirmed_end && self.drained() && self.told == self.got
    }

    /// Where the other end has to go on after a new connection.
    pub fn got(&self) -> u64 {
        self.got
    }

    fn all(&self) -> u64 {
        self.base + self.kept.len() as u64
    }

    /// Handed over, so the other end may forget it and send more.
    fn used(&self) -> u64 {
        let end = self.far_ended && !self.inbox.is_empty();
        self.got - self.inbox.len() as u64 - u64::from(end)
    }

    fn confirm(&mut self, to: u64, limit: u64) -> Result<(), Fault> {
        if to > limit {
            return Err(Fault("confirmed what was never sent"));
        }
        let all = self.all();
        if to > self.base {
            self.kept.drain(..(to.min(all) - self.base) as usize);
            self.base = to.min(all);
        }
        self.confirmed_end |= self.ended && to > all;
        Ok(())
    }

    /// A new connection, over which the other end says how much it has.
    pub fn resume(&mut self, far_got: u64) -> Result<(), Fault> {
        if far_got < self.base {
            return Err(Fault("asks for what is gone"));
        }
        self.confirm(far_got, self.all() + u64::from(self.ended))?;
        self.next = far_got;
        // It learned `got` just now, but not how much of it was handed over.
        self.told = u64::MAX;
        (self.ping, self.pong) = (false, false);
        Ok(())
    }

    pub fn ask(&mut self) {
        self.ping = true;
    }

    /// The next thing to send, if any.
    pub fn write(&mut self, out: &mut Vec<u8>) -> bool {
        let mut put = |kind: u8, place: u64, len: usize| {
            out.push(kind);
            out.extend(place.to_be_bytes());
            out.extend((len as u16).to_be_bytes());
        };
        if std::mem::take(&mut self.ping) {
            put(PING, 0, 0);
        } else if std::mem::take(&mut self.pong) {
            put(PONG, 0, 0);
        } else if self.told != self.used() {
            self.told = self.used();
            put(DONE, self.told, 0);
        } else if self.next < self.all() {
            let from = (self.next - self.base) as usize;
            let n = PIECE.min(self.kept.len() - from);
            put(DATA, self.next, n);
            out.extend(self.kept.range(from..from + n));
            self.next += n as u64;
        } else if self.ended && self.next == self.all() && !self.confirmed_end {
            put(END, self.next, 0);
            self.next += 1;
        } else {
            return false;
        }
        true
    }

    /// How many bytes follow this head.
    pub fn length(head: &[u8; HEAD]) -> Result<usize, Fault> {
        let n = u16::from_be_bytes([head[9], head[10]]) as usize;
        match (head[0], n) {
            (DATA, 1..=PIECE) | (DONE..=PONG, 0) => Ok(n),
            _ => Err(Fault("not our language")),
        }
    }

    pub fn read(&mut self, head: &[u8; HEAD], body: &[u8]) -> Result<(), Fault> {
        let place = u64::from_be_bytes(head[1..9].try_into().unwrap());
        match head[0] {
            DATA | END if place != self.got || self.far_ended => {
                return Err(Fault("a gap or a repeat"));
            }
            DATA if self.inbox.len() + body.len() > MOST => return Err(Fault("too much at once")),
            DATA => {
                self.inbox.extend(body);
                self.got += body.len() as u64;
            }
            END => (self.far_ended, self.got) = (true, self.got + 1),
            DONE => self.confirm(place, self.next)?,
            PING => self.pong = true,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
