//! Mouse and keyboard as if they were plugged in here. Windows quietly drops this
//! for programs that run as administrator, unless BreezeRDP does as well.
use super::plugs;
use crate::game::{hands::Device, line::Line, word::Pad};
use std::sync::{Arc, mpsc::Sender};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{XBUTTON1, XBUTTON2},
};

pub struct Real {
    line: Arc<Line>,
    /// Since the first gamepad.
    pads: Option<Sender<(u8, Option<Pad>)>>,
}

impl Real {
    pub fn new(line: Arc<Line>) -> Self {
        Self { line, pads: None }
    }
}

fn send(input: INPUT) {
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

fn mouse(flags: MOUSE_EVENT_FLAGS, (dx, dy): (i32, i32), data: i32) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data.cast_unsigned(),
                dwFlags: flags,
                ..Default::default()
            },
        },
    });
}

impl Device for Real {
    fn key(&mut self, code: u16, down: bool) {
        let mut flags = KEYEVENTF_SCANCODE;
        if code >> 8 != 0 {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        send(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: code & 0xff,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        });
    }

    fn button(&mut self, which: u8, down: bool) {
        let (press, release, data) = match which {
            0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            3 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
            _ => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
        };
        mouse(if down { press } else { release }, (0, 0), data.into());
    }

    fn wheel(&mut self, upright: bool, units: i16) {
        let flags = if upright {
            MOUSEEVENTF_WHEEL
        } else {
            MOUSEEVENTF_HWHEEL
        };
        mouse(flags, (0, 0), units.into());
    }

    fn slide(&mut self, x: i16, y: i16) {
        mouse(MOUSEEVENTF_MOVE, (x.into(), y.into()), 0);
    }

    fn place(&mut self, x: u16, y: u16) {
        // Of the main screen, which is the one that is filmed.
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
        mouse(flags, (x.into(), y.into()), 0);
    }

    fn pad(&mut self, which: u8, state: Option<Pad>) {
        let line = &self.line;
        let pads = self.pads.get_or_insert_with(|| plugs::start(line.clone()));
        // Without the driver nobody listens.
        let _ = pads.send((which, state));
    }
}
