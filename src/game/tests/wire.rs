//! The format on the line, and who may come in.
use crate::game::{
    Codec,
    head::Head,
    key::{Tickets, VALID},
    ticket::Ticket,
    wire::{Piece, ToHost},
};
use std::time::{Duration, Instant};

#[test]
fn wire_format() {
    let piece = Piece {
        picture: 70_000,
        base: Some(69_990),
        index: 40,
        data: 35,
        spare: 39,
        len: 41_000,
        again: true,
    };
    let mut datagram = piece.head().to_vec();
    // The numbers on the line are fixed: another build must read the same.
    assert_eq!(
        datagram,
        [2, 112, 17, 1, 0, 10, 0, 40, 0, 35, 0, 39, 0, 40, 160, 0, 0]
    );
    datagram.resize(17 + 1180, 0);
    assert_eq!(Piece::read(&datagram), Some(piece));
    for wrong in [
        Piece { index: 74, ..piece },
        Piece { data: 0, ..piece },
        Piece {
            len: 35 * 1180 + 1,
            ..piece
        },
    ] {
        datagram[..17].copy_from_slice(&wrong.head());
        assert_eq!(Piece::read(&datagram), None, "{wrong:?}");
    }
    let report = ToHost::Report {
        picture: 9,
        got: 35,
        once: 3,
        over: true,
        first: 1,
        last: u32::MAX,
        total: 7,
    };
    let more = ToHost::More {
        picture: 9,
        count: 3,
    };
    let repairs = [Some(8), None].map(|good| ToHost::Repair { good });
    for message in [report, more, repairs[0], repairs[1]] {
        let bytes = message.write();
        assert_eq!(ToHost::read(&bytes), Some(message));
        assert_eq!(ToHost::read(&bytes[..bytes.len() - 1]), None);
    }
}

#[test]
fn a_ticket_works_once_and_not_for_long() {
    let (tickets, now) = (Tickets::default(), Instant::now());
    let new = || tickets.issue(now, 3391, [7; 32]);
    let ticket = new();
    assert!(Ticket::read(&ticket.write()).unwrap() == ticket);
    assert!(Ticket::read(&ticket.write()[1..]).is_err());
    assert!(tickets.expects(now, &ticket.knock));
    assert!(!tickets.expects(now, &[0; 16]));
    assert!(tickets.redeem(now, &ticket.knock, &ticket.secret));
    assert!(!tickets.redeem(now, &ticket.knock, &ticket.secret), "twice");
    let guessed = new();
    assert!(!tickets.redeem(now, &guessed.knock, &[0; 32]));
    assert!(
        !tickets.redeem(now, &guessed.knock, &guessed.secret),
        "used up"
    );
    let old = new();
    assert!(!tickets.expects(now + VALID, &old.knock));
    assert!(!tickets.redeem(now + VALID, &old.knock, &old.secret));
    let first = new();
    for _ in 0..4 {
        new();
    }
    assert!(!tickets.expects(now, &first.knock), "only a few at a time");
}

#[test]
fn what_the_host_says_about_a_picture() {
    let head = Head {
        codec: Codec::Hevc,
        size: (1920, 1080),
        at: 3,
        waited: Duration::from_micros(1500),
        worked: Duration::from_micros(4200),
        bitrate: 20_000_000,
        loss: 120,
    };
    let bytes = head.before(&[7, 8, 9]);
    assert_eq!(bytes[..8], [2, 128, 7, 56, 4, 3, 0, 0]);
    assert_eq!(Head::split(&bytes), Some((head, &[7, 8, 9][..])));
    assert!(Head::split(&bytes[..21]).is_none());
    // Sizes that no decoder or texture should be made for.
    for size in [(0, 1080), (1920, 1081), (1920, 9000)] {
        assert!(Head::split(&Head { size, ..head }.before(&[])).is_none());
    }
}
