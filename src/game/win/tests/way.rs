//! From one end to the other, over lines that lose and delay.
use crate::game::win::{
    Pane,
    check::{Log, run},
    encoders::Encoders,
    film::film,
    gpu::Gpu,
    media,
    painted::Painted,
    seen::result,
};
use crate::game::{Codec, camera::Now};
use crate::{
    client,
    flow::{self, Order},
    game::{
        Camera,
        line::Line,
        size::Size,
        tests::{
            measure::relay,
            session::{REAL, with_host},
        },
        word::Word,
    },
    scene::Shared,
};
use std::{
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::unbounded_channel, time::sleep};

const FULL: Size = Size {
    width: 1920,
    height: 1080,
    fps: 60,
};

/// Real video through real sockets, over a line that loses packets, and one that
/// is too slow for the full size.
#[tokio::test(flavor = "multi_thread")]
async fn video_over_a_bad_line() {
    for (line, slow) in [((25e6, 15, 0.01), false), ((5e6, 15, 0.), true)] {
        let log = Log::default();
        let through = |port| relay(line, port);
        let long = Duration::from_secs(4);
        let seen = run(
            None,
            (FULL, 20_000_000),
            Codec::H264 as u8,
            through,
            long,
            log.clone(),
        )
        .await;
        let seen = seen.unwrap();
        println!("{line:?} {:?}\n{}", log.lock().unwrap(), result(&seen, 60));
        let known = seen.ways.iter().filter(|(n, _)| n.is_some()).count();
        assert_eq!(known, seen.ways.len(), "damaged pictures");
        // Of 240. A busy computer makes fewer, and then the good line looks slow too;
        // that it keeps the full size is for the made-up lines to show.
        assert!(known > 20, "{known} pictures");
        let (_, last) = seen.ways.last().unwrap();
        assert!(!slow || last.head.size.0 < 1920, "{:?}", last.head.size);
    }
}

/// What viewers said to `camera`.
pub static HEARD: Mutex<Vec<Word>> = Mutex::new(Vec::new());

/// Films the test picture.
pub fn camera() -> Camera {
    let film = |connection: quinn::Connection, formats: u8| {
        media::start()?;
        let gpu = Gpu::first()?;
        let mut source = Painted::new(&gpu, (1280, 720), 60)?;
        let size = Size {
            width: 1280,
            height: 720,
            fps: 60,
        };
        let encoders = Encoders::new(&gpu, formats, |text| println!("{text}"))?;
        let zero = Instant::now();
        let line = Line::new(connection.clone());
        film(
            connection,
            &gpu,
            &mut source,
            encoders,
            (size, 10_000_000),
            zero,
            move |packet| HEARD.lock().unwrap().extend(line.hear(packet)),
        )
    };
    Camera {
        film: Arc::new(film),
        now: || Now {
            open: true,
            full: false,
        },
    }
}

/// All of it but the window: sign in, switch game mode on, see pictures, switch it
/// off, and again.
#[tokio::test(flavor = "multi_thread")]
async fn from_signing_in_to_a_moving_picture() {
    let viewer = async |options| {
        let session = client::connect(options).await.unwrap();
        let shared = Arc::new(Shared::default());
        let (orders, received) = unbounded_channel();
        let connection = flow::run(session, shared.clone(), received);
        let person = async {
            for _ in 0..2 {
                let pane = Arc::new(Pane::default());
                let _ = orders.send(Order::Game(Some(pane.clone()), true));
                let start = Instant::now();
                while pane.numbers.lock().unwrap().shown() < 10 {
                    let notice = shared.frame().notice.take();
                    assert!(start.elapsed() < Duration::from_secs(15), "{notice:?}");
                    assert!(!pane.over.load(Relaxed), "{notice:?}");
                    sleep(Duration::from_millis(20)).await;
                }
                println!("{:?}", pane.numbers.lock().unwrap().text(Duration::ZERO));
                let _ = orders.send(Order::Game(None, true));
                while !pane.over.load(Relaxed) {
                    sleep(Duration::from_millis(20)).await;
                }
            }
            drop(orders);
        };
        tokio::join!(connection, person).0.0
    };
    with_host(REAL, viewer).await.unwrap();
}
