//! How long a key takes from the viewer's window to the host's hands, through
//! real sockets.
use super::{measure::relay, sockets::door};
use crate::game::{line::Line, quic::enter, run::Fine, word::Word};
use quinn::Connection;
use std::{
    net::UdpSocket,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::time::sleep;

/// The host's connection, then the viewer's.
pub async fn pair(line: Option<super::measure::Line>) -> [Connection; 2] {
    let door = door();
    let mut ticket = door.ticket().unwrap();
    if let Some(line) = line {
        ticket.port = relay(line, ticket.port);
    }
    let (host, viewer) = tokio::join!(door.visitor(), enter([127, 0, 0, 1].into(), &ticket));
    // The host's port lives as long as its connections.
    std::mem::forget(door);
    [host.unwrap(), viewer.unwrap()]
}

/// Runs both ends of a line. Returns the viewer's, and keys with their time as
/// the host hears them.
pub async fn both(
    line: Option<super::measure::Line>,
) -> (Arc<Line>, Arc<Mutex<Vec<(Word, Instant)>>>) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let ends = pair(line)
        .await
        .map(|c| (c.clone(), Arc::new(Line::new(c))));
    let viewer = ends[1].1.clone();
    for (connection, line) in ends {
        let heard = heard.clone();
        let timer = line.clone();
        tokio::spawn(async move { timer.run().await });
        tokio::spawn(async move {
            while let Ok(packet) = connection.read_datagram().await {
                let words = line.hear(&packet);
                let now = Instant::now();
                heard
                    .lock()
                    .unwrap()
                    .extend(words.into_iter().map(|w| (w, now)));
            }
        });
    }
    (viewer, heard)
}

async fn keys(line: Option<super::measure::Line>, count: u16) -> Vec<Duration> {
    // As game mode does on both sides.
    let _clock = Fine::new();
    let (viewer, heard) = both(line).await;
    let mut said = Vec::new();
    for i in 0..count {
        for _ in 0..7 {
            viewer.say([Word::Slide { x: 3, y: 1 }]);
            sleep(Duration::from_millis(1)).await;
        }
        said.push(Instant::now());
        viewer.say([Word::Key {
            code: i % 100 + 1,
            down: true,
        }]);
    }
    sleep(Duration::from_millis(300)).await;
    let heard = heard.lock().unwrap();
    let keys = heard.iter().filter(|h| matches!(h.0, Word::Key { .. }));
    let mut delays: Vec<_> = keys.zip(&said).map(|(h, s)| h.1 - *s).collect();
    assert_eq!(delays.len(), said.len(), "all of them");
    delays.sort();
    delays
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_get_through_a_bad_line() {
    let delays = keys(Some((25e6, 15, 0.05)), 100).await;
    println!("{:?} {:?}", delays[50], delays[99]);
    assert!(delays[50] >= Duration::from_millis(15));
}

/// The same line without us: single packets, to compare with.
fn bare(line: super::measure::Line) -> Vec<Duration> {
    let [host, viewer] = [0, 0].map(|port| UdpSocket::bind(("127.0.0.1", port)).unwrap());
    host.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let relay = relay(line, host.local_addr().unwrap().port());
    let start = Instant::now();
    std::thread::spawn(move || {
        for _ in 0..1000 {
            let now = start.elapsed().as_micros().to_le_bytes();
            viewer.send_to(&now, ("127.0.0.1", relay)).unwrap();
            std::thread::sleep(Duration::from_millis(7));
        }
    });
    let mut packet = [0; 16];
    let mut delays = Vec::new();
    while host.recv(&mut packet).is_ok() {
        let sent = Duration::from_micros(u128::from_le_bytes(packet) as u64);
        delays.push(start.elapsed() - sent);
    }
    delays.sort();
    delays
}

/// Goal: 3 ms on top of the line.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_keys() {
    for line in [None, Some((25e6, 15, 0.)), Some((25e6, 15, 0.01))] {
        let _clock = Fine::new();
        let bare = line.map(bare);
        for delays in bare.into_iter().chain([keys(line, 1000).await]) {
            let at = |percent: usize| delays[(delays.len() - 1) * percent / 100];
            let all = [50, 95, 99, 100].map(at);
            println!("{line:?}: {all:?}");
        }
    }
}
