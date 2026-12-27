use super::*;

/// A small generator, so a failure can be run again.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
}

/// Passes at most `n` bytes of the wire on, and only whole messages count.
fn deliver(wire: &mut Vec<u8>, n: usize, to: &mut Side) {
    let mut at = 0;
    while at + HEAD <= n.min(wire.len()) {
        let head: [u8; HEAD] = wire[at..at + HEAD].try_into().unwrap();
        let len = Side::length(&head).unwrap();
        if at + HEAD + len > n.min(wire.len()) {
            break;
        }
        to.read(&head, &wire[at + HEAD..at + HEAD + len]).unwrap();
        at += HEAD + len;
    }
    wire.drain(..at);
}

#[test]
fn every_byte_once_through_any_breaks() {
    for seed in 0..400 {
        let mut dice = Dice(seed);
        let mut side = [Side::new(), Side::new()];
        let text: [Vec<u8>; 2] = [0, 1].map(|s| {
            (0..60_000 + s * 9_000)
                .map(|i| (i * 7 + i / 251 + s) as u8)
                .collect()
        });
        let (mut put, mut seen) = ([0; 2], [Vec::new(), Vec::new()]);
        let mut wire = [Vec::new(), Vec::new()];
        let mut steps = 0;
        while !(side[0].over() && side[1].over()) {
            steps += 1;
            assert!(steps < 200_000, "seed {seed} never ends");
            let s = dice.roll(2);
            match dice.roll(40) {
                // The line breaks: all that is under way is lost, both ways.
                0 => {
                    wire = [Vec::new(), Vec::new()];
                    let got = [side[0].got(), side[1].got()];
                    side[0].resume(got[1]).unwrap();
                    side[1].resume(got[0]).unwrap();
                }
                1..=12 => {
                    let n = dice.roll(5000).min(text[s].len() - put[s]);
                    side[s].push(&text[s][put[s]..put[s] + n]);
                    put[s] += n;
                    if put[s] == text[s].len() {
                        side[s].end();
                    }
                }
                13..=22 => {
                    side[s].write(&mut wire[s]);
                }
                23..=32 => {
                    let n = dice.roll(20_000);
                    deliver(&mut wire[s], n, &mut side[1 - s]);
                }
                33 => side[s].ask(),
                _ => {
                    let n = dice.roll(9000);
                    let part = side[s].take(n);
                    seen[s].extend(part);
                }
            }
        }
        assert!(seen[0] == text[1] && seen[1] == text[0], "seed {seed}");
        assert_eq!(side[0].waiting() + side[1].waiting(), 0);
    }
}

fn head(kind: u8, place: u64, len: u16) -> [u8; HEAD] {
    let mut h = [kind; HEAD];
    h[1..9].copy_from_slice(&place.to_be_bytes());
    h[9..].copy_from_slice(&len.to_be_bytes());
    h
}

#[test]
fn lies_are_refused() {
    let mut a = Side::new();
    a.push(b"hello");
    a.write(&mut Vec::new());
    a.write(&mut Vec::new());
    assert!(a.resume(6).is_err(), "more than there ever was");
    assert!(a.read(&head(DONE, 6, 0), &[]).is_err());
    a.read(&head(DONE, 3, 0), &[]).unwrap();
    assert!(a.resume(2).is_err(), "already forgotten");
    assert!(a.read(&head(DATA, 1, 1), b"x").is_err(), "a gap");
    a.read(&head(DATA, 0, 1), b"x").unwrap();
    assert!(a.read(&head(DATA, 0, 1), b"x").is_err(), "a repeat");
    a.read(&head(END, 1, 0), &[]).unwrap();
    assert!(a.read(&head(DATA, 2, 1), b"x").is_err(), "after the end");
    for bad in [
        head(0, 0, 0),
        head(6, 0, 0),
        head(DATA, 0, 0),
        head(DATA, 0, 8193),
        head(PING, 0, 1),
    ] {
        assert!(Side::length(&bad).is_err());
    }
}

#[test]
fn only_what_was_handed_over_is_confirmed() {
    let mut a = Side::new();
    a.read(&head(DATA, 0, 3), b"abc").unwrap();
    a.read(&head(END, 3, 0), &[]).unwrap();
    assert_eq!((a.got(), a.used()), (4, 0));
    a.take(2);
    assert_eq!((a.used(), a.drained()), (2, false));
    a.take(2);
    assert_eq!((a.used(), a.drained()), (4, true));
}

#[test]
fn a_flood_is_cut_off() {
    let (mut a, piece) = (Side::new(), [0; PIECE]);
    let fits = (MOST / PIECE) as u64;
    for i in 0..fits {
        a.read(&head(DATA, i * PIECE as u64, PIECE as u16), &piece)
            .unwrap();
    }
    assert!(
        a.read(&head(DATA, fits * PIECE as u64, PIECE as u16), &piece)
            .is_err()
    );
}
