//! Between the connection and the window. The connection writes the desktop
//! into `Shared` as it arrives, and never waits for a drawing. The window draws
//! only what changed, also while the person drags one of its edges: Windows
//! keeps the viewer's own loop waiting then and only calls the window procedure.
#[cfg(windows)]
use crate::fullscreen::Screen;
use crate::{
    damage::{Damage, Part},
    viewer::viewport,
};
use anyhow::{Result, ensure};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_session::image::DecodedImage;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicU32};

#[derive(Default)]
pub struct Frame {
    pub size: (usize, usize),
    pixels: Vec<u8>,
    dirty: Damage,
    /// Something to tell the person.
    pub notice: Option<String>,
}

#[derive(Default)]
pub struct Shared {
    /// How many monitors the server's desktop may have. 0: not known yet.
    pub monitors: AtomicU32,
    /// Game mode should switch itself on, or off.
    #[cfg(windows)]
    pub game: Mutex<Option<bool>>,
    frame: Mutex<Frame>,
    #[cfg(windows)]
    pub wake: crate::surface::Bell,
    #[cfg(not(windows))]
    pub wake: tokio::sync::Notify,
}

impl Shared {
    pub fn frame(&self) -> MutexGuard<'_, Frame> {
        self.frame.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wake up the window.
    pub fn ring(&self) {
        #[cfg(windows)]
        self.wake.ring();
        #[cfg(not(windows))]
        self.wake.notify_one();
    }

    /// Take over what changed in the desktop.
    pub fn update(&self, image: &DecodedImage, areas: &[InclusiveRectangle]) {
        let size = (usize::from(image.width()), usize::from(image.height()));
        let mut frame = self.frame();
        if frame.size != size {
            frame.size = size;
            frame.pixels = image.data().to_vec();
            frame.dirty.full();
        }
        for area in areas {
            copy(image.data(), &mut frame.pixels, size, area);
            frame.dirty.add(area);
        }
        drop(frame);
        self.ring();
    }
}

fn copy(from: &[u8], to: &mut [u8], size: (usize, usize), area: &InclusiveRectangle) {
    let left = usize::from(area.left) * 4;
    let right = (usize::from(area.right) + 1).min(size.0) * 4;
    let bottom = (usize::from(area.bottom) + 1).min(size.1);
    if left >= right {
        return;
    }
    for row in usize::from(area.top)..bottom {
        let at = row * size.0 * 4;
        let part = at + left..at + right;
        to[part.clone()].copy_from_slice(&from[part]);
    }
}

/// The desktop as the window shows it.
pub struct Scene {
    shared: Arc<Shared>,
    /// A copy, so that the connection never waits until something is drawn.
    desktop: Vec<u8>,
    pub pixels: Vec<u32>,
    /// Width and height of `pixels`, the window's.
    pub canvas: (usize, usize),
    /// The desktop's.
    pub size: (usize, usize),
    dirty: Damage,
}

impl Scene {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            desktop: Vec::new(),
            pixels: Vec::new(),
            canvas: (0, 0),
            size: (0, 0),
            dirty: Damage::default(),
        }
    }

    /// A copy of a part of the window: its width and its pixels.
    #[cfg(windows)]
    pub fn cut(&self, [left, top, right, bottom]: Part) -> (usize, Vec<u32>) {
        let rows = self.pixels.chunks_exact(self.canvas.0.max(1));
        let rows = rows.skip(top).take(bottom - top);
        (
            right - left,
            rows.flat_map(|row| &row[left..right]).copied().collect(),
        )
    }

    /// Draw what changed for a window of this size. Returns the parts of the
    /// window that are new.
    pub fn draw(
        &mut self,
        window: (usize, usize),
        #[cfg(windows)] mut screen: Option<&mut Screen>,
    ) -> Result<Vec<Part>> {
        let window = (window.0.max(1), window.1.max(1));
        let mut frame = self.shared.frame();
        if frame.size.0 == 0 || frame.size.1 == 0 {
            return Ok(Vec::new());
        }
        self.desktop.resize(frame.pixels.len(), 0);
        for area in frame.dirty.areas() {
            copy(&frame.pixels, &mut self.desktop, frame.size, area);
        }
        self.dirty.append(&mut frame.dirty);
        let size = frame.size;
        drop(frame);
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut whole = size != self.size || window != self.canvas;
        if whole {
            ensure!(
                window.0.saturating_mul(window.1) <= 33_554_432,
                "Viewer window exceeds 32 megapixels"
            );
            self.size = size;
            self.canvas = window;
            self.pixels.clear();
            self.pixels.resize(window.0 * window.1, 0);
            self.dirty.full();
            self.dirty.smooth = !viewport(window, self.size).2.is_multiple_of(self.size.0);
        }
        #[cfg(windows)]
        if let Some(screen) = &mut screen
            && screen.lift(&mut self.pixels, window)
        {
            self.dirty.full();
            whole = true;
        }
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut parts = (self.dirty).render(&self.desktop, &mut self.pixels, self.size, window);
        #[cfg(windows)]
        if let Some(bar) = screen.and_then(|s| s.paint(&mut self.pixels, window)) {
            parts.push(bar);
        }
        if whole {
            // With the black bars around it.
            parts = vec![[0, 0, window.0, window.1]];
        }
        Ok(parts)
    }
}

#[test]
fn a_change_reaches_the_window_and_nothing_else_is_drawn() {
    let shared = Arc::new(Shared::default());
    let mut scene = Scene::new(shared.clone());
    let mut draw = |window| {
        #[cfg(windows)]
        let parts = scene.draw(window, None).unwrap();
        #[cfg(not(windows))]
        let parts = scene.draw(window).unwrap();
        (parts, scene.pixels.clone())
    };
    assert!(draw((40, 30)).0.is_empty());
    let image = DecodedImage::new(ironrdp_server::PixelFormat::RgbA32, 40, 30);
    shared.update(&image, &[]);
    assert_eq!(draw((40, 30)).0, [[0, 0, 40, 30]]);
    assert!(draw((40, 30)).0.is_empty());
    let area = InclusiveRectangle {
        left: 5,
        top: 6,
        right: 7,
        bottom: 8,
    };
    let mut frame = shared.frame();
    frame.pixels[(6 * 40 + 5) * 4] = 0xab;
    frame.dirty.add(&area);
    drop(frame);
    let (parts, pixels) = draw((40, 30));
    assert_eq!(parts, [[5, 6, 8, 9]]);
    assert_eq!(pixels[6 * 40 + 5], 0xab0000);
    // Another window size draws all of it, with the last picture.
    let (parts, pixels) = draw((80, 60));
    assert_eq!(parts, [[0, 0, 80, 60]]);
    assert_eq!(pixels[12 * 80 + 10], 0xab0000);
}
