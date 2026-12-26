//! `breezerdp game test`: what this computer can do, and how long each step of
//! game mode takes on it. Host and viewer run here at the same time. Shows and
//! films only a picture of its own, and writes only text.
use super::{
    about, decoders,
    encoders::Encoders,
    film::{film, plenty},
    gpu::Gpu,
    media,
    painted::Painted,
    play::Player,
    screen::{Screen, Source},
    seen::{Seen, WARM, result},
    stand::Stand,
};
use crate::{
    auth,
    game::{
        Codec,
        quic::{Door, enter},
        run::view,
        size::Size,
    },
};
use anyhow::{Context as _, Result, anyhow};
use std::{
    fmt::Write as _,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::channel, time::timeout};
use windows::Win32::Foundation::HWND;

const LONG: Duration = Duration::from_secs(5);

pub type Log = Arc<Mutex<Vec<String>>>;

/// One run with pictures of `full` at most, at `most` bits per second. `through`
/// may put something between the two ports.
pub async fn run(
    stand: Option<&Stand>,
    (full, most): (Size, u32),
    formats: u8,
    through: impl FnOnce(u16) -> u16,
    long: Duration,
    log: Log,
) -> Result<Seen> {
    let identity = auth::identity()?;
    let key = identity.private.clone_key().into();
    let door = Door::open(([127, 0, 0, 1], 0).into(), identity.cert.clone(), key)?;
    let mut ticket = door.ticket()?;
    ticket.port = through(ticket.port);
    let (host, viewer) = tokio::join!(door.visitor(), enter([127, 0, 0, 1].into(), &ticket));
    let (host, viewer) = (host?, viewer?);
    let zero = Instant::now();
    let runtime = tokio::runtime::Handle::current();
    let (end, filming, desktop) = (host.clone(), host, stand.is_some());
    let camera = std::thread::spawn(move || -> Result<()> {
        let _inside = runtime.enter();
        media::start()?;
        let (gpu, mut source): (_, Box<dyn Source>) = if desktop {
            let (gpu, screen) = Screen::main()?;
            (gpu, Box::new(screen))
        } else {
            let gpu = Gpu::first()?;
            let painted = Painted::new(&gpu, (full.width, full.height), full.fps)?;
            (gpu, Box::new(painted))
        };
        let encoders = Encoders::new(&gpu, formats, move |text| log.lock().unwrap().push(text))?;
        film(
            filming,
            &gpu,
            source.as_mut(),
            encoders,
            (full, most),
            zero,
            |_| {},
        )
    });
    let (sink, pictures) = channel(8);
    let help = Arc::default();
    let line = tokio::spawn(view(viewer, sink, Arc::clone(&help), |_| {}));
    let window = stand.map(|s| s.viewer);
    let width = stand.map_or(full.width, |s| s.size.0);
    let player = std::thread::spawn(move || {
        let mut player = Player::new(window.map(|w| HWND(w as *mut _)))?;
        let mut seen = Seen {
            zero,
            reader: player.reader(width)?,
            ways: Vec::new(),
        };
        player.play(pictures, &help, &mut seen)?;
        anyhow::Ok(seen)
    });
    let wait = Instant::now() + WARM + long;
    while Instant::now() < wait && !camera.is_finished() && !player.is_finished() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    end.close(0u32.into(), b"");
    let _ = timeout(Duration::from_secs(5), line).await;
    let failed = |_| anyhow!("a part of the test broke down");
    camera.join().map_err(failed)??;
    player.join().map_err(failed)?
}

pub async fn check(file: &Path) -> Result<()> {
    crate::fullscreen::prepare();
    let mut text = about::text();
    print!("{text}");
    let stand = Stand::open();
    let screen = match &stand {
        Ok(stand) => stand.full,
        Err(e) => {
            let _ = writeln!(
                text,
                "\nNo window here: {e:#}.\nThe test's own pictures go straight to the encoder. Capture and window are NOT measured.",
            );
            Size {
                width: 1920,
                height: 1080,
                fps: 60,
            }
        }
    };
    let small = Size {
        width: screen.width.min(1920),
        height: (screen.width.min(1920) * screen.height / screen.width) & !1,
        fps: screen.fps.min(60),
    };
    let mut sizes = vec![(small, 20_000_000), (small, 5_000_000)];
    if screen != small {
        sizes.push((screen, plenty(screen)));
    }
    let known = decoders::formats();
    let mut runs: Vec<_> = sizes.iter().map(|size| (Codec::H264, *size)).collect();
    // Only what the owner of this computer would notice: the usual size and the largest.
    sizes.remove(1);
    for codec in [Codec::Hevc, Codec::Av1] {
        if codec.is_in(known) {
            runs.extend(sizes.iter().map(|size| (codec, *size)));
        }
    }
    for (codec, (full, most)) in runs {
        let title = format!(
            "\n{} {}x{} at {}, {} Mbit/s at most\n",
            codec.name(),
            full.width,
            full.height,
            full.fps,
            most / 1_000_000
        );
        let log = Log::default();
        let done = run(
            stand.as_ref().ok(),
            (full, most),
            codec as u8,
            |port| port,
            LONG,
            log.clone(),
        )
        .await;
        let mut part = title;
        for entry in log.lock().unwrap().iter() {
            let _ = writeln!(part, "  {entry}");
        }
        part += &done.map_or_else(|e| format!("  FAILED: {e:#}\n"), |s| result(&s, full.fps));
        print!("{part}");
        text += &part;
    }
    std::fs::write(file, &text).with_context(|| format!("Cannot write {}", file.display()))?;
    println!("\nWritten to {}", file.display());
    Ok(())
}
