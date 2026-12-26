//! Loopback integration tests. No real desktop, credentials, or input devices.
use crate::{
    Profile, auth,
    capture::{Display, Source},
    client, host,
    monitors::Want,
};
use anyhow::{Context, Result, ensure};
use ironrdp_input::{MousePosition, Operation, Scancode};
use ironrdp_server::{DesktopSize, KeyboardEvent, MouseEvent, RdpServerInputHandler};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::{Instant, timeout},
};

struct Recorder(mpsc::UnboundedSender<String>);
impl RdpServerInputHandler for Recorder {
    fn keyboard(&mut self, e: KeyboardEvent) {
        let _ = self.0.send(format!("{e:?}"));
    }
    fn mouse(&mut self, e: MouseEvent) {
        let _ = self.0.send(format!("{e:?}"));
    }
}

fn test_frame<const WIDTH: u16, const HEIGHT: u16>() -> Vec<u8> {
    let mut p = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let value = if y < 48 {
                [30, 68, 124, 255]
            } else if x < 140 {
                [217, 222, 230, 255]
            } else if y % 24 < 5 && x % 156 < 128 {
                [44, 55, 60, 255]
            } else {
                [245, 245, 245, 255]
            };
            p.extend_from_slice(&value);
        }
    }
    p
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Case {
    Connect,
    Remembered,
    SlowLink,
    Interactive(Option<u32>),
    Resize,
    CaptureClosed,
    StopSharing,
    Negotiation,
    WrongPin,
    WrongPassword,
}

// Model a FIFO link with a 512 kbit/s bandwidth limit and 50 ms one-way
// propagation. Capacity is per direction. Chunks can be in flight together.
async fn relay<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    mut r: R,
    mut w: W,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (tx, mut rx) = mpsc::channel::<(Instant, Vec<u8>)>(64);
    let read = async move {
        let mut free = Instant::now();
        let mut buf = [0; 1024];
        loop {
            let n = r.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            free = free.max(Instant::now()) + Duration::from_secs_f64(n as f64 / 64_000.0);
            if tx
                .send((free + Duration::from_millis(50), buf[..n].to_vec()))
                .await
                .is_err()
            {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    };
    let write = async move {
        while let Some((at, data)) = rx.recv().await {
            tokio::time::sleep_until(at).await;
            w.write_all(&data).await?;
        }
        w.shutdown().await
    };
    tokio::try_join!(read, write)?;
    Ok(())
}

async fn slow_link(backend: u16) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        let (front, _) = listener.accept().await.unwrap();
        let back = tokio::net::TcpStream::connect(("127.0.0.1", backend))
            .await
            .unwrap();
        front.set_nodelay(true).unwrap();
        back.set_nodelay(true).unwrap();
        let (fr, fw) = front.into_split();
        let (br, bw) = back.into_split();
        let _ = tokio::try_join!(relay(fr, bw), relay(br, fw));
    });
    Ok(port)
}

async fn scenario<const WIDTH: u16, const HEIGHT: u16>(case: Case) -> Result<()> {
    let shaped = matches!(case, Case::SlowLink | Case::Interactive(_));
    let identity = auth::identity()?;
    let pin = identity.pin;
    let password = format!("{:032x}", rand::random::<u128>());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let port = if shaped { slow_link(port).await? } else { port };
    let profile = if shaped {
        Profile::Slow
    } else {
        Profile::Balanced
    };
    let options = client::Options {
        host: "127.0.0.1".into(),
        port,
        user: "breeze".into(),
        domain: None,
        clipboard: false,
        sound: false,
        pictures: false,
        pin: Some(if case == Case::WrongPin { [0; 32] } else { pin }),
        profile,
        size: None,
        password: if case == Case::WrongPassword {
            "incorrect".to_string()
        } else {
            password.clone()
        },
        udp: false,
    };
    let (keys, mut events) = mpsc::unbounded_channel();
    let (frames, rx) = watch::channel(Arc::new(test_frame::<WIDTH, HEIGHT>()));
    let display = Display {
        layout: crate::layout::Layout::new(DesktopSize {
            width: WIDTH,
            height: HEIGHT,
        }),
        max_kbps: if let Case::Interactive(kbps) = case {
            kbps
        } else {
            None
        },
        source: Source::Test(rx, (WIDTH, HEIGHT)),
        profile,
        bytes: Arc::default(),
        metrics: Arc::default(),
        started: Arc::default(),
        refresh: Arc::default(),
    };
    let bytes = display.bytes.clone();
    let metrics = display.metrics.clone();
    let started = display.started.clone();
    let control = host::Control::default();
    let server = async {
        let (tcp, _) = listener.accept().await?;
        Box::pin(host::connection(
            tcp,
            &identity,
            password,
            Recorder(keys),
            false,
            display,
            &control,
        ))
        .await
    };
    let viewer = async {
        if case == Case::Negotiation {
            // Same X.224 request and selected protocol as the Windows reference.
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            tcp.write_all(&[3, 0, 0, 19, 14, 224, 0, 0, 0, 0, 0, 1, 0, 8, 0, 11, 0, 0, 0])
                .await?;
            let mut response = [0; 19];
            tcp.read_exact(&mut response).await?;
            ensure!(
                response[5] == 0xd0 && response[11] == 2 && response[15..] == [8, 0, 0, 0],
                "Expected HYBRID_EX"
            );
            return Ok(());
        }
        let result = if case == Case::Remembered {
            // No pin by hand: the certificate was accepted on an earlier visit.
            use crate::trust::{Store, address};
            let path = std::env::temp_dir().join(format!("{:x}.txt", rand::random::<u128>()));
            let at = address(&options.host, port);
            std::fs::write(&path, format!("{at} {} tls\n", auth::format_pin(&pin)))?;
            let mut options = options;
            options.pin = None;
            let connecting = client::connect_with(options, Store::load(path.clone()));
            let result = Box::pin(connecting).await;
            let known = Store::load(path.clone())?.get(&at);
            std::fs::remove_file(path)?;
            ensure!(known.is_some_and(|k| k.nla), "NLA was not remembered");
            result
        } else {
            Box::pin(client::connect(options)).await
        };
        if matches!(case, Case::WrongPin | Case::WrongPassword) {
            let error = result.err().context("Should have rejected logon")?;
            let reason = format!("{error:#}");
            eprintln!("{case:?} rejected: {reason}");
            if case == Case::WrongPin {
                ensure!(reason.contains("fingerprint mismatch"));
            } else {
                ensure!(reason.starts_with("Wrong user name or password."));
            }
            ensure!(
                timeout(Duration::from_millis(100), started.notified())
                    .await
                    .is_err(),
                "Rejected session reached display"
            );
            return Ok(());
        }
        let mut session = result?;
        ensure!((session.image.width(), session.image.height()) == (WIDTH, HEIGHT));
        let bottom = (usize::from(WIDTH) * usize::from(HEIGHT) - 1) * 4;
        let mut reads = 0;
        while session.image.data()[bottom] < 180 {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
            reads += 1;
        }
        ensure!(session.image.data()[2] > 80, "No blue header");
        if case == Case::Resize {
            for (width, height) in [(400, 240), (640, 384)] {
                loop {
                    if session.resize(&Want::Size(width, height)).await? {
                        break;
                    }
                    let outputs = session.read().await?;
                    session.outputs(outputs).await?;
                }
                while session.image.width() != width as u16
                    || session.image.height() != height as u16
                    || session.image.data()[2] < 80
                    || session.image.data()[((width * height - 1) * 4) as usize] < 180
                {
                    let outputs = session.read().await?;
                    session.outputs(outputs).await?;
                }
                eprintln!("Received fresh pixels on resized {width} x {height} desktop");
            }
            return session.close().await;
        }
        if case == Case::StopSharing {
            control.stop();
            timeout(Duration::from_secs(3), async {
                loop {
                    let messages = session.read().await?;
                    if messages
                        .iter()
                        .any(|e| matches!(e, ironrdp_session::ActiveStageOutput::Terminate(_)))
                    {
                        return Ok::<(), anyhow::Error>(());
                    }
                    session.outputs(messages).await?;
                }
            })
            .await
            .context("The viewer was still connected after Stop sharing")??;
            return Ok(());
        }
        if case == Case::CaptureClosed {
            drop(frames);
            timeout(Duration::from_secs(3), async {
                while let Ok(p) = session.read().await {
                    if session.outputs(p).await.is_err() {
                        break;
                    }
                }
            })
            .await
            .context("Host kept the session alive after capture failed")?;
            return Ok(());
        }
        let before = bytes.load(Ordering::Relaxed);
        frames
            .send(Arc::new(test_frame::<WIDTH, HEIGHT>()))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(130)).await;
        let idle = bytes.load(Ordering::Relaxed) - before;
        ensure!(idle < 512, "Unchanged frame retransmitted");
        let mut frame = test_frame::<WIDTH, HEIGHT>();
        for row in 100..116 {
            let start = (row * usize::from(WIDTH) + 180) * 4;
            for pixel in frame[start..start + 48 * 4].as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&[196, 32, 28, 255]);
            }
        }
        let start = Instant::now();
        if let Case::Interactive(_) = case {
            session
                .send(Some(vec![
                    Operation::KeyPressed(Scancode::from_u16(30)),
                    Operation::KeyReleased(Scancode::from_u16(30)),
                ]))
                .await?;
            // Wait for input to traverse the shaped uplink before changing pixels.
            loop {
                let key = events.recv().await.context("Input channel closed")?;
                if key.starts_with("Released") {
                    break;
                }
            }
        }
        frames.send(Arc::new(frame)).unwrap();
        let probe = (108 * usize::from(WIDTH) + 200) * 4;
        while session.image.data()[probe + 1] > 100 {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        let delta = bytes.load(Ordering::Relaxed) - before - idle;
        eprintln!(
            "{case:?} {}x{} / {} reads / first desktop + handshake {} B / idle {} B / edit {} B / edit latency {:?}",
            WIDTH,
            HEIGHT,
            reads,
            before,
            idle,
            delta,
            start.elapsed()
        );
        ensure!(
            delta > 0 && delta < 1200,
            "Unexpected size for the edit, {delta} bytes"
        );
        session
            .send(Some(vec![
                Operation::MouseMove(MousePosition { x: 35, y: 42 }),
                Operation::KeyPressed(Scancode::from_u16(30)),
                Operation::KeyReleased(Scancode::from_u16(30)),
            ]))
            .await?;
        let mut seen = Vec::new();
        while let Some(event) = events.recv().await {
            if event.starts_with("Synchronize") {
                continue;
            }
            seen.push(event);
            if seen.len() == 3 {
                break;
            }
        }
        ensure!(
            seen.len() == 3
                && seen[0].contains("35")
                && seen[0].contains("42")
                && seen[1].contains("Pressed")
                && seen[2].contains("Released"),
            "Input mismatch {seen:?}"
        );
        if shaped {
            let samples = metrics.get().context("Missing session metrics")?;
            timeout(Duration::from_secs(4), async {
                while samples.rtt.load(Ordering::Relaxed) == u32::MAX {
                    if let Ok(p) = timeout(Duration::from_millis(150), session.read()).await {
                        session.outputs(p?).await?;
                    }
                }
                Ok::<(), anyhow::Error>(())
            })
            .await
            .context("No reply to the RTT probe")??;
            let ms = samples.rtt.load(Ordering::Relaxed);
            eprintln!("Host measured {ms} ms RTT");
            ensure!(ms >= 95, "Measurement missed propagation delay");
        }
        session.close().await?;
        Ok::<(), anyhow::Error>(())
    };
    let (server, viewer) = tokio::join!(Box::pin(server), Box::pin(viewer));
    if let Err(e) = server {
        eprintln!("Host ended: {e:#}");
    }
    viewer
}

fn run(case: Case) {
    std::thread::Builder::new()
        .stack_size(12 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let test = async {
                        if matches!(case, Case::Interactive(_)) {
                            Box::pin(scenario::<1024, 576>(case)).await
                        } else {
                            Box::pin(scenario::<640, 384>(case)).await
                        }
                    };
                    timeout(Duration::from_secs(15), Box::pin(test))
                        .await
                        .expect("Loopback timeout")
                        .unwrap();
                });
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn dynamic_resize() {
    run(Case::Resize);
}
#[test]
fn rdp_roundtrip() {
    run(Case::Connect);
}
#[test]
fn nla_with_a_remembered_certificate() {
    run(Case::Remembered);
}
#[test]
fn host_stop_sends_disconnect() {
    run(Case::StopSharing);
}
#[test]
fn closed_capture_disconnects() {
    run(Case::CaptureClosed);
}
#[test]
fn shaped_link() {
    run(Case::SlowLink);
}
#[test]
fn key_to_pixel() {
    run(Case::Interactive(None));
}
#[test]
#[ignore = "comparison with the old startup rate for the slow profile"]
fn key_to_pixel_fast_start() {
    run(Case::Interactive(Some(1200)));
}
#[test]
fn windows_negotiation() {
    run(Case::Negotiation);
}
#[test]
fn reject_wrong_pin() {
    run(Case::WrongPin);
}
#[test]
fn reject_wrong_password() {
    run(Case::WrongPassword);
}

/// Until it is known why the picture stops over it.
#[test]
fn udp_only_for_those_who_ask_for_it() {
    use clap::Parser;
    let udp = |more: &[&str]| {
        let all = ["breezerdp", "connect", "pc", "-u", "me"];
        let args = crate::Args::try_parse_from(all.iter().chain(more)).unwrap();
        matches!(
            args.command,
            Some(crate::Command::Connect { udp: true, .. })
        )
    };
    assert!(!udp(&[]) && udp(&["--udp"]));
}
