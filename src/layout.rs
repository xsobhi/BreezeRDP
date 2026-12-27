//! One rendition per session. A client resizing its viewer never changes the
//! physical monitor, and cannot ask the host to exceed the selected profile.
//! The virtual screen of `breezerdp session` does take the size asked for.
use ironrdp_server::DesktopSize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Bytes per second from which a client gets all it can show.
const FAST: f64 = 375_000.;
/// How long a line has to be fast, or slow again, until that counts.
const HOLDS: Duration = Duration::from_secs(3);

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
    /// The limit on a fast line, if that is another one.
    full: Option<DesktopSize>,
    /// For `breezerdp session`: the client sees screens in their real size.
    seat: bool,
    sizes: Arc<Mutex<Sizes>>,
    /// Where the client last put the pointer.
    pointer: Arc<Mutex<Option<(u16, u16)>>>,
}

struct Sizes {
    current: DesktopSize,
    /// The line turned out to be fast.
    wide: bool,
    /// Since when it looks like the other kind.
    turning: Option<Instant>,
    /// What the client asked for last, whatever it got.
    first: Option<(u32, u32)>,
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
            full: None,
            seat: false,
            pointer: Arc::default(),
            sizes: Arc::new(Mutex::new(Sizes {
                current: limit,
                wide: false,
                turning: None,
                first: None,
                pending: None,
                place: Place::Page,
                #[cfg(target_os = "linux")]
                wanted: limit,
                #[cfg(target_os = "linux")]
                scale: 100,
            })),
        }
    }

    /// Starts with `limit`, and may grow to `full` on a fast line.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn growing(limit: DesktopSize, full: DesktopSize) -> Self {
        Self {
            full: Some(full),
            ..Self::new(limit)
        }
    }

    /// The size the client has when it connects. It gets no more than that, as
    /// some clients show bars to scroll instead of a smaller picture.
    pub fn greet(&self, width: u16, height: u16) {
        self.sizes.lock().unwrap().first = Some((width.into(), height.into()));
    }

    /// Takes the speed of the line in bytes per second. True when it turned out
    /// to be a fast one, or a slow one after all.
    pub fn line(&self, speed: f64, now: Instant) -> bool {
        if self.full.is_none() {
            return false;
        }
        let (wide, asked, size) = {
            let mut state = self.sizes.lock().unwrap();
            let turns = if state.wide {
                speed < FAST / 3.
            } else {
                speed >= FAST
            };
            if !turns {
                state.turning = None;
                return false;
            }
            // Mobile lines are fast for a moment at times.
            if now - *state.turning.get_or_insert(now) < HOLDS {
                return false;
            }
            state.turning = None;
            state.wide = !state.wide;
            let size = state.pending.unwrap_or(state.current);
            (state.wide, state.first, size)
        };
        if let Some((width, height)) = asked
            && let Some(next) = self.fit(width, height)
            && if wide {
                next.width > size.width
            } else {
                size.width > self.limit.width
            }
        {
            self.request(width, height);
        }
        true
    }

    pub fn wide(&self) -> bool {
        self.sizes.lock().unwrap().wide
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

    /// The largest size of the right shape in this one, within the limit.
    fn fit(&self, width: u32, height: u32) -> Option<DesktopSize> {
        if !(200..=8192).contains(&width) || !(200..=8192).contains(&height) {
            return None;
        }
        let (width, height) = if self.seat {
            (width, height)
        } else {
            let limit = self.full.filter(|_| self.wide()).unwrap_or(self.limit);
            let (w, h) = (u32::from(limit.width), u32::from(limit.height));
            let width = width.min(w).min(height * w / h) & !3;
            (width, (width * h / w) & !1)
        };
        (width >= 200 && height >= 200).then_some(DesktopSize {
            width: width as u16,
            height: height as u16,
        })
    }

    pub fn request(&self, width: u32, height: u32) {
        let Some(next) = self.fit(width, height) else {
            return;
        };
        let mut state = self.sizes.lock().unwrap();
        state.first = Some((width, height));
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
fn a_fast_line_gets_what_the_client_can_show() {
    let size = |width, height| DesktopSize { width, height };
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let after = |client: (u16, u16)| {
        let l = Layout::growing(size(1600, 900), size(2560, 1440));
        l.greet(client.0, client.1);
        assert!(l.apply().is_none(), "It starts small");
        // A moment is not enough.
        assert!(!l.line(FAST, at(0)) && !l.line(FAST / 2., at(4)));
        assert!(!l.line(FAST, at(5)) && !l.line(FAST, at(7)) && !l.wide());
        assert!(l.line(FAST, at(8)) && !l.line(FAST, at(20)) && l.wide());
        let wide = l.apply().map(|s| (s.width, s.height));
        // A line that is a little slower keeps it, a slow one does not.
        assert!(!l.line(FAST / 2., at(30)) && !l.line(FAST / 2., at(40)));
        assert!(!l.line(FAST / 4., at(50)) && l.line(FAST / 4., at(53)) && !l.wide());
        assert_eq!(l.apply().is_some(), wide.is_some());
        assert_eq!(l.current().width, 1600);
        wide
    };
    assert_eq!(after((1920, 1080)), Some((1920, 1080)));
    assert_eq!(after((2400, 1080)), Some((1920, 1080)));
    assert_eq!(after((3840, 2160)), Some((2560, 1440)));
    // Never smaller than it was.
    assert_eq!(after((1280, 720)), None);
    // What was asked for later counts, though it did not fit then.
    let l = Layout::growing(size(1600, 900), size(2560, 1440));
    l.request(2560, 1440);
    assert!(l.apply().is_none());
    assert!(!l.line(FAST, at(0)) && l.line(FAST, at(3)));
    assert_eq!(l.apply().unwrap().width, 2560);
    let l = Layout::new(size(1600, 900));
    assert!(!l.line(FAST, at(0)) && !l.line(FAST, at(3)));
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
