//! What the viewer does when its decoder can make nothing of the pictures.
use crate::game::{
    pieces::cut,
    recv::Receiver,
    wire::{Piece, ToHost},
};
use std::time::{Duration, Instant};

#[test]
fn a_decoder_that_lost_the_thread_gets_a_key_picture() {
    let start = Instant::now();
    let mut receiver = Receiver::new(start);
    let mut now = start;
    let mut take = |receiver: &mut Receiver, number: u32, base: Option<u32>| {
        now += Duration::from_millis(16);
        let head = Piece {
            picture: number,
            base,
            index: 0,
            data: 1,
            spare: 2,
            len: 100,
            again: false,
        };
        for piece in cut(head, &[number as u8; 100], 100) {
            receiver.piece(now, piece);
        }
        receiver.tick(now, Duration::from_millis(10));
        let asked: Vec<_> = std::iter::from_fn(|| receiver.message())
            .filter(|m| matches!(m, ToHost::Repair { .. }))
            .collect();
        (receiver.picture().map(|p| p.number), asked)
    };
    assert_eq!(take(&mut receiver, 0, None), (Some(0), vec![]));
    assert_eq!(take(&mut receiver, 1, Some(0)), (Some(1), vec![]));
    receiver.refuse();
    // Whole pictures, but of no use to it. Asked once per round trip.
    let help = ToHost::Repair { good: None };
    assert_eq!(take(&mut receiver, 2, Some(1)), (None, vec![help]));
    assert_eq!(take(&mut receiver, 3, Some(2)), (None, vec![]));
    assert_eq!(take(&mut receiver, 4, None), (Some(4), vec![]));
    assert_eq!(take(&mut receiver, 5, Some(4)), (Some(5), vec![]));
}
