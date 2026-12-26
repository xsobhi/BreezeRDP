//! The host's end of everything but the pictures: what the viewer does here, and
//! what it has to know of this computer.
use super::{inject::Real, listen::Listen};
use crate::game::{
    hands::Hands,
    line::Line,
    word::{Hint, Word},
};
use quinn::Connection;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{MissedTickBehavior, interval};
use windows::Win32::UI::{Accessibility::MOUSEKEYS, WindowsAndMessaging::*};

/// The viewer says something ten times a second. After this long the line is gone,
/// and no key stays down.
const SILENCE: Duration = Duration::from_millis(500);

pub struct Desk {
    connection: Connection,
    line: Arc<Line>,
    /// None: the viewer may only watch.
    hands: Mutex<Option<Hands<Real>>>,
    sound: Mutex<Option<Listen>>,
}

impl Desk {
    /// Call inside the runtime. Ends with the connection.
    pub fn open(connection: &Connection, control: bool) -> Arc<Self> {
        let line = Arc::new(Line::new(connection.clone()));
        let desk = Arc::new(Self {
            connection: connection.clone(),
            hands: Mutex::new(control.then(|| Hands::new(Real::new(line.clone())))),
            sound: Mutex::new(None),
            line,
        });
        if !control {
            desk.line.say([Word::Hint(Hint::ViewOnly)]);
        }
        let line = desk.line.clone();
        tokio::spawn(async move { line.run().await });
        tokio::spawn(desk.clone().watch());
        desk
    }

    pub fn hear(&self, packet: &[u8]) {
        for word in self.line.hear(packet) {
            if let Word::Sound(on) = word {
                let sound = || Listen::start(self.connection.clone(), self.line.clone());
                *self.sound.lock().unwrap() = on.then(sound);
            } else if let Some(hands) = &mut *self.hands.lock().unwrap() {
                hands.does(word);
            }
        }
    }

    async fn watch(self: Arc<Self>) {
        let _pointer = Shown::new();
        let mut tick = interval(Duration::from_millis(8));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (mut told, mut before) = (None, None);
        let mut free = false;
        while self.connection.close_reason().is_none() {
            tick.tick().await;
            let quiet = self.line.silence() > SILENCE;
            if quiet && !free {
                self.hands.lock().unwrap().as_mut().map(Hands::let_go);
            }
            free = quiet;
            // Twice the same, because some games let it flicker.
            let now = hidden();
            if now != told && now == before {
                told = now;
                self.line.say(now.map(|hidden| Word::Pointer { hidden }));
            }
            before = now;
        }
        // Lets go of everything and unplugs the gamepads.
        *self.hands.lock().unwrap() = None;
        *self.sound.lock().unwrap() = None;
    }
}

/// Whether a program has hidden the pointer. None: Windows does not say, or has
/// none because there is no mouse.
fn hidden() -> Option<bool> {
    let mut about = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetCursorInfo(&mut about).ok()?;
        (GetSystemMetrics(SM_MOUSEPRESENT) != 0).then_some(about.flags.0 & CURSOR_SHOWING.0 == 0)
    }
}

/// A computer without a mouse has no pointer, so nobody could tell whether a game
/// hides it. With Windows' keyboard mouse switched on it has one. Put back at the
/// end, and not stored for the next start.
struct Shown(Option<MOUSEKEYS>);

fn keys(action: SYSTEM_PARAMETERS_INFO_ACTION, keys: &mut MOUSEKEYS) -> bool {
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    let data = Some((&raw mut *keys).cast());
    unsafe { SystemParametersInfoW(action, keys.cbSize, data, none).is_ok() }
}

impl Shown {
    fn new() -> Self {
        let mut before = MOUSEKEYS {
            cbSize: size_of::<MOUSEKEYS>() as u32,
            ..Default::default()
        };
        let mouse = unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } != 0;
        if mouse || !keys(SPI_GETMOUSEKEYS, &mut before) {
            return Self(None);
        }
        let mut now = before;
        // The number pad stays a number pad while Num Lock is on.
        now.dwFlags = MKF_MOUSEKEYSON | MKF_AVAILABLE;
        Self(keys(SPI_SETMOUSEKEYS, &mut now).then_some(before))
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        if let Some(before) = &mut self.0 {
            keys(SPI_SETMOUSEKEYS, before);
        }
    }
}
