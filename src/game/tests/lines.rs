//! Whole sessions on a simulated line.
use super::{
    sim::{Line, play},
    synthetic::FULL,
};
use crate::game::size::Size;
use rand::Rng;
use std::time::Duration;

/// What it takes a line of 25 Mbit/s and a buffer of 60 packets.
const HOME: Line = Line {
    one_way: Duration::from_millis(15),
    speed: |_| 25e6,
    room: 75_000.,
    lost: |_, c| c.random_bool(0.01),
    longer: |_| Duration::ZERO,
    busy: 0.,
    sure: false,
};

pub const GOOD: Line = Line {
    one_way: Duration::from_millis(10),
    speed: |_| 100e6,
    room: 200_000.,
    lost: |_, _| false,
    longer: |_| Duration::ZERO,
    busy: 0.,
    sure: false,
};

#[test]
fn a_good_line_reaches_the_full_rate() {
    let out = play(&GOOD, 20, false);
    out.print("100 Mbit/s");
    assert!(
        out.delay(50) < 5. && out.delay(95) < 8.,
        "{}",
        out.delay(95)
    );
    assert_eq!((out.skipped, out.keys, out.repairs), (0, 1, 0));
    assert!(out.bitrate[180] > 19_900_000, "slow start");
}

#[test]
fn one_percent_loss_does_not_freeze() {
    let line = Line {
        lost: |_, c| c.random_bool(0.01),
        ..GOOD
    };
    let out = play(&line, 60, false);
    out.print("1 % loss");
    assert!(out.freeze(0.) < 60., "{}", out.freeze(0.));
    assert!(out.delay(95) < 10.);
    assert!(
        *out.bitrate.last().unwrap() > 19_000_000,
        "slowed down by loss"
    );
}

#[test]
fn bursts_and_heavy_loss() {
    // 30 ms of nothing twice a second.
    let bursts = Line {
        lost: |at, _| at.as_millis() % 500 < 30,
        ..GOOD
    };
    let heavy = Line {
        lost: |_, c| c.random_bool(0.05),
        ..GOOD
    };
    for (name, line) in [("30 ms gaps, 2 a second", bursts), ("5 % loss", heavy)] {
        for repairs in [false, true] {
            let out = play(&line, 30, repairs);
            out.print(name);
            assert!(out.freeze(0.) < 150., "{}", out.freeze(0.));
        }
    }
}

#[test]
fn follows_a_line_that_gets_slow_and_recovers() {
    let line = Line {
        speed: |at| {
            if (10..20).contains(&at.as_secs()) {
                5e6
            } else {
                40e6
            }
        },
        ..GOOD
    };
    let out = play(&line, 40, false);
    out.print("40, 5, 40 Mbit/s");
    let small = Size {
        width: 1280,
        height: 720,
        fps: 60,
    };
    let steps: Vec<Size> = out.sizes.iter().map(|s| s.1).collect();
    assert_eq!(steps, [FULL, small, FULL], "one clean step each way");
    assert!(out.sizes[1].0 < 10_300., "too slow: {}", out.sizes[1].0);
    // The bits already on the way take their time; after that it runs smoothly.
    assert!(out.freeze(9_000.) < 250., "{}", out.freeze(9_000.));
    assert!(out.freeze(11_000.) < 100., "{}", out.freeze(11_000.));
    assert!(*out.bitrate.last().unwrap() > 19_000_000);
}

#[test]
fn an_ordinary_home_line() {
    let out = play(&HOME, 60, false);
    out.print("25 Mbit/s, 1 % loss, 60 packets");
    assert!(out.delay(50) < 15. && out.freeze(0.) < 100.);
    assert!(*out.bitrate.last().unwrap() > 16_000_000);
}

#[test]
fn comes_back_after_an_outage() {
    // Nothing gets through for 300 ms, every 5 s.
    let line = Line {
        lost: |at, _| at.as_millis() % 5000 > 4700,
        ..GOOD
    };
    for repairs in [false, true] {
        let out = play(&line, 30, repairs);
        out.print("300 ms outages");
        assert!(out.freeze(0.) < 450., "{}", out.freeze(0.));
        assert!(out.repairs > 0, "never asked");
        assert!(repairs == (out.keys < 5), "{} key pictures", out.keys);
    }
}

#[test]
fn a_longer_way_is_not_a_queue() {
    // The route changes: 40 ms more, as much room as before.
    let mut line = GOOD;
    line.longer = |at| Duration::from_millis(if at.as_secs() >= 5 { 40 } else { 0 });
    let out = play(&line, 20, false);
    out.print("40 ms longer after 5 s");
    assert!(*out.bitrate.last().unwrap() > 19_000_000);
    assert_eq!(out.sizes.len(), 1);
}

#[test]
fn wifi_that_holds_packets_back() {
    // Ten times a second nothing arrives for 15 ms, then everything at once.
    let mut line = GOOD;
    line.longer = |at| Duration::from_millis(15u64.saturating_sub(at.as_millis() as u64 % 100));
    let out = play(&line, 20, false);
    out.print("held back 15 ms, 10 a second");
    assert!(out.delay(95) < 22. && out.freeze(0.) < 60.);
    assert!(*out.bitrate.last().unwrap() > 19_000_000);
    assert_eq!((out.sizes.len(), out.repairs), (1, 0));
}

#[test]
fn busy_computers() {
    let slow = Line {
        speed: |_| 5e6,
        ..GOOD
    };
    let medium = Line {
        speed: |_| 8e6,
        ..GOOD
    };
    let lines = [
        ("100", GOOD, 12.),
        ("25", HOME, 30.),
        ("8", medium, 40.),
        ("5", slow, 40.),
    ];
    for (name, line, most) in lines {
        let out = play(&Line { busy: 0.02, ..line }, 60, false);
        out.print(&format!("busy computers, {name} Mbit/s"));
        assert!(out.delay(95) < most, "{}", out.delay(95));
        assert!(out.freeze(5_000.) < 100., "{}", out.freeze(5_000.));
    }
}

#[test]
fn gets_out_of_a_very_slow_line() {
    let line = Line {
        speed: |at| match at.as_secs() {
            10..30 => 8e5,
            _ => 40e6,
        },
        ..GOOD
    };
    let out = play(&line, 60, false);
    out.print("40, 0.8, 40 Mbit/s");
    assert!(*out.bitrate.last().unwrap() > 19_000_000);
}
