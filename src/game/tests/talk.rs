//! Mouse and keys over lines that lose, delay and turn packets around.
use super::synthetic::ms;
use crate::game::{
    talk::Talk,
    word::{Hint, Pad, Word},
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::time::{Duration, Instant};

fn all() -> Vec<Word> {
    let pad = Pad {
        buttons: 0x8001,
        triggers: [7, 255],
        sticks: [i16::MIN, -1, 0, i16::MAX],
    };
    vec![
        Word::Key {
            code: 0xe048,
            down: true,
        },
        Word::Button {
            which: 4,
            down: false,
        },
        Word::Wheel {
            upright: true,
            units: -120,
        },
        Word::Slide { x: -300, y: 5 },
        Word::Place { x: 65535, y: 1 },
        Word::Pad {
            which: 3,
            state: Some(pad),
        },
        Word::Pad {
            which: 3,
            state: None,
        },
        Word::LetGo,
        Word::Sound(true),
        Word::Pointer { hidden: true },
        Word::Rumble {
            which: 1,
            heavy: 2,
            light: 3,
        },
        Word::Hint(Hint::NoPadDriver),
    ]
}

#[test]
fn words_come_back_as_they_were() {
    let mut bytes = Vec::new();
    all().iter().for_each(|word| word.write(&mut bytes));
    let mut rest = &bytes[..];
    let read: Vec<_> = std::iter::from_fn(|| Word::read(&mut rest)).collect();
    assert_eq!(read, all());
    // Cut off or made up: no word, and no panic.
    for word in all() {
        let mut bytes = Vec::new();
        word.write(&mut bytes);
        assert!(bytes.len() <= 14);
        assert_eq!(Word::read(&mut &bytes[..bytes.len() - 1]), None);
    }
    let chance = &mut StdRng::seed_from_u64(1);
    let mut talk = Talk::new(Instant::now());
    for _ in 0..100_000 {
        let bytes: Vec<u8> = (0..chance.random_range(0..40))
            .map(|_| chance.random())
            .collect();
        talk.hear(Instant::now(), &bytes);
    }
}

/// A thousand moves a second with a key now and then, 40 ms there and back.
/// Returns what was said, what was heard, and how long the keys took.
fn play(lost: f64, seconds: u64) -> (Vec<Word>, Vec<Word>, Vec<Duration>, usize) {
    let chance = &mut StdRng::seed_from_u64(2);
    let start = Instant::now();
    let (mut viewer, mut host) = (Talk::new(start), Talk::new(start));
    let mut lines: [Vec<(Instant, Vec<u8>)>; 2] = Default::default();
    let (mut said, mut heard) = (Vec::new(), Vec::new());
    let (mut pressed, mut delays) = (Vec::new(), Vec::new());
    let mut packets = 0;
    for step in 0..(seconds + 1) * 2000 {
        let now = start + Duration::from_micros(step * 500);
        if step < seconds * 2000 {
            if step % 2 == 0 {
                viewer.say(Word::Slide { x: 1, y: -1 });
            }
            if step % 61 == 0 {
                let word = Word::Key {
                    code: (step / 61 % 100 + 1) as u16,
                    down: step % 122 == 0,
                };
                viewer.say(word);
                said.push(word);
                pressed.push(now);
            }
        }
        for (side, line) in [&mut viewer, &mut host].into_iter().zip(&mut lines) {
            while let Some(packet) = side.next(now) {
                packets += 1;
                if !chance.random_bool(lost) {
                    let late = Duration::from_micros(chance.random_range(20_000..23_000));
                    line.push((now + late, packet));
                }
            }
        }
        for (to, line) in [(1, 0), (0, 1)] {
            for (_, packet) in lines[line].extract_if(.., |p| p.0 <= now) {
                if to == 0 {
                    assert!(viewer.hear(now, &packet).is_empty());
                    continue;
                }
                for word in host.hear(now, &packet) {
                    if matches!(word, Word::Key { .. }) {
                        delays.push(now - pressed[delays.len()]);
                    }
                    heard.push(word);
                }
            }
        }
    }
    delays.sort();
    (said, heard, delays, packets)
}

#[test]
fn nothing_is_lost_doubled_or_late() {
    for (lost, seconds) in [(0., 20), (0.01, 60), (0.2, 60)] {
        let (said, heard, delays, packets) = play(lost, seconds);
        let keys = |w: &&Word| matches!(w, Word::Key { .. });
        assert_eq!(heard.iter().filter(keys).copied().collect::<Vec<_>>(), said);
        let moved = heard.iter().filter_map(|w| match w {
            Word::Slide { x, .. } => Some(i64::from(*x)),
            _ => None,
        });
        assert_eq!(moved.sum::<i64>(), seconds as i64 * 1000);
        let at = |percent: usize| delays[(delays.len() - 1) * percent / 100];
        println!(
            "lost {lost}: {:?} {:?} {:?}, {packets}",
            at(50),
            at(99),
            at(100)
        );
        // The line itself takes 20 to 23 ms.
        assert!(at(99) < ms(if lost > 0.1 { 36. } else { 26. }));
        assert!(at(100) < ms(if lost > 0.1 { 50. } else { 32. }));
        // The mouse alone does not fill a slow line.
        assert!(packets < (seconds as usize + 1) * 1000, "{packets}");
    }
}

#[test]
fn a_long_silence_ends_with_everything_in_order() {
    let start = Instant::now();
    let (mut viewer, mut host) = (Talk::new(start), Talk::new(start));
    let mut said = Vec::new();
    for i in 0..1000 {
        let word = Word::Key {
            code: i % 100 + 1,
            down: i % 2 == 0,
        };
        viewer.say(word);
        said.push(word);
        // Into the void.
        let packet = viewer.next(start + ms(3.) * u32::from(i));
        assert!(packet.is_none_or(|p| p.len() < 1100));
    }
    let mut now = start + ms(4000.);
    let mut heard = Vec::new();
    for _ in 0..200 {
        now += ms(5.);
        if let Some(packet) = viewer.next(now) {
            heard.extend(host.hear(now, &packet));
        }
        if let Some(packet) = host.next(now) {
            viewer.hear(now, &packet);
        }
    }
    assert_eq!(heard, said);
    // Nothing to say is said ten times a second.
    let quiet = (0..1000).filter(|i| viewer.next(now + ms(f64::from(*i))).is_some());
    assert!((8..13).contains(&quiet.count()));
}
