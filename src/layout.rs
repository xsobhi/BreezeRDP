//! One rendition per session. A client resizing its viewer never changes the
//! physical monitor, and cannot ask the host to exceed the selected profile.
//! The virtual screen of `breezerdp session` does take the size asked for.
use ironrdp_server::DesktopSize;
use std::sync::{Arc, Mutex};

/// What a seat shows, and with that who decides about its size.
#[derive(Clone, PartialEq)]
#[cfg_attr(not(target_os = "linux"), expect(dead_code))]
pub enum Place {
    /// The list of displays, drawn in the size of the client.
    Page,
    /// Our own desktop on this display follows the client.
    Own(String),
    /// A display somebody else set up keeps its size.
    Other,
}

#[derive(Clone)]
pub struct Layout {
    limit: DesktopSize,
    /// For `breezerdp session`: the client sees screens in their real size.
    seat: bool,
    sizes: Arc<Mutex<Sizes>>,
    /// Where the client last put the pointer.
    pointer: Arc<Mutex<Option<(u16, u16)>>>,
}

struct Sizes {
    current: DesktopSize,
    pending: Option<DesktopSize>,
    place: Place,
    /// Asked for by the client last.
    #[cfg(target_os = "linux")]
    wanted: DesktopSize,
    /// Percent.
    #[cfg(target_os = "linux")]
    scale: u32,
}

impl Layout {
    pub fn new(limit: DesktopSize) -> Self {
        Self {
            limit,
            seat: false,
            pointer: Arc::default(),
            sizes: Arc::new(Mutex::new(Sizes {
                current: limit,
                pending: None,
                place: Place::Page,
                #[cfg(target_os = "linux")]
                wanted: limit,
                #[cfg(target_os = "linux")]
                scale: 100,
            })),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn session(now: DesktopSize) -> Self {
        Self {
            seat: true,
            ..Self::new(now)
        }
    }

    pub fn point(&self, x: u16, y: u16) {
        *self.pointer.lock().unwrap() = Some((x, y));
    }

    pub fn pointed(&self) -> Option<(u16, u16)> {
        *self.pointer.lock().unwrap()
    }

    pub fn seat(&self) -> bool {
        self.seat
    }

    #[cfg(target_os = "linux")]
    pub fn put(&self, place: Place) {
        self.sizes.lock().unwrap().place = place;
    }

    #[cfg(target_os = "linux")]
    pub fn place(&self) -> Place {
        self.sizes.lock().unwrap().place.clone()
    }

    #[cfg(target_os = "linux")]
    pub fn wanted(&self) -> DesktopSize {
        self.sizes.lock().unwrap().wanted
    }

    #[cfg(target_os = "linux")]
    pub fn scale(&self) -> u32 {
        self.sizes.lock().unwrap().scale
    }

    /// Take a scale in percent. True if it is another one.
    #[cfg(target_os = "linux")]
    pub fn rescale(&self, scale: u32) -> bool {
        let mut state = self.sizes.lock().unwrap();
        (100..=500).contains(&scale) && std::mem::replace(&mut state.scale, scale) != scale
    }

    /// The seat shows a screen of this size now.
    #[cfg(target_os = "linux")]
    pub fn moved(&self, (width, height): (usize, usize)) -> anyhow::Result<()> {
        anyhow::ensure!(self.seat, "Monitor changed. Restart sharing.");
        self.sizes.lock().unwrap().change(DesktopSize {
            width: width as u16,
            height: height as u16,
        });
        Ok(())
    }

    pub fn current(&self) -> DesktopSize {
        self.sizes.lock().unwrap().current
    }

    pub fn request(&self, width: u32, height: u32) {
        if !(200..=8192).contains(&width) || !(200..=8192).contains(&height) {
            return;
        }
        let (width, height) = if self.seat {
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
        #[cfg(target_os = "linux")]
        {
            state.wanted = next;
        }
        if !self.seat || state.place != Place::Other {
            state.change(next);
        }
    }

    // Only switch the input mapping when the encoder is also switching.
    pub fn apply(&self) -> Option<DesktopSize> {
        let mut state = self.sizes.lock().unwrap();
        #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
        let mut size = state.pending.take()?;
        #[cfg(target_os = "linux")]
        if let Place::Own(name) = &state.place {
            match crate::x11::resize(name, size, state.scale) {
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

impl Sizes {
    fn change(&mut self, next: DesktopSize) {
        let same = (self.current.width, self.current.height) == (next.width, next.height);
        self.pending = (!same).then_some(next);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_foreign_display_keeps_its_size() {
    let l = Layout::session(DesktopSize {
        width: 1600,
        height: 900,
    });
    l.request(1000, 700);
    assert_eq!(l.apply().unwrap().width, 1000);
    l.put(Place::Other);
    l.moved((1920, 1080)).unwrap();
    assert_eq!(l.apply().unwrap().width, 1920);
    l.request(800, 600);
    assert!(l.apply().is_none());
    assert_eq!((l.current().width, l.wanted().width), (1920, 800));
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
