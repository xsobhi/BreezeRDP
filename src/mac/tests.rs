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
use ironrdp_egfx::decode::{DecodedFrame, DecoderError, DecoderResult, H264Decoder};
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
        pictures_in: None,
        saver: false,
        pin: Some(pin),
        profile: Profile::Native,
        size: None,
        password: password.into(),
        udp: false,
    }
}

async fn visit(password: &str) -> Result<()> {
    visit_at(super::user::tests::guard(), password, None).await
}

/// A line that takes `delay` each way and loses one datagram in `lost`, and all of
/// them for five seconds. Returns the port to connect to.
async fn bad_line(to: u16, delay: Duration, lost: u64) -> Result<u16> {
    use std::sync::Mutex;
    use tokio::net::{TcpStream, UdpSocket};
    let near = TcpListener::bind("127.0.0.1:0").await?;
    let port = near.local_addr()?.port();
    let near_udp = Arc::new(UdpSocket::bind(("127.0.0.1", port)).await?);
    let far_udp = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
    far_udp.connect(("127.0.0.1", to)).await?;
    tokio::spawn(async move {
        let (mut a, _) = near.accept().await?;
        let mut b = TcpStream::connect(("127.0.0.1", to)).await?;
        tokio::io::copy_bidirectional(&mut a, &mut b).await
    });
    // Nothing at all gets through for a while, as in a lift.
    let (begun, gap) = (Instant::now(), 3..8);
    let viewer = Arc::new(Mutex::new(None));
    for up in [true, false] {
        let (near, far, viewer) = (near_udp.clone(), far_udp.clone(), viewer.clone());
        let gap = gap.clone();
        tokio::spawn(async move {
            let (mut data, mut n) = ([0; 2048], 0_u64);
            loop {
                let got = if up {
                    near.recv_from(&mut data).await.map(|(len, from)| {
                        *viewer.lock().unwrap() = Some(from);
                        len
                    })
                } else {
                    far.recv(&mut data).await
                };
                // Refused until the host listens.
                let Ok(len) = got else { continue };
                if gap.contains(&begun.elapsed().as_secs()) {
                    continue;
                }
                n += 1;
                // Spread, and the same in every run.
                if n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32 < (1 << 32) / lost {
                    continue;
                }
                let (near, far, data) = (near.clone(), far.clone(), data[..len].to_vec());
                let viewer = *viewer.lock().unwrap();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    if up {
                        far.send(&data).await
                    } else {
                        near.send_to(&data, viewer.unwrap()).await
                    }
                });
            }
        });
    }
    Ok(port)
}

async fn visit_at(
    guard: Arc<super::user::Guard>,
    password: &str,
    udp: Option<(Duration, u64)>,
) -> Result<()> {
    let identity = auth::identity()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut port = listener.local_addr()?.port();
    if let Some((delay, lost)) = udp {
        port = bad_line(port, delay, lost).await?;
    }
    let mut options = options(port, identity.pin, password);
    options.udp = udp.is_some();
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
        let door = SignIn::Account(guard);
        let input = Controller::new(false, layout)?;
        Box::pin(host::connection(
            tcp,
            &identity,
            door,
            input,
            display,
            &control,
            udp.is_some(),
        ))
        .await
    };
    let view = async {
        let mut session = Box::pin(client::connect(options)).await?;
        // The other tests make smaller ones.
        let made = || {
            let all = film::MADE.lock().unwrap();
            all.iter()
                .filter(|(kind, w, h)| *kind == film::Kind::Hevc && w * h >= 512 * 384)
                .count()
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
        // Nobody sees the last bit of a photo, and a thin line leaves it out.
        let off = if udp.is_some() { 8 } else { 1 };
        let near = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= off);
        while !near(session.image.data(), last) {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        ensure!(session.over_udp() == udp.is_some(), "not the way it should");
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

/// The phone of somebody far away: every packet late, some never there, and once
/// nothing at all for a while.
#[tokio::test(flavor = "multi_thread")]
async fn udp_shows_every_pixel_on_a_line_that_loses_packets() {
    let line = (Duration::from_millis(110), 50);
    let guard = super::user::tests::guard();
    Box::pin(visit_at(guard, "right one", Some(line)))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_password_shows_nothing() {
    let end = Box::pin(visit("wrong one")).await.unwrap_err();
    assert!(format!("{end:#}").contains("Check the user name and password"));
}

/// It starts small, and gets every pixel when the line turns out to be fast.
#[tokio::test(flavor = "multi_thread")]
async fn a_fast_line_gets_a_larger_picture() {
    let identity = auth::identity().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (frames, rx) = watch::channel(page(0));
    let size = |width, height| DesktopSize { width, height };
    let full = size(W as u16, H as u16);
    let layout = Layout::growing(size(480, 320), full);
    let display = Display {
        layout: layout.clone(),
        max_kbps: None,
        source: Source::Test(rx, (full.width, full.height)),
        profile: Profile::Balanced,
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
        let host = host::connection(tcp, &identity, door, input, display, &control, false);
        Box::pin(host).await
    };
    let view = async {
        let mut session =
            Box::pin(client::connect(options(port, identity.pin, "right one"))).await?;
        ensure!(session.image.width() == 480, "not small at first");
        // Pictures that stay until they are exact, so that the line is busy and
        // shows what it takes.
        let mut seed = 1_u32;
        let mut tick = tokio::time::interval(Duration::from_millis(1500));
        while session.image.width() == 480 {
            tokio::select! {
                _ = tick.tick() => {
                    let noise = (0..W * H).flat_map(|_| {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        [(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8, 255]
                    });
                    frames.send_replace(Arc::new(noise.collect()));
                }
                outputs = session.read() => { session.outputs(outputs?).await?; }
            }
        }
        let last = page(7);
        frames.send_replace(last.clone());
        while session.image.data() != &last[..] {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        ensure!((session.image.width(), session.image.height()) == (full.width, full.height));
        session.close().await
    };
    let both = async {
        tokio::select! {
            end = serve => end.context("The host ended first").and(Err(anyhow::anyhow!("ended"))),
            seen = view => seen,
        }
    };
    let seen = timeout(Duration::from_secs(40), both).await;
    seen.expect("too slow").unwrap();
}

/// Remote Desktop asks for the password by itself if NLA is offered.
#[tokio::test(flavor = "multi_thread")]
async fn nla_from_the_second_sign_in_on() {
    let guard = super::user::tests::guard_with_nla();
    let identity = Arc::new(auth::identity().unwrap());
    let here = std::net::Ipv4Addr::LOCALHOST.into();
    // One short visit. Says whether NLA was offered, and how it ended.
    let visit = async |user: &str, domain: Option<&str>, password: &str| {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut options = options(port, identity.pin, password);
        (options.user, options.domain) = (user.into(), domain.map(Into::into));
        let offered = guard.offer(here, here).is_some();
        let (_frames, rx) = watch::channel(page(3));
        let offer = host::Offer {
            profile: Profile::Native,
            control: false,
            max_kbps: None,
            outside: None,
            scale: None,
            udp: false,
        };
        let control = host::Control::default();
        let source = Source::Test(rx, (W as u16, H as u16));
        let door = host::everybody(
            &listener,
            identity.clone(),
            guard.clone(),
            offer,
            source,
            &control,
        );
        let view = async {
            let end = match Box::pin(client::connect(options)).await {
                Ok(mut session) => session.read().await.map(|_| ()),
                Err(e) => Err(e),
            };
            control.stop();
            end
        };
        let both = async { tokio::join!(door, view).1 };
        let end = timeout(Duration::from_secs(20), both).await.unwrap();
        (offered, end.is_ok())
    };
    assert_eq!(visit("me", None, "right one").await, (false, true));
    assert_eq!(visit("me", None, "right one").await, (true, true));
    assert_eq!(
        visit("ME", Some("127.0.0.1"), "right one").await,
        (true, true)
    );
    // Refused, and the next one goes the way that needs no hash.
    assert_eq!(visit("me", None, "wrong one").await, (true, false));
    assert_eq!(visit("me", None, "right one").await, (false, true));
}

/// Two people and a connection that says nothing, all at one door.
#[tokio::test(flavor = "multi_thread")]
async fn the_silent_block_nobody_and_the_last_to_sign_in_stays() {
    use tokio::{io::AsyncReadExt, net::TcpStream};
    let identity = Arc::new(auth::identity().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let (tell, news) = std::sync::mpsc::channel();
    let control = host::Control::reporting(tell);
    let offer = host::Offer {
        profile: Profile::Native,
        control: false,
        max_kbps: None,
        outside: None,
        scale: None,
        udp: false,
    };
    let pin = identity.pin;
    let guard = super::user::tests::guard();
    let (_frames, rx) = watch::channel(page(3));
    let source = Source::Test(rx, (W as u16, H as u16));
    let door = host::everybody(&listener, identity, guard.clone(), offer, source, &control);
    let visit = async {
        let mut silent = Vec::new();
        for _ in 0..12 {
            silent.push(TcpStream::connect(at).await.unwrap());
        }
        let start = Instant::now();
        let enter = || Box::pin(client::connect(options(at.port(), pin, "right one")));
        let mut first = enter().await.unwrap();
        first.read().await.unwrap();
        assert!(start.elapsed() < Duration::from_secs(20), "had to wait");
        // A wrong password changes nothing for whoever is in.
        let wrong = Box::pin(client::connect(options(at.port(), pin, "wrong one")));
        assert!(wrong.await.is_err());
        // The next one with the right password gets the desktop.
        let watching = async {
            loop {
                match first.read().await {
                    Ok(outputs) => {
                        if first.outputs(outputs).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        };
        let (mut second, ()) = tokio::join!(async { enter().await.unwrap() }, watching);
        second.read().await.unwrap();
        // Five wrong ones, and the door does not even open.
        for n in 0..4 {
            let wrong = format!("wrong {n}");
            let end = Box::pin(client::connect(options(at.port(), pin, &wrong))).await;
            assert!(end.is_err());
        }
        // The right one before cleared the count, so one more is needed.
        let wrong = Box::pin(client::connect(options(at.port(), pin, "wrong 4")));
        assert!(wrong.await.is_err());
        assert!(guard.closed(at.ip()));
        let mut late = TcpStream::connect(at).await.unwrap();
        let end = timeout(Duration::from_secs(3), late.read(&mut [0; 9])).await;
        assert!(matches!(end, Ok(Ok(0) | Err(_))), "still asked in");
        second.read().await.unwrap();
        control.stop();
        while let Ok(outputs) = second.read().await {
            if second.outputs(outputs).await.is_err() {
                break;
            }
        }
    };
    let both = async { tokio::join!(door, visit) };
    timeout(Duration::from_secs(50), both)
        .await
        .expect("too slow");
    let seen: Vec<_> = news.try_iter().collect();
    let count = |wanted: fn(&host::Status) -> bool| seen.iter().filter(|s| wanted(s)).count();
    assert_eq!(count(|s| matches!(s, host::Status::Connected(_))), 2);
    assert_eq!(count(|s| matches!(s, host::Status::Waiting)), 2);
}

/// A decoder that shows the picture it is tested with and never another one.
pub struct Blind;

impl H264Decoder for Blind {
    fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
        if data == include_bytes!("../probe.h264") {
            return super::decode::Decoder::new().decode(data);
        }
        Err(DecoderError::msg("No picture"))
    }
}

/// Its decoder comes from the environment, so it gets a process of its own.
#[test]
fn a_video_that_is_not_decoded_is_not_black() {
    let name = "mac::tests::a_video_for_a_blind_decoder";
    let done = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored"])
        .env("BREEZERDP_NO_PICTURES", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success() && said.contains("1 passed"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started by the test above"]
async fn a_video_for_a_blind_decoder() {
    let film = |n: usize| {
        let mut page = vec![255_u8; W * H * 4];
        for (i, pixel) in page.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % W, i / W);
            if (128..640).contains(&x) && (128..512).contains(&y) {
                let wave = |v: usize| 80 + (v % 160) as u8;
                *pixel = [wave(x + n * 9), wave(y + n * 5), wave(x + y), 255];
            }
        }
        Arc::new(page)
    };
    let identity = auth::identity().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (frames, rx) = watch::channel(film(0));
    let size = (W as u16, H as u16);
    let layout = Layout::new(DesktopSize {
        width: size.0,
        height: size.1,
    });
    let display = Display {
        layout: layout.clone(),
        max_kbps: None,
        source: Source::Test(rx, size),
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
        let host = host::connection(tcp, &identity, door, input, display, &control, false);
        Box::pin(host).await
    };
    let view = async {
        let mut session =
            Box::pin(client::connect(options(port, identity.pin, "right one"))).await?;
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        let (start, mut n, mut shown) = (Instant::now(), 0, false);
        while start.elapsed() < Duration::from_secs(4) {
            tokio::select! {
                _ = tick.tick() => {
                    n += 1;
                    frames.send_replace(film(n));
                }
                outputs = session.read() => {
                    session.outputs(outputs?).await?;
                    let pixels = session.image.data().as_chunks::<4>().0;
                    let black = pixels.iter().filter(|p| p[..3] == [0; 3]).count();
                    shown |= black == 0;
                    ensure!(!shown || black == 0, "{black} black pixels");
                }
            }
        }
        ensure!(shown, "nothing was shown");
        session.close().await
    };
    let seen = tokio::select! {
        end = serve => end.context("The host ended first").and(Err(anyhow::anyhow!("ended"))),
        seen = view => seen,
    };
    seen.unwrap();
}
