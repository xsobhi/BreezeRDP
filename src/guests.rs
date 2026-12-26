//! Who is at the door. Wrong passwords and unfinished sign-ins are counted for
//! each visitor, so that nobody can lock out anybody else.
use crate::session::Tries;
use std::{
    collections::HashMap,
    fmt,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::Notify;

/// Clients that are refused try the same password again by themselves.
const AGAIN: Duration = Duration::from_secs(10);
/// Visitors remembered.
const VISITORS: usize = 4096;
/// Connections at a time that have not signed in: from one visitor, and from
/// all that never did.
const EACH: usize = 4;
const ALL: usize = 32;

/// Whose tries count together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Visitor {
    Address(IpAddr),
    /// The key of a device that came through our tunnel.
    Device([u8; 32]),
}

impl fmt::Display for Visitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => address.fmt(f),
            Self::Device([a, b, c, d, ..]) => {
                write!(f, "device {a:02x}{b:02x}{c:02x}{d:02x}")
            }
        }
    }
}

struct Guest {
    tries: Tries,
    /// The last wrong name and password, as a hash that means nothing elsewhere.
    wrong: Option<([u8; 32], Instant)>,
    /// Somebody signed in from there.
    friend: bool,
    /// The last right code from there: for which key, and when.
    code: Option<([u8; 32], SystemTime)>,
    seen: Instant,
}

struct Waiting {
    id: u64,
    from: Visitor,
    friend: bool,
    cut: Arc<Notify>,
}

#[derive(Default)]
pub struct Guests {
    known: HashMap<Visitor, Guest>,
    /// In the order they came.
    waiting: Vec<Waiting>,
    next: u64,
}

/// What one customer usually has: an IPv4 address or an IPv6 /64.
pub fn home(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => Ipv6Addr::from_bits(v6.to_bits() >> 64 << 64).into(),
        v4 => v4,
    }
}

impl Guests {
    pub fn closed(&self, from: Visitor, now: Instant) -> bool {
        self.known.get(&from).is_some_and(|g| g.tries.closed(now))
    }

    pub fn friend(&self, from: Visitor) -> bool {
        self.known.get(&from).is_some_and(|g| g.friend)
    }

    pub fn code(&self, from: Visitor) -> Option<([u8; 32], SystemTime)> {
        self.known.get(&from)?.code
    }

    pub fn coded(&mut self, from: Visitor, key: [u8; 32], now: SystemTime) {
        if let Some(guest) = self.known.get_mut(&from) {
            guest.code = Some((key, now));
        }
    }

    /// The same wrong password as just before is no new try.
    pub fn repeats(&self, from: Visitor, hash: &[u8; 32], now: Instant) -> bool {
        let last = self.known.get(&from).and_then(|g| g.wrong);
        last.is_some_and(|(wrong, at)| wrong == *hash && now - at < AGAIN)
    }

    pub fn result(&mut self, from: Visitor, hash: [u8; 32], right: bool, now: Instant) {
        if self.known.len() >= VISITORS && !self.known.contains_key(&from) {
            // Who is locked stays so, and friends go last of all.
            let least = |(_, g): &(&Visitor, &Guest)| (g.friend, g.tries.closed(now), g.seen);
            if let Some(gone) = self.known.iter().min_by_key(least).map(|(a, _)| *a) {
                self.known.remove(&gone);
            }
        }
        let guest = self.known.entry(from).or_insert(Guest {
            tries: Tries::default(),
            wrong: None,
            friend: false,
            code: None,
            seen: now,
        });
        guest.seen = now;
        guest.tries.result(right, now);
        guest.friend |= right;
        guest.wrong = (!right).then_some((hash, now));
    }

    /// Whose connection has to end when one more comes from there: the oldest
    /// of a visitor that has too many, never one of a friend for a stranger.
    fn crowded(&self, from: Visitor) -> Option<usize> {
        let count = |a: Visitor| self.waiting.iter().filter(|w| w.from == a).count();
        if count(from) >= EACH {
            return self.waiting.iter().position(|w| w.from == from);
        }
        let strangers = || self.waiting.iter().filter(|w| !w.friend);
        if self.friend(from) || strangers().count() < ALL {
            return None;
        }
        let most = strangers().map(|w| count(w.from)).max()?;
        self.waiting
            .iter()
            .position(|w| !w.friend && count(w.from) == most)
    }
}

/// A place for a connection that has not signed in. Dropping it gives it back.
pub struct Place(Arc<Mutex<Guests>>, u64);

impl Place {
    /// `cut` is told when somebody else needs the place.
    pub fn take(guests: &Arc<Mutex<Guests>>, from: Visitor, cut: Arc<Notify>) -> Self {
        let mut all = guests.lock().unwrap();
        if let Some(i) = all.crowded(from) {
            all.waiting.remove(i).cut.notify_one();
        }
        let (id, friend) = (all.next, all.friend(from));
        all.next += 1;
        all.waiting.push(Waiting {
            id,
            from,
            friend,
            cut,
        });
        Self(guests.clone(), id)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.lock().unwrap().waiting.retain(|w| w.id != self.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(n: u32) -> Visitor {
        Visitor::Address(std::net::Ipv4Addr::from_bits(0x0a00_0000 + n).into())
    }

    #[test]
    fn an_address_locks_only_itself() {
        let (mut guests, now) = (Guests::default(), Instant::now());
        for i in 0..5 {
            assert!(!guests.closed(address(1), now));
            guests.result(address(1), [i; 32], false, now);
        }
        assert!(guests.closed(address(1), now));
        assert!(!guests.closed(address(2), now));
        assert!(guests.repeats(address(1), &[4; 32], now));
        assert!(!guests.repeats(address(2), &[4; 32], now));
        // One customer has a whole /64, and IPv4 may come inside IPv6.
        let at = |a: &str| home(a.parse().unwrap());
        assert_eq!(at("2001:db8:1:2:3::4"), at("2001:db8:1:2:ffff::"));
        assert_ne!(at("2001:db8:1:2::"), at("2001:db8:1:3::"));
        assert_eq!(Visitor::Address(at("::ffff:10.0.0.1")), address(1));
    }

    #[test]
    fn the_table_stays_bounded() {
        let (mut guests, now) = (Guests::default(), Instant::now());
        guests.result(address(0), [0; 32], true, now);
        for i in 0..5 {
            guests.result(address(1), [i; 32], false, now);
        }
        for n in 2..3 * VISITORS as u32 {
            let later = now + Duration::from_millis(n.into());
            guests.result(address(n), [9; 32], false, later);
        }
        assert_eq!(guests.known.len(), VISITORS);
        assert!(guests.friend(address(0)), "a friend was forgotten");
        let later = now + Duration::from_secs(13);
        assert!(guests.closed(address(1), later), "a lock was forgotten");
    }

    #[test]
    fn a_crowd_keeps_no_friend_out() {
        let guests = Arc::new(Mutex::new(Guests::default()));
        let now = Instant::now();
        guests
            .lock()
            .unwrap()
            .result(address(0), [0; 32], true, now);
        let cut = |place: &Place| {
            let all = guests.lock().unwrap();
            !all.waiting.iter().any(|w| w.id == place.1)
        };
        let enter = |n| Place::take(&guests, address(n), Arc::default());
        // Four from one address: the fifth pushes out its own first one.
        let mine: Vec<Place> = (0..5).map(|_| enter(0)).collect();
        assert!(cut(&mine[0]) && !mine[1..].iter().any(cut));
        let greedy: Vec<Place> = (0..3).map(|_| enter(1)).collect();
        let others: Vec<Place> = (2..200).map(enter).collect();
        assert_eq!(guests.lock().unwrap().waiting.len(), EACH + ALL);
        assert!(!mine[1..].iter().any(cut), "a friend had to leave");
        assert!(cut(&greedy[0]) && !cut(&others[197]));
        drop((mine, greedy, others));
        assert!(guests.lock().unwrap().waiting.is_empty());
    }
}
