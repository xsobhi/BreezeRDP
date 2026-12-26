//! How long pictures take through real sockets, over a line made of two threads
//! per direction. Ignored by default: the numbers mean something only on a quiet
//! computer. `cargo test --release measure -- --ignored --nocapture`
use super::{
    sim::Outcome,
    sockets::{HERE, door},
    synthetic::{FULL, Synthetic},
};
use crate::game::{
    quic::enter,
    run::{Host, view},
    size::Size,
};
use rand::Rng;
use std::{
    net::UdpSocket,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::channel, time::timeout};

/// Bits per second, one way in ms, share lost.
pub type Line = (f64, u64, f64);

fn wait_until(at: Instant) {
    // Sleeping is exact to 1 ms at best, packets are closer together.
    while let Some(left) = at.checked_duration_since(Instant::now()) {
        if left > Duration::from_millis(2) {
            std::thread::sleep(left - Duration::from_millis(2));
        }
        std::hint::spin_loop();
    }
}

/// One direction. Keeps at most a quarter of a second of packets.
fn way(line: Line, from: UdpSocket, out: impl Fn(&[u8]) + Send + 'static) {
    let (later, due) = mpsc::channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || {
        for (at, packet) in due {
            wait_until(at);
            out(&packet);
        }
    });
    std::thread::spawn(move || {
        let (mut buf, mut free) = ([0; 2048], Instant::now());
        while let Ok(length) = from.recv(&mut buf) {
            let now = Instant::now();
            let full = free > now + Duration::from_millis(250);
            if full || rand::rng().random_bool(line.2) {
                continue;
            }
            free = free.max(now) + Duration::from_secs_f64((length + 28) as f64 * 8. / line.0);
            let at = free + Duration::from_millis(line.1);
            if later.send((at, buf[..length].to_vec())).is_err() {
                return;
            }
        }
    });
}

/// The port at the viewer's end of the line to `host`.
pub fn relay(line: Line, host: u16) -> u16 {
    let near = UdpSocket::bind((HERE, 0)).unwrap();
    let far = UdpSocket::bind((HERE, 0)).unwrap();
    far.connect((HERE, host)).unwrap();
    let port = near.local_addr().unwrap().port();
    let viewer = Arc::new(OnceLock::new());
    let (back, known) = (near.try_clone().unwrap(), viewer.clone());
    way(line, far.try_clone().unwrap(), move |packet| {
        let _ = back.send_to(packet, known.get().unwrap());
    });
    // The first packet tells who the viewer is.
    let mut first = [0; 2048];
    std::thread::spawn(move || {
        let (length, from) = near.recv_from(&mut first).unwrap();
        viewer.set(from).unwrap();
        far.send(&first[..length]).unwrap();
        way(line, near, move |packet| {
            let _ = far.send(packet);
        });
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure() {
    play(None).await;
    for line in [
        (100e6, 10, 0.),
        (100e6, 10, 0.01),
        (25e6, 15, 0.),
        (25e6, 15, 0.01),
        (5e6, 15, 0.),
    ] {
        play(Some(line)).await;
    }
}

/// 1080p60 at 20 Mbit/s for 15 seconds.
async fn play(line: Option<Line>) {
    let one_way = line.map_or(0., |l| l.1 as f64);
    let door = door();
    let mut ticket = door.ticket().unwrap();
    if let Some(line) = line {
        ticket.port = relay(line, ticket.port);
    }
    let (host, viewer) = tokio::join!(door.visitor(), enter(HERE, &ticket));
    let host = Arc::new(Host::new(host.unwrap(), FULL, 20_000_000, |_| {}));
    let (sink, mut pictures) = channel(64);
    tokio::spawn(view(viewer.unwrap(), sink, Arc::default(), |_| {}));
    let moving = host.clone();
    tokio::spawn(async move { moving.run().await });

    // The screen: its own thread, as capture and encoder will have.
    let start = Instant::now();
    let end = start + Duration::from_secs(15);
    let screen = std::thread::spawn(move || {
        let (mut encoder, mut out) = (Synthetic::new(false), Outcome::default());
        let mut next = start;
        let mut size: Option<Size> = None;
        while Instant::now() < end {
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            let order = host.order();
            next += Duration::from_secs(1) / order.size.fps;
            let taken = start.elapsed();
            if size.replace(order.size) != Some(order.size) {
                out.sizes.push((taken.as_secs_f64() * 1e3, order.size));
            }
            out.bitrate.push(order.bitrate);
            out.repairs += usize::from(order.repair.is_some());
            if order.skip {
                out.skipped += 1;
                continue;
            }
            let picture = encoder.picture(&order, taken);
            out.keys += usize::from(picture.base.is_none());
            host.picture(&picture);
        }
        out
    });
    // The computer's own share of the delay: how late a sleeping thread gets to run.
    let control = std::thread::spawn(move || {
        let mut late = Vec::new();
        while Instant::now() < end {
            let due = Instant::now() + Duration::from_millis(5);
            std::thread::sleep(Duration::from_millis(5));
            late.push(due.elapsed().as_secs_f64() * 1e3);
        }
        late.sort_by(f64::total_cmp);
        late
    });
    let mut shown = Vec::new();
    while let Ok(Some(Some(whole))) = timeout(Duration::from_secs(1), pictures.recv()).await {
        let at = start.elapsed();
        let late = (at - Synthetic::check(&whole)).as_secs_f64() * 1e3 - one_way;
        shown.push((at.as_secs_f64() * 1e3, late));
    }
    let mut out = screen.join().unwrap();
    out.shown = shown;
    out.print(&line.map_or("no line between".into(), |(speed, _, lost)| {
        format!("{} Mbit/s, {} % loss", speed / 1e6, lost * 100.)
    }));
    let late = control.join().unwrap();
    let at = |share: usize| late[(late.len() - 1) * share / 1000];
    let (middle, p95, p99, most) = (at(500), at(950), at(990), at(1000));
    println!(
        "  control: a sleeping thread woke {middle:.1} ms late, p95 {p95:.1}, p99 {p99:.1}, most {most:.1}"
    );
}
