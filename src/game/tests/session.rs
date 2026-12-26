//! From the signed-in RDP session to pictures of game mode.
use super::synthetic::{FULL, Synthetic};
use crate::{
    Profile, auth,
    capture::{Display, Source},
    client,
    game::{
        Camera,
        quic::enter,
        recv::Whole,
        run::{Host, view},
    },
    host,
    input::Controller,
    layout::Layout,
};
use anyhow::Result;
use ironrdp_server::DesktopSize;
use quinn::Connection;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{
        mpsc::{Receiver, channel},
        watch,
    },
    task::JoinHandle,
    time::{sleep, timeout, timeout_at},
};

/// A desktop of this size is filmed for real, on Windows. Else there are pictures
/// that `Synthetic` can check.
pub const REAL: (u16, u16) = (640, 360);
const MADE_UP: (u16, u16) = (320, 200);

pub fn camera(desktop: (u16, u16)) -> Camera {
    #[cfg(windows)]
    if desktop == REAL {
        return crate::game::win::tests::camera();
    }
    let _ = desktop;
    Arc::new(|connection| {
        let host = Arc::new(Host::new(connection, FULL, 20_000_000, |_| {}));
        let sending = host.clone();
        tokio::spawn(async move { sending.run().await });
        let (mut encoder, start) = (Synthetic::new(false), Instant::now());
        while !host.over() {
            let order = host.order();
            if !order.skip {
                host.picture(&encoder.picture(&order, start.elapsed()));
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        Ok(())
    })
}

/// A host with a desktop of this size, and what `viewer` does with it.
pub async fn with_host<T, F: Future<Output = T>>(
    size: (u16, u16),
    viewer: impl FnOnce(client::Options) -> F,
) -> T {
    let pixels = usize::from(size.0) * usize::from(size.1);
    let (_frames, desktop) = watch::channel(Arc::new(vec![90; pixels * 4]));
    let layout = Layout::new(DesktopSize {
        width: size.0,
        height: size.1,
    });
    let display = Display {
        layout: layout.clone(),
        max_kbps: None,
        profile: Profile::Balanced,
        source: Source::Test(desktop, size),
        bytes: Arc::default(),
        metrics: Arc::default(),
        started: Arc::default(),
        refresh: Arc::default(),
    };
    let identity = auth::identity().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let options = client::Options {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
        pin: Some(identity.pin),
        profile: Profile::Balanced,
        password: "a password for this test".into(),
        user: "breeze".into(),
        domain: None,
        udp: false,
        clipboard: false,
        sound: false,
        pictures: false,
    };
    let password = options.password.clone();
    let host = async {
        let (tcp, _) = listener.accept().await.unwrap();
        let input = Controller::new(false, layout).unwrap();
        let control = host::Control::default();
        let run = host::connection(tcp, &identity, password, input, false, display, &control);
        // It has a word to say about how the viewer leaves, or not.
        let _ = Box::pin(run).await;
    };
    tokio::join!(host, Box::pin(viewer(options))).1
}

#[tokio::test(flavor = "multi_thread")]
async fn the_signed_in_session_opens_game_mode() {
    let (connection, seen, _pictures, port) = with_host(MADE_UP, viewer).await;
    // Game mode ends with the session, and its port is closed.
    let soon = Duration::from_secs(5);
    timeout(soon, connection.closed()).await.unwrap();
    assert!(timeout(soon, seen).await.unwrap().unwrap().is_err());
    // After a moment for the other side to hear of it.
    let closed = async {
        while std::net::UdpSocket::bind(("127.0.0.1", port)).is_err() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(soon, closed).await.expect("the port is still open");
}

type Left = (
    Connection,
    JoinHandle<Result<()>>,
    Receiver<Option<Whole>>,
    u16,
);

async fn viewer(options: client::Options) -> Left {
    let pin = options.pin.unwrap();
    let mut session = client::connect(options).await.unwrap();
    let mut asked = false;
    let (at, ticket) = loop {
        let outputs = timeout(Duration::from_secs(10), session.read()).await;
        session.outputs(outputs.unwrap().unwrap()).await.unwrap();
        // The channel opens a moment after the desktop.
        if !asked {
            asked = session.ask_game().await.unwrap();
        }
        if let Some(answer) = session.game_ticket() {
            break answer.unwrap();
        }
    };
    assert!(ticket.pin == pin, "the certificate of the session");
    let connection = enter(at, &ticket).await.unwrap();
    let (sink, mut pictures) = channel(8);
    let seen = tokio::spawn(view(connection.clone(), sink, Arc::default(), |_| {}));
    for number in 0..30 {
        let whole = timeout(Duration::from_secs(5), pictures.recv()).await;
        let whole = whole.unwrap().unwrap().unwrap();
        assert_eq!(whole.number, number);
        Synthetic::check(&whole);
    }
    // Meanwhile the desktop may stand still, and afterwards it comes back whole.
    session.pause(true).await.unwrap();
    let still = Instant::now() + Duration::from_millis(1500);
    while let Ok(outputs) = timeout_at(still.into(), session.read()).await {
        session.outputs(outputs.unwrap()).await.unwrap();
    }
    session.pause(false).await.unwrap();
    let mut back = false;
    while !back {
        let outputs = timeout(Duration::from_secs(5), session.read()).await;
        back = session.outputs(outputs.unwrap().unwrap()).await.unwrap();
    }
    (connection, seen, pictures, ticket.port)
}

/// FreeRDP does not know the channel for tickets.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs xfreerdp3 and an X display"]
async fn another_client_does_not_mind() {
    let stays = |options: client::Options| async move {
        let mut client = std::process::Command::new("xfreerdp3")
            .arg(format!("/v:127.0.0.1:{}", options.port))
            .arg(format!("/p:{}", options.password))
            .args(["/u:breeze", "/cert:ignore"])
            .spawn()
            .unwrap();
        sleep(Duration::from_secs(12)).await;
        let ended = client.try_wait().unwrap();
        let _ = client.kill();
        let _ = client.wait();
        ended
    };
    assert_eq!(with_host((1024, 768), stays).await, None, "it has left");
}
