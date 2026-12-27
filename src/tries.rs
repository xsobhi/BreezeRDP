//! Wrong passwords close sign-in for a while.
use std::time::{Duration, Instant};

/// Wrong passwords in a row before sign-in is closed for a while.
const TRIES: u32 = 5;
const SHUT: Duration = Duration::from_secs(60);
const SHUT_LONGEST: Duration = Duration::from_secs(900);

/// Counts wrong passwords. Whose tries count together is up to whoever keeps
/// it: all of them for a password of its own, or those of one visitor.
#[derive(Default)]
pub struct Tries {
    wrong: u32,
    shut: Option<Instant>,
}

impl Tries {
    pub fn result(&mut self, right: bool, now: Instant) {
        if right {
            *self = Self::default();
            return;
        }
        self.wrong += 1;
        if self.wrong >= TRIES {
            let longer = 1 << (self.wrong - TRIES).min(8);
            self.shut = Some(now + (SHUT * longer).min(SHUT_LONGEST));
        }
    }

    pub fn closed(&self, now: Instant) -> bool {
        self.shut.is_some_and(|until| now < until)
    }
}

#[test]
fn wrong_passwords_close_the_door() {
    let start = Instant::now();
    let mut tries = Tries::default();
    for _ in 1..TRIES {
        tries.result(false, start);
        assert!(!tries.closed(start));
    }
    tries.result(false, start);
    assert!(tries.closed(start) && tries.closed(start + SHUT / 2));
    let later = start + SHUT;
    assert!(!tries.closed(later));
    // Still guessing: closed at once, for longer.
    tries.result(false, later);
    assert!(tries.closed(later + SHUT));
    for _ in 0..40 {
        tries.result(false, later);
    }
    assert!(!tries.closed(later + SHUT_LONGEST));
    tries.result(true, later);
    tries.result(false, later);
    assert!(!tries.closed(later));
}
