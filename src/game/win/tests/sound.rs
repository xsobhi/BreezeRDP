//! Real sound through Opus, packets and the listening buffer, and with speakers
//! from one end to the other.
use crate::game::{
    ear::Ear,
    line::Line,
    sound::{RATE, Sound},
    tests::words::pair,
    win::{
        listen::{Listen, Packer},
        speak::{Opus, Speaker},
    },
    wire::SOUND,
};
use std::{sync::Arc, time::Duration};
use tokio::time::{interval, timeout};

/// 440 Hz, the right side turned round. From the `turn`th 20 ms.
fn tone(turn: usize) -> Vec<f32> {
    let wave = |i: usize| (i as f32 * 440. * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
    (turn * 960..(turn + 1) * 960)
        .flat_map(|i| [wave(i), -wave(i)])
        .collect()
}

/// How loud, the largest step between two samples, and Hz.
fn about(sound: &[[f32; 2]]) -> (f32, f32, f32) {
    let steps = || sound.windows(2).map(|w| (w[0][0], w[1][0]));
    let power = sound.iter().map(|s| s[0] * s[0]).sum::<f32>() / sound.len() as f32;
    let jump = steps().map(|(a, b)| (b - a).abs()).fold(0., f32::max);
    let crossings = steps().filter(|(a, b)| *a < 0. && *b >= 0.).count();
    let pitch = crossings as f32 * RATE as f32 / sound.len() as f32;
    (power, jump, pitch)
}

/// A tone of 440 Hz, 20 ms at a time, with every 50th packet lost.
#[test]
fn a_tone_stays_a_tone() {
    let (mut packer, mut ear) = (Packer::new().unwrap(), Ear::new(Opus::new().unwrap()));
    let mut heard = Vec::new();
    let (mut bytes, mut count) = (0, 0);
    for turn in 0..200 {
        packer.add(&tone(turn), |packet| {
            count += 1;
            bytes += packet.len();
            if count % 50 != 0 {
                ear.hear(&Sound::read(&packet).unwrap());
            }
        });
        let mut out = [[0.; 2]; 960];
        ear.fill(&mut out);
        heard.extend(out);
    }
    assert_eq!(count, 400);
    println!("{} bytes a packet", bytes / count);
    assert!(bytes / count < 420);
    let late = &heard[48_000..];
    // As loud as it was, no jump between two samples, and the right pitch.
    let (power, jump, pitch) = about(late);
    assert!((power - 0.125).abs() < 0.01, "{power}");
    assert!(jump < 0.05, "{jump}");
    assert!((pitch - 440.).abs() < 3., "{pitch}");
    assert!(
        late.iter().all(|s| (s[0] + s[1]).abs() < 0.05),
        "left and right"
    );
}

/// A tone out of the speakers as in the viewer, recorded there as at the host.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs speakers, and is heard there"]
async fn what_is_played_is_recorded() {
    let [host, viewer] = pair(None).await;
    let speaker = Speaker::start().unwrap();
    let mut packer = Packer::new().unwrap();
    let _listen = Listen::start(host.clone(), Arc::new(Line::new(host)));
    let mut ear = Ear::new(Opus::new().unwrap());
    let mut heard = Vec::new();
    let mut clock = interval(Duration::from_millis(20));
    let (mut packets, mut hints) = (0, Vec::new());
    for turn in 0..500 {
        clock.tick().await;
        packer.add(&tone(turn), |packet| speaker.hear(&packet));
        while let Ok(Ok(packet)) = timeout(Duration::ZERO, viewer.read_datagram()).await {
            match Sound::read(&packet) {
                Some(sound) if packet[0] == SOUND => {
                    packets += 1;
                    ear.hear(&sound);
                }
                _ => hints.push(packet),
            }
        }
        let mut out = [[0.; 2]; 960];
        ear.fill(&mut out);
        heard.extend(out);
    }
    let (power, jump, pitch) = about(&heard[heard.len() - 96_000..]);
    println!("{packets} packets, {power} {jump} {pitch}, hints {hints:?}");
    assert!((pitch - 440.).abs() < 5., "{pitch}");
}
