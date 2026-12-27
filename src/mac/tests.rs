//! The whole way on loopback: the host of a Mac, and the viewer of one.
use crate::{
    Profile, auth,
    capture::{Display, Source},
    client, film,
    host::{self, SignIn},
    input::Controller,
    layout::Layout,
};
use anyhow::{Context, Result, ensure};
use ironrdp_server::DesktopSize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::watch, time::timeout};

const W: usize = 960;
const H: usize = 640;

/// A page with fine lines, and a film of 512 x 384 in it.
fn page(n: usize) -> Arc<Vec<u8>> {
    let wave = |v: usize| (v % 510).abs_diff(255) as u8;
    let pixel = |i: usize| {
        let (x, y) = (i % W, i / W);
        if (128..640).contains(&x) && (128..512).contains(&y) {
            [
                wave(x + n * 9),
                wave(y * 2 + n * 5),
                wave(x + y + n * 7),
                255,
            ]
        } else if y % 16 < 9 && x * 7 % 13 < 4 {
            [20, 20, 40, 255]
        } else {
            [250, 250, 245, 255]
        }
    };
    Arc::new((0..W * H).flat_map(pixel).collect())
}

fn options(port: u16, pin: [u8; 32], password: &str) -> client::Options {
    client::Options {
        host: "127.0.0.1".into(),
        port,
        user: "me".into(),
        domain: None,
        clipboard: false,
        sound: false,
        pictures: false,
        saver: false,
        pin: Some(pin),
        profile: Profile::Native,
        size: None,
        password: password.into(),
        udp: false,
    }
}

async fn visit(password: &str) -> Result<()> {
    let identity = auth::identity()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let options = options(listener.local_addr()?.port(), identity.pin, password);
    let (frames, rx) = watch::channel(page(0));
    let layout = Layout::new(DesktopSize {
        width: W as u16,
        height: H as u16,
    });
    let display = Display {
        layout: layout.clone(),
        max_kbps: None,
        source: Source::Test(rx, (W as u16, H as u16)),
        profile: Profile::Native,
        bytes: Arc::default(),
        metrics: Arc::default(),
        started: Arc::default(),
        refresh: Arc::default(),
        graphics: Default::default(),
    };
    let control = host::Control::default();
    let serve = async {
        let (tcp, _) = listener.accept().await?;
        let door = SignIn::Account(super::user::tests::guard());
        let input = Controller::new(false, layout)?;
        Box::pin(host::connection(
            tcp, &identity, door, input, display, &control,
        ))
        .await
    };
    let view = async {
        let mut session = Box::pin(client::connect(options)).await?;
        // The other tests make smaller ones.
        let made = || {
            let all = film::MADE.lock().unwrap();
            all.iter().filter(|(w, h)| w * h >= 512 * 384).count()
        };
        let before = made();
        let pages: Vec<_> = (0..30).map(page).collect();
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        let mut n = 0;
        // A busy computer shows fewer of them, so it gets more time.
        while start.elapsed() < Duration::from_secs(4)
            || made() - before < 20 && start.elapsed() < Duration::from_secs(25)
        {
            tokio::select! {
                _ = tick.tick() => {
                    n += 1;
                    frames.send_replace(pages[n % 30].clone());
                }
                outputs = session.read() => { session.outputs(outputs?).await?; }
            }
        }
        let made = made() - before;
        println!("{made} of {n} pictures as video");
        ensure!(made >= 20, "only {made} of {n} pictures came as video");
        // It stands still now, so every pixel has to become right.
        let last = &pages[n % 30];
        let near = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1);
        while !near(session.image.data(), last) {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        session.close().await
    };
    let both = async {
        tokio::select! {
            end = serve => end.context("The host ended first").and(Err(anyhow::anyhow!("ended"))),
            seen = view => seen,
        }
    };
    timeout(Duration::from_secs(50), both)
        .await
        .context("too slow")?
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_user_signs_in_and_sees_a_film() {
    Box::pin(visit("right one")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_shows_nothing() {
    let end = Box::pin(visit("wrong one")).await.unwrap_err();
    assert!(format!("{end:#}").contains("Check the user name and password"));
}
