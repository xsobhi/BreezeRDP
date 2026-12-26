use crate::{Profile, delta::Damage, game::Camera};
use anyhow::{Context, Result, ensure};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_server::{
    DesktopSize, DisplayContext, DisplayUpdate, RdpServerDisplay, RdpServerDisplayUpdates,
    ServerError, ServerErrorExt, ServerResult,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use xcap::{
    Monitor,
    image::{RgbaImage, imageops},
};

fn primary() -> Result<Monitor> {
    let mut monitors = Monitor::all()?;
    // XRandR can leave even a lone output unmarked. Do not guess which
    // display the user intended when there is more than one.
    if monitors.len() == 1 {
        return Ok(monitors.remove(0));
    }
    monitors
        .into_iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .context("No primary monitor. Select a primary display in the desktop settings.")
}

// Keep one native capture session open. In particular this avoids asking a
// portal to select a screen again for every frame on Wayland.
enum Stream {
    Recording(Recording),
    #[cfg(any(target_os = "linux", windows))]
    Snapshot(Monitor),
}

struct Recording {
    recorder: xcap::VideoRecorder,
    frames: xcap::FrameReceiver,
}

impl Stream {
    fn new(display: &Monitor, _fps: u32) -> Result<Self> {
        // XCap's continuous X11 recorder polls the root window even while
        // the connection is backlogged. Pull at the negotiated pace instead.
        #[cfg(target_os = "linux")]
        if std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("x11")) {
            return Ok(Self::Snapshot(display.clone()));
        }
        // With XCap's WGC feature off, capture_image uses GDI BitBlt.
        // The default video recorder would still request DXGI here.
        #[cfg(windows)]
        if !cfg!(feature = "wgc") {
            return Ok(Self::Snapshot(display.clone()));
        }
        #[cfg(any(windows, target_os = "macos"))]
        let (recorder, frames) = display.video_recorder_with_options(
            xcap::VideoRecorderOptions::default()
                .fps(_fps)
                .channel_capacity(1)
                .captures_cursor(false)
                .output_size(xcap::OutputSize::Logical),
        ).context("Unable to open the desktop. Unlock the session, keep any outer Remote Desktop session connected and allow screen recording.")?;
        #[cfg(target_os = "linux")]
        let (recorder, frames) = display.video_recorder()?;
        recorder
            .start()
            .context("Start screen capture in an unlocked graphical session")?;
        Ok(Self::Recording(Recording { recorder, frames }))
    }

    fn next(&self) -> Result<Option<RgbaImage>> {
        use std::sync::mpsc::RecvTimeoutError;
        let recording = match self {
            #[cfg(any(target_os = "linux", windows))]
            Self::Snapshot(display) => {
                return Ok(Some(display.capture_image().context(
                    "Cannot read the desktop. Keep the graphical session open, unlocked and visible.",
                )?));
            }
            Self::Recording(recording) => recording,
        };
        let frame = match recording.frames.recv_timeout(Duration::from_millis(150)) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("The desktop capture stream closed")
            }
        };
        ensure!(frame.width != 0 && frame.height != 0, "Empty capture");
        let image = RgbaImage::from_raw(frame.width, frame.height, frame.raw)
            .context("Invalid RGBA frame")?;
        Ok(Some(image))
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.recorder.stop();
    }
}

pub fn check_content(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() >= 4, "Empty output");
    let first = &bytes[..3];
    ensure!(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[..3] != *first),
        "The desktop produced a solid-color frame. Make sure a window is visible and the session is unlocked. If nested inside Remote Desktop, restore the outer RDP window."
    );
    Ok(())
}

pub fn check() -> Result<()> {
    let display = primary()?;
    let start = Instant::now();
    let stream = Stream::new(&display, 25)?;
    let mut blank = None;
    while start.elapsed() < Duration::from_secs(8) {
        if let Some(image) = stream.next()? {
            if let Err(reason) = check_content(image.as_raw()) {
                blank = Some(reason);
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
            println!(
                "Captured {} x {} in {:.1} ms. No pixels saved.",
                image.width(),
                image.height(),
                start.elapsed().as_secs_f64() * 1000.
            );
            return Ok(());
        }
    }
    if let Some(reason) = blank {
        return Err(reason);
    }
    anyhow::bail!(
        "No frame within 8 s. Check screen recording permissions and keep the desktop visible."
    )
}

pub fn dimensions(profile: Profile) -> Result<DesktopSize> {
    let m = primary()?;
    let (w, h) = (m.width()?, m.height()?);
    ensure!(w >= 200 && h >= 200, "Display too small");
    let scale = (profile.width() as f64 / w.max(h) as f64).min(1.0);
    let width = ((w as f64 * scale) as u16) & !3;
    let height = ((h as f64 * scale) as u16) & !1;
    ensure!(width >= 200 && height >= 200, "Unsupported aspect ratio");
    Ok(DesktopSize { width, height })
}

fn sample(image: RgbaImage, size: DesktopSize) -> Vec<u8> {
    let (w, h) = (u32::from(size.width), u32::from(size.height));
    if image.dimensions() == (w, h) {
        image.into_raw()
    } else {
        imageops::resize(&image, w, h, imageops::FilterType::Nearest).into_raw()
    }
}

type Snapshot = Arc<Vec<u8>>;

#[derive(Clone)]
pub enum Source {
    Desktop,
    #[cfg(test)]
    Test(watch::Receiver<Snapshot>, (u16, u16)),
}

#[derive(Clone)]
pub struct Display {
    pub layout: crate::layout::Layout,
    pub max_kbps: Option<u32>,
    pub source: Source,
    pub profile: Profile,
    pub bytes: Arc<AtomicU64>,
    pub metrics: Arc<std::sync::OnceLock<ironrdp_server::autodetect::AutoDetectHandles>>,
    pub started: Arc<Notify>,
    pub refresh: Arc<AtomicBool>,
}

impl Display {
    /// What films this desktop for game mode, where that exists.
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn camera(&self, control: bool) -> Option<Camera> {
        match self.source {
            #[cfg(windows)]
            Source::Desktop => Some(crate::game::camera(self.max_kbps, control)),
            #[cfg(not(windows))]
            Source::Desktop => None,
            #[cfg(test)]
            Source::Test(_, size) => Some(crate::game::tests::camera(size)),
        }
    }
}

fn capture_loop(
    size: DesktopSize,
    tx: watch::Sender<Snapshot>,
    delay: Arc<AtomicU64>,
) -> Result<()> {
    let m = primary()?;
    let bounds = (m.width()?, m.height()?);
    let stream = Stream::new(&m, (1000 / delay.load(Ordering::Relaxed).max(1)) as u32)?;
    let mut first = true;
    let mut initial_blank = None;
    let opened = Instant::now();
    while !tx.is_closed() {
        let start = Instant::now();
        let ms = delay.load(Ordering::Relaxed);
        if ms == 0 {
            std::thread::sleep(Duration::from_millis(60));
            continue;
        }
        let image = stream.next()?.or_else(|| {
            if opened.elapsed() >= Duration::from_secs(2) {
                initial_blank.take()
            } else {
                None
            }
        });
        let Some(image) = image else {
            ensure!(
                !first || opened.elapsed() < Duration::from_secs(15),
                "No desktop frame. Run breezerdp check."
            );
            continue;
        };
        if first && let Err(reason) = check_content(image.as_raw()) {
            // The first frame from a new compositor surface may be blank.
            if opened.elapsed() < Duration::from_secs(2) {
                initial_blank = Some(image);
                std::thread::sleep(Duration::from_millis(ms));
                continue;
            }
            eprintln!("Warning: {reason}");
        }
        initial_blank = None;
        first = false;
        ensure!(
            (m.width()?, m.height()?) == bounds,
            "Monitor changed. Restart sharing."
        );
        let frame = sample(image, size);
        if tx.send(Arc::new(frame)).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(ms).saturating_sub(start.elapsed()));
    }
    Ok(())
}

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        self.layout.current()
    }
    fn request_layout(&mut self, layout: ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout) {
        if layout.monitors().len() == 1 {
            let (w, h) = layout.desktop_size();
            self.layout.request(w, h);
        }
    }
    fn request_redraw(&mut self, _: InclusiveRectangle) {
        self.refresh.store(true, Ordering::Release);
    }
    async fn updates(
        &mut self,
        ctx: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let delay = Arc::new(AtomicU64::new(1000 / u64::from(self.profile.fps())));
        let size = self.layout.current();
        let mut frames = match &self.source {
            Source::Desktop => {
                let (tx, rx) = watch::channel(Arc::new(Vec::new()));
                let interval = delay.clone();
                std::thread::Builder::new()
                    .name("capture".into())
                    .spawn(move || {
                        if let Err(e) = capture_loop(size, tx, interval) {
                            eprintln!("Capture stopped: {e:#}");
                        }
                    })
                    .map_err(|e| ServerError::io("Capture thread", e))?;
                rx
            }
            #[cfg(test)]
            Source::Test(rx, _) => rx.clone(),
        };
        frames.mark_changed();
        let now = Instant::now();
        let previous_bytes = self.bytes.load(Ordering::Relaxed);
        let _ = self.metrics.set(ctx.autodetect.clone());
        self.started.notify_one();
        eprintln!(
            "Authenticated viewer connected, sharing {} x {}.",
            size.width, size.height
        );
        Ok(Box::new(Updates {
            display: self.clone(),
            delay,
            ctx,
            frames,
            damage: Damage::new(size.width, size.height),
            suppressed: None,
            previous_bytes,
            next: now,
            resize_after: now + Duration::from_millis(350),
            first: true,
        }))
    }
}

struct Updates {
    display: Display,
    delay: Arc<AtomicU64>,
    ctx: DisplayContext,
    frames: watch::Receiver<Snapshot>,
    damage: Damage,
    suppressed: Option<Instant>,
    previous_bytes: u64,
    next: Instant,
    resize_after: Instant,
    first: bool,
}

struct Budget {
    fps: u32,
    tiles: usize,
    kbps: u32,
}
fn budget(profile: Profile, rtt: u32, base: u32, kbps: u32, limit: Option<u32>) -> Budget {
    let congested = rtt != u32::MAX && rtt.saturating_sub(base) > 65;
    let ceiling = match profile {
        Profile::Slow => 1200,
        Profile::Balanced => 8000,
        Profile::Native => 50000,
    };
    // Reserve room for TLS, interactive traffic and the upstream tunnel.
    // Avoid filling a 512 kbit/s link with an initial 1.2 Mbit/s burst.
    let ceiling = limit.unwrap_or(ceiling).min(ceiling);
    let available = if kbps != u32::MAX {
        kbps.saturating_mul(9) / 10
    } else if matches!(profile, Profile::Slow) {
        limit.unwrap_or(448)
    } else {
        ceiling
    };
    let rate = available.clamp(128, ceiling);
    let rate = if congested { rate * 2 / 3 } else { rate };
    let (fps, tiles) = if rate < 800 {
        (12, 2)
    } else if rate < 2500 {
        (12, 5)
    } else if rate < 6000 {
        (20, 10)
    } else {
        (45, 20)
    };
    Budget {
        fps: profile.fps().min(fps),
        tiles,
        kbps: rate,
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        loop {
            // IronRDP retries display errors. EOF is permanent, so return
            // None explicitly to disconnect instead of spinning on a dead source.
            if self.frames.has_changed().is_err() {
                return Ok(None);
            }
            if Instant::now() >= self.resize_after
                && let Some(size) = self.display.layout.apply()
            {
                return Ok(Some(DisplayUpdate::Resize(size)));
            }
            let metrics = &self.ctx.autodetect;
            let cap = budget(
                self.display.profile,
                metrics.rtt.load(Ordering::Relaxed),
                metrics.baseline_rtt.load(Ordering::Relaxed),
                metrics.bandwidth.load(Ordering::Relaxed),
                self.display.max_kbps,
            );
            if !self.first && self.ctx.display_suppressed.load(Ordering::Relaxed) {
                if self.suppressed.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_secs(1)
                {
                    self.delay.store(0, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    continue;
                }
            } else if self.suppressed.take().is_some() {
                self.display.refresh.store(true, Ordering::Release);
            }
            self.delay
                .store(1000 / u64::from(cap.fps), Ordering::Relaxed);
            // Account for actual TLS socket writes, not just uncompressed pixels.
            // Keep the deadline in the struct so input can cancel this await.
            let bytes = self.display.bytes.load(Ordering::Relaxed);
            let elapsed_bytes = bytes.saturating_sub(self.previous_bytes);
            self.previous_bytes = bytes;
            self.next +=
                Duration::from_micros(elapsed_bytes.saturating_mul(8000) / u64::from(cap.kbps));
            if self.next > Instant::now() {
                tokio::time::sleep_until(self.next.into()).await;
            }
            self.next = self.next.max(Instant::now() - Duration::from_millis(8));
            if self.display.refresh.swap(false, Ordering::AcqRel) {
                self.damage.reset();
                self.frames.mark_changed();
            }
            if self.frames.has_changed().unwrap_or(false) {
                let frame = self.frames.borrow_and_update().clone();
                if !frame.is_empty() {
                    #[cfg(test)]
                    let frame = if let Source::Test(_, (w, h)) = self.display.source {
                        let size = self.display.layout.current();
                        if (w, h) != (size.width, size.height) {
                            let raw =
                                RgbaImage::from_raw(w.into(), h.into(), (*frame).clone()).unwrap();
                            Arc::new(sample(raw, size))
                        } else {
                            frame
                        }
                    } else {
                        frame
                    };
                    self.damage.replace(frame, cap.tiles);
                }
            }
            if let Some(bitmap) = self.damage.pop() {
                self.first = false;
                return Ok(Some(DisplayUpdate::Bitmap(bitmap)));
            }
            match tokio::time::timeout(Duration::from_millis(100), self.frames.changed()).await {
                Ok(Err(_)) => return Ok(None),
                Ok(Ok(())) => self.frames.mark_changed(),
                Err(_) => {}
            }
        }
    }
}

#[test]
fn ignores_alpha_when_checking_for_a_blank_desktop() {
    assert!(check_content(&[0, 0, 0, 0, 0, 0, 0, 255]).is_err());
    assert!(check_content(&[0, 0, 0, 0, 0, 25, 0, 255]).is_ok());
}

#[test]
fn pressure_reduces_the_budget() {
    let base = budget(Profile::Native, 40, 40, 3400, None);
    let loaded = budget(Profile::Native, 150, 40, 3400, None);
    assert!(loaded.fps < base.fps && loaded.tiles < base.tiles && loaded.kbps < base.kbps);
    assert_eq!(
        budget(Profile::Slow, u32::MAX, u32::MAX, u32::MAX, None).kbps,
        448
    );
    assert_eq!(budget(Profile::Slow, 10, 10, 512, None).kbps, 460);
    assert_eq!(
        budget(Profile::Balanced, 10, 10, u32::MAX, Some(300)).kbps,
        300
    );
    assert_eq!(
        budget(Profile::Slow, 10, 10, u32::MAX, Some(9999)).kbps,
        1200
    );
}
