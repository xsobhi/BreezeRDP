//! Sound over lines with loss and jitter, between clocks that differ.
use crate::game::{
    ear::{Decode, Ear},
    sound::{Cutter, PIECE, RATE, Sound},
};
use rand::{Rng, SeedableRng, rngs::StdRng};

/// A ramp instead of sound: each sample is its own number. Made up ones are -1.
struct Ramp;
impl Decode for Ramp {
    fn piece(&mut self, data: Option<&[u8]>, out: &mut [f32]) {
        let start = data.map(|d| u32::from_le_bytes(d.try_into().unwrap()));
        for (i, pair) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *pair = [start.map_or(-1., |s| (s * PIECE as u32 + i as u32) as f32); 2];
        }
    }
}

#[derive(Debug)]
struct Heard {
    /// Per second: how far the sound is behind, in ms, on average.
    behind: Vec<f32>,
    /// Pieces that were made up or silent after the start, in ms.
    gaps: f32,
}

/// `drift`: how much faster the host's clock runs. `late`: extra ms of a piece.
fn play(seconds: u32, lost: f64, drift: f64, late: impl Fn(u32, &mut StdRng) -> f64) -> Heard {
    let chance = &mut StdRng::seed_from_u64(4);
    let mut ear = Ear::new(Ramp);
    let piece_ms = 10. / (1. + drift);
    let mut packets: Vec<(f64, Vec<u8>)> = (0..seconds * 100)
        .filter_map(|n| {
            let (data, before) = (n.to_le_bytes(), n.saturating_sub(1).to_le_bytes());
            let packet = Sound {
                number: n,
                first: n == 0,
                data: &data,
                before: &before,
            };
            let at = f64::from(n) * piece_ms + late(n, chance);
            (!chance.random_bool(lost)).then(|| (at, packet.write()))
        })
        .collect();
    packets.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut packets = packets.into_iter().peekable();
    let (mut behind, mut gaps, mut sums) = (Vec::new(), 0., Vec::new());
    for turn in 0..seconds * 100 - 10 {
        let now = f64::from(turn) * 10. + 3.;
        while let Some((_, packet)) = packets.next_if(|p| p.0 <= now) {
            ear.hear(&Sound::read(&packet).unwrap());
        }
        let mut out = [[0.; 2]; PIECE];
        ear.fill(&mut out);
        // The host plays this one at the same moment.
        let live = (now / piece_ms * PIECE as f64) as f32;
        if turn > 20 {
            gaps += out.iter().filter(|s| s[0] <= 0.).count() as f32 / 48.;
            sums.extend((out[0][0] > 0.).then(|| (live - out[0][0]) / 48.));
        }
        if turn % 100 == 99 {
            behind.push(sums.iter().sum::<f32>() / sums.len().max(1) as f32);
            sums.clear();
        }
    }
    Heard { behind, gaps }
}

#[test]
fn a_good_line_adds_little_delay() {
    let heard = play(60, 0., 0., |_, _| 0.);
    assert_eq!(heard.gaps, 0.);
    assert!(
        heard.behind.iter().all(|b| (10. ..32.).contains(b)),
        "{heard:?}"
    );
}

#[test]
fn single_losses_are_not_heard() {
    let heard = play(60, 0.01, 0., |_, _| 0.);
    // Two in a row now and then: 60 seconds have 6000 pieces.
    assert!(heard.gaps <= 40., "{heard:?}");
    assert!(heard.behind.iter().all(|b| *b < 40.), "{heard:?}");
}

#[test]
fn clocks_that_differ_do_not_pile_up() {
    for drift in [-0.0003, 0.0003] {
        let heard = play(300, 0., drift, |_, _| 0.);
        assert_eq!(heard.gaps, 0., "{drift}");
        assert!(
            heard.behind.iter().all(|b| (5. ..40.).contains(b)),
            "{heard:?}"
        );
    }
}

#[test]
fn jitter_makes_it_keep_more_ready() {
    let heard = play(60, 0., 0., |_, c| c.random_range(0. ..25.));
    println!("{heard:?}");
    assert!(heard.gaps < 400., "{}", heard.gaps);
    assert!(heard.behind.iter().all(|b| *b < 70.));
}

#[test]
fn an_outage_leaves_no_delay_behind() {
    // Pieces 1000 to 1040 all come when the line is back.
    let heard = play(30, 0., 0., |n, _| match n {
        1000..1040 => f64::from(1040 - n) * 10.,
        _ => 0.,
    });
    println!("{heard:?}");
    assert!(heard.behind[13..].iter().all(|b| *b < 60.), "{heard:?}");
    assert!((300. ..500.).contains(&heard.gaps), "{}", heard.gaps);
}

#[test]
fn silence_is_not_sent() {
    let mut cutter = Cutter::default();
    let mut sent = Vec::new();
    let mut add = |value: f32, ms: usize| {
        // As the speakers' parts come: not in pieces of our size.
        for part in vec![value; ms * 96].chunks(882) {
            cutter.add(part, |piece, first| {
                assert_eq!(piece.len(), PIECE * 2);
                sent.push(first);
            });
        }
        std::mem::take(&mut sent)
    };
    assert_eq!(add(0., 1000).len(), 0);
    let loud = add(0.5, 1000);
    assert!(
        loud[0] && loud[1..].iter().all(|f| !f),
        "only the first one"
    );
    assert!((99..=101).contains(&loud.len()));
    assert!((48..=51).contains(&add(0., 5000).len()));
    assert!(add(0.5, 20)[0]);
    assert_eq!(RATE as usize, PIECE * 100);
}
