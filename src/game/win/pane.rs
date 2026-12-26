//! What the threads of game mode in the viewer share: the window's, the
//! connection's, the player's and the gamepads'.
use super::{gpu::Gpu, nv12::Nv12, play::Stage, show::Label};
use crate::{
    game::{
        grip::Grip,
        line::Line,
        numbers::{Numbers, Way},
        recv::Whole,
        word::{Hint, Word},
    },
    viewer::viewport,
};
use anyhow::Result;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::sync::mpsc::WeakSender;

#[derive(Default)]
pub struct Pane {
    /// Zero: none, in tests.
    pub window: isize,
    /// The desktop as the mouse knows it. Pictures go exactly over it.
    pub desktop: Mutex<(usize, usize)>,
    pub labels: Mutex<Vec<Label>>,
    pub numbers: Mutex<Numbers>,
    pub rtt: Mutex<Duration>,
    /// The first picture is in the window.
    pub shown: AtomicBool,
    pub over: AtomicBool,
    /// The signed-in session takes keyboard and mouse, except for what a game holds.
    pub beside: AtomicBool,
    pub pictures: Mutex<Option<WeakSender<Option<Whole>>>>,
    /// To the host, while there is a connection.
    pub line: Mutex<Option<Arc<Line>>>,
    pub grip: Mutex<Grip>,
    /// The window has the focus.
    pub active: AtomicBool,
    /// For each gamepad, the heavy motor in the lower half.
    pub rumble: [AtomicU16; 4],
    /// For the person.
    pub notice: Mutex<Option<String>>,
}

impl Pane {
    pub fn tell(&self, notice: &str) {
        *self.notice.lock().unwrap() = Some(notice.into());
    }

    /// What the host says.
    pub fn told(&self, word: Word) {
        match word {
            Word::Pointer { hidden } => self.grip.lock().unwrap().pointer(hidden),
            Word::Rumble {
                which: which @ 0..4,
                heavy,
                light,
            } => {
                let both = u16::from_le_bytes([heavy, light]);
                self.rumble[usize::from(which)].store(both, Relaxed);
            }
            Word::Hint(hint) => self.tell(match hint {
                Hint::ViewOnly => "You can only watch: the other computer allows no control",
                Hint::NoPadDriver => {
                    "Gamepads need the ViGEmBus driver on the other computer. Its window says more"
                }
                Hint::NoSound => "The other computer has no speakers, so there is no sound",
            }),
            _ => {}
        }
    }
}

/// For a test: every picture of the viewer, after the decoder.
#[cfg(test)]
pub type Watch = Box<dyn FnMut(&Way, &Gpu, &Nv12) + Send>;
#[cfg(test)]
pub static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

pub struct Onto(pub Arc<Pane>);

impl Stage for Onto {
    fn place(&self, (width, height): (u32, u32)) -> [u32; 4] {
        let desktop = *self.0.desktop.lock().unwrap();
        let desktop = (desktop.0.max(1), desktop.1.max(1));
        let place = viewport((width as usize, height as usize), desktop);
        [place.0, place.1, place.2, place.3].map(|v| v as u32)
    }
    fn labels(&self) -> Vec<Label> {
        self.0.labels.lock().unwrap().clone()
    }
    #[cfg_attr(not(test), allow(unused_variables))]
    fn passed(&mut self, way: &Way, gpu: &Gpu, picture: &Nv12) -> Result<()> {
        #[cfg(test)]
        if let Some(watch) = &mut *WATCH.lock().unwrap() {
            watch(way, gpu, picture);
        }
        self.0.numbers.lock().unwrap().add(*way);
        if way.shown.is_some() {
            self.0.shown.store(true, Relaxed);
        }
        Ok(())
    }
}
