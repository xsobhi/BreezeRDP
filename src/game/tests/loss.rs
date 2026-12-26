//! What happens when pieces do not arrive.
use super::synthetic::{FULL, Synthetic, ms};
use crate::game::{
    order::Picture,
    recv::Receiver,
    send::Sender,
    wire::{Piece, ToHost},
};
use bytes::Bytes;
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::time::{Duration, Instant};

const RTT: Duration = Duration::from_millis(20);

#[test]
fn nonsense_from_the_line_is_ignored() {
    let chance = &mut StdRng::seed_from_u64(3);
    let now = Instant::now();
    let mut receiver = Receiver::new(now);
    let mut sender = Sender::new(now, FULL, 20_000_000);
    for i in 0..200_000u32 {
        let length = chance.random_range(0..60);
        let mut bytes: Vec<u8> = (0..length).map(|_| chance.random()).collect();
        if let Some(kind) = bytes.first_mut() {
            *kind %= 7;
        }
        if let Some(message) = ToHost::read(&bytes) {
            sender.heard(now, message, RTT);
        }
        receiver.piece(now + Duration::from_micros(i.into()), bytes.into());
    }
}

/// The pieces that leave with one picture, and the sender to ask for more.
fn sent(bytes: usize) -> (Sender, Vec<Bytes>, Instant) {
    let now = Instant::now();
    let mut sender = Sender::new(now, FULL, 20_000_000);
    let mut picture = Synthetic::new(false).picture(&sender.order(now), Duration::ZERO);
    picture.data.resize(bytes, 0);
    for (i, b) in picture.data.iter_mut().enumerate().skip(12) {
        *b = i as u8;
    }
    sender.picture(now, &picture, 1200);
    let pieces = leaving(&mut sender, now);
    (sender, pieces, now + ms(200.))
}

/// Everything that leaves within 200 ms from `now`.
fn leaving(sender: &mut Sender, now: Instant) -> Vec<Bytes> {
    let mut out = Vec::new();
    for tick in 0..800 {
        while let Some(piece) = sender.next(now + ms(0.25) * tick) {
            out.push(piece);
        }
    }
    out
}

#[test]
fn any_pieces_make_the_picture() {
    let chance = &mut StdRng::seed_from_u64(5);
    for bytes in [12, 1182, 1183, 40_000, 400_000] {
        let (_, all, now) = sent(bytes);
        let data = usize::from(Piece::read(&all[0]).unwrap().data);
        assert_eq!(data, bytes.div_ceil(1182));
        assert!(all.len() > data, "no spare piece");
        for _ in 0..20 {
            let mut some = all.clone();
            while some.len() > data {
                some.remove(chance.random_range(0..some.len()));
            }
            let mut receiver = Receiver::new(now);
            let last = some.pop();
            some.into_iter().for_each(|p| receiver.piece(now, p));
            assert!(receiver.picture().is_none(), "one piece short");
            receiver.piece(now, last.unwrap());
            Synthetic::check(&receiver.picture().unwrap());
        }
    }
}

#[test]
fn asks_for_what_is_missing_then_for_a_repair() {
    let (mut sender, all, now) = sent(40_000);
    let mut receiver = Receiver::new(now);
    all[..20]
        .iter()
        .for_each(|p| receiver.piece(now, p.clone()));
    receiver.tick(now + ms(3.), RTT);
    let said = |r: &mut Receiver| -> Vec<ToHost> {
        std::iter::from_fn(|| r.message())
            .filter(|m| !matches!(m, ToHost::Report { .. }))
            .collect()
    };
    assert_eq!(said(&mut receiver), [], "too early");
    receiver.tick(now + ms(5.), RTT);
    receiver.tick(now + ms(6.), RTT);
    let more = ToHost::More {
        picture: 0,
        count: 14,
    };
    assert_eq!(said(&mut receiver), [more]);
    // Still nothing after more than a round trip: once again, then give up.
    receiver.tick(now + ms(40.), RTT);
    assert_eq!(said(&mut receiver), [more]);
    receiver.tick(now + ms(56.), RTT);
    assert_eq!(said(&mut receiver), [ToHost::Repair { good: None }]);
    // The answer still helps if it comes after all.
    sender.heard(now, more, RTT);
    let answers = leaving(&mut sender, now);
    assert!((15..20).contains(&answers.len()), "{}", answers.len());
    let late = now + ms(60.);
    answers.into_iter().for_each(|p| receiver.piece(late, p));
    Synthetic::check(&receiver.picture().unwrap());
    receiver.tick(now + ms(200.), RTT);
    assert_eq!(said(&mut receiver), []);
}

#[test]
fn goes_on_from_the_last_good_picture() {
    let start = Instant::now();
    let mut sender = Sender::new(start, FULL, 20_000_000);
    let mut receiver = Receiver::new(start);
    let mut shown = Vec::new();
    // 0 key, 1 arrives, 2 is lost, 3 builds on 2, 4 on 1.
    for (number, base) in [None, Some(0), Some(1), Some(2), Some(1)]
        .iter()
        .enumerate()
    {
        let now = start + ms(200.) * number as u32;
        let picture = Picture {
            base: *base,
            data: vec![number as u8; 30_000],
        };
        sender.picture(now, &picture, 1200);
        for piece in leaving(&mut sender, now) {
            if number != 2 {
                receiver.piece(now, piece);
            }
        }
        while let Some(whole) = receiver.picture() {
            assert_eq!(whole.data, vec![whole.number as u8; 30_000]);
            shown.push(whole.number);
        }
    }
    assert_eq!(shown, [0, 1, 4]);
}

#[test]
fn packets_may_overtake_each_other() {
    let start = Instant::now();
    let mut sender = Sender::new(start, FULL, 20_000_000);
    let mut encoder = Synthetic::new(false);
    let mut pieces = Vec::new();
    for number in 0..3 {
        let now = start + ms(200.) * number;
        let picture = encoder.picture(&sender.order(now), Duration::ZERO);
        sender.picture(now, &picture, 1200);
        pieces.extend(leaving(&mut sender, now));
    }
    let mut receiver = Receiver::new(start);
    pieces.reverse();
    pieces.into_iter().for_each(|p| receiver.piece(start, p));
    let shown = std::iter::from_fn(|| receiver.picture());
    assert_eq!(shown.map(|w| w.number).collect::<Vec<_>>(), [0, 1, 2]);
}

#[test]
fn a_channel_that_stands_still_is_not_filled() {
    let (zero, mut encoder) = (Instant::now(), Synthetic::new(false));
    let mut sender = Sender::new(zero, FULL, 20_000_000);
    sender.sure = true;
    let sent = (0..5000).step_by(16).filter(|ms| {
        let at = Duration::from_millis(*ms);
        let order = sender.order(zero + at);
        if !order.skip {
            sender.picture(zero + at, &encoder.picture(&order, at), 1200);
            while sender.next(zero + at).is_some() {}
        }
        !order.skip
    });
    let sent = sent.count();
    assert!((10..30).contains(&sent), "{sent}");
}
