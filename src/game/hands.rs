//! The host's end of mouse, keyboard and gamepads: does what the viewer's words
//! say, and knows at any time what has to be let go of.
use super::word::{Pad, Word};
use std::collections::BTreeSet;

/// Makes Windows believe that somebody sits there.
pub trait Device {
    fn key(&mut self, code: u16, down: bool);
    fn button(&mut self, which: u8, down: bool);
    fn wheel(&mut self, upright: bool, units: i16);
    fn slide(&mut self, x: i16, y: i16);
    fn place(&mut self, x: u16, y: u16);
    /// None: unplug it.
    fn pad(&mut self, which: u8, state: Option<Pad>);
}

pub struct Hands<D: Device> {
    device: D,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<u8>,
    pads: BTreeSet<u8>,
}

impl<D: Device> Hands<D> {
    pub fn new(device: D) -> Self {
        Self {
            device,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            pads: BTreeSet::new(),
        }
    }

    pub fn does(&mut self, word: Word) {
        match word {
            Word::Key { code, down } => {
                if !matches!(code >> 8, 0 | 0xe0) || !matches!(code & 0xff, 1..0x80) {
                    return;
                }
                // Down again and again is how a held key repeats. Up only once.
                if down {
                    self.keys.insert(code);
                } else if !self.keys.remove(&code) {
                    return;
                }
                self.device.key(code, down);
            }
            Word::Button {
                which: which @ 0..5,
                down,
            } => {
                let new = if down {
                    self.buttons.insert(which)
                } else {
                    self.buttons.remove(&which)
                };
                if new {
                    self.device.button(which, down);
                }
            }
            Word::Wheel { upright, units } => self.device.wheel(upright, units),
            Word::Slide { x, y } => self.device.slide(x, y),
            Word::Place { x, y } => self.device.place(x, y),
            Word::Pad {
                which: which @ 0..4,
                state,
            } => {
                if state.is_some() {
                    self.pads.insert(which);
                } else if !self.pads.remove(&which) {
                    return;
                }
                self.device.pad(which, state);
            }
            Word::LetGo => self.let_go(),
            _ => {}
        }
    }

    /// Of all keys, buttons and sticks. Gamepads stay plugged in.
    pub fn let_go(&mut self) {
        for code in std::mem::take(&mut self.keys) {
            self.device.key(code, false);
        }
        for which in std::mem::take(&mut self.buttons) {
            self.device.button(which, false);
        }
        for &which in &self.pads {
            self.device.pad(which, Some(Pad::default()));
        }
    }
}

impl<D: Device> Drop for Hands<D> {
    fn drop(&mut self) {
        self.let_go();
        for &which in &self.pads {
            self.device.pad(which, None);
        }
    }
}
