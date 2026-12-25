//! One rendition per session. A client resizing its viewer never changes the
//! physical monitor, and cannot ask the host to exceed the selected profile.
//! The virtual screen of `breezerdp session` does take the size asked for.
#[cfg(target_os = "linux")]
use anyhow::{Result, ensure};
use ironrdp_server::DesktopSize;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Layout {
    limit: DesktopSize,
    /// The screen is ours to resize.
    own: bool,
    sizes: Arc<Mutex<Sizes>>,
}

struct Sizes {
    current: DesktopSize,
    pending: Option<DesktopSize>,
    /// Percent.
    #[cfg(target_os = "linux")]
    scale: u32,
}

impl Layout {
    pub fn new(limit: DesktopSize) -> Self {
        Self {
            limit,
            own: false,
            sizes: Arc::new(Mutex::new(Sizes {
                current: limit,
                pending: None,
                #[cfg(target_os = "linux")]
                scale: 100,
            })),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn session(now: DesktopSize) -> Self {
        Self {
            own: true,
            ..Self::new(now)
        }
    }

    pub fn own(&self) -> bool {
        self.own
    }

    /// The new scale in percent, if it changed.
    #[cfg(target_os = "linux")]
    pub fn rescale(&self, scale: u32) -> Option<u32> {
        let mut state = self.sizes.lock().unwrap();
        let known = (100..=500).contains(&scale) && self.own && state.scale != scale;
        known.then(|| {
            state.scale = scale;
            scale
        })
    }

    /// The screen has another size without us.
    #[cfg(target_os = "linux")]
    pub fn moved(&self, width: usize, height: usize) -> Result<()> {
        ensure!(self.own, "Monitor changed. Restart sharing.");
        self.request(width as u32, height as u32);
        Ok(())
    }

    pub fn current(&self) -> DesktopSize {
        self.sizes.lock().unwrap().current
    }

    pub fn request(&self, width: u32, height: u32) {
        if !(200..=8192).contains(&width) || !(200..=8192).contains(&height) {
            return;
        }
        let (width, height) = if self.own {
            (width, height)
        } else {
            let (w, h) = (u32::from(self.limit.width), u32::from(self.limit.height));
            let width = width.min(w).min(height * w / h) & !3;
            (width, (width * h / w) & !1)
        };
        if width < 200 || height < 200 {
            return;
        }
        let next = DesktopSize {
            width: width as u16,
            height: height as u16,
        };
        let mut state = self.sizes.lock().unwrap();
        state.pending = (state.current.width != next.width || state.current.height != next.height)
            .then_some(next);
    }

    // Only switch the input mapping when the encoder is also switching.
    pub fn apply(&self) -> Option<DesktopSize> {
        let mut state = self.sizes.lock().unwrap();
        #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
        let mut size = state.pending.take()?;
        #[cfg(target_os = "linux")]
        if self.own {
            match crate::x11::resize(size, state.scale) {
                Ok(got) => size = got,
                Err(e) => {
                    eprintln!("The desktop keeps its size: {e:#}");
                    return None;
                }
            }
            if (size.width, size.height) == (state.current.width, state.current.height) {
                return None;
            }
        }
        state.current = size;
        Some(size)
    }
}

#[test]
fn resize_preserves_aspect_and_limits() {
    let l = Layout::new(DesktopSize {
        width: 1600,
        height: 900,
    });
    l.request(500, 500);
    l.request(1200, 450);
    assert_eq!(l.current().width, 1600);
    let s = l.apply().unwrap();
    assert_eq!((s.width, s.height), (800, 450));
    l.request(800, 450);
    l.request(8000, 200);
    l.request(u32::MAX, 500);
    assert!(l.apply().is_none());
    l.request(8192, 8192);
    assert_eq!(l.apply().unwrap().width, 1600);
    l.request(600, 600);
    l.request(1600, 900);
    assert!(l.apply().is_none());
}
