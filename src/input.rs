use crate::layout::Layout;
use anyhow::{Context, Result};
use enigo::{
    Axis, Button, Coordinate,
    Direction::{self, Press, Release},
    Enigo, Keyboard, Mouse, Settings,
};
use ironrdp_server::{KeyboardEvent, MouseButton, MouseEvent, RdpServerInputHandler};
use minifb::Key::{self, *};

// Physical keys. Columns are minifb, RDP Set 1 (including E0), Linux
// evdev and macOS virtual key. Host keyboard layout determines characters.
const KEYS: &[(Key, u16, u16, u16)] = &[
    (Escape, 1, 1, 53),
    (Key1, 2, 2, 18),
    (Key2, 3, 3, 19),
    (Key3, 4, 4, 20),
    (Key4, 5, 5, 21),
    (Key5, 6, 6, 23),
    (Key6, 7, 7, 22),
    (Key7, 8, 8, 26),
    (Key8, 9, 9, 28),
    (Key9, 10, 10, 25),
    (Key0, 11, 11, 29),
    (Minus, 12, 12, 27),
    (Equal, 13, 13, 24),
    (Backspace, 14, 14, 51),
    (Tab, 15, 15, 48),
    (Q, 16, 16, 12),
    (W, 17, 17, 13),
    (E, 18, 18, 14),
    (R, 19, 19, 15),
    (T, 20, 20, 17),
    (Y, 21, 21, 16),
    (U, 22, 22, 32),
    (I, 23, 23, 34),
    (O, 24, 24, 31),
    (P, 25, 25, 35),
    (LeftBracket, 26, 26, 33),
    (RightBracket, 27, 27, 30),
    (Enter, 28, 28, 36),
    (LeftCtrl, 29, 29, 59),
    (A, 30, 30, 0),
    (S, 31, 31, 1),
    (D, 32, 32, 2),
    (F, 33, 33, 3),
    (G, 34, 34, 5),
    (H, 35, 35, 4),
    (J, 36, 36, 38),
    (K, 37, 37, 40),
    (L, 38, 38, 37),
    (Semicolon, 39, 39, 41),
    (Apostrophe, 40, 40, 39),
    (Backquote, 41, 41, 50),
    (LeftShift, 42, 42, 56),
    (Backslash, 43, 43, 42),
    (Z, 44, 44, 6),
    (X, 45, 45, 7),
    (C, 46, 46, 8),
    (V, 47, 47, 9),
    (B, 48, 48, 11),
    (N, 49, 49, 45),
    (M, 50, 50, 46),
    (Comma, 51, 51, 43),
    (Period, 52, 52, 47),
    (Slash, 53, 53, 44),
    (RightShift, 54, 54, 60),
    (NumPadAsterisk, 55, 55, 67),
    (LeftAlt, 56, 56, 58),
    (Space, 57, 57, 49),
    (CapsLock, 58, 58, 57),
    (F1, 59, 59, 122),
    (F2, 60, 60, 120),
    (F3, 61, 61, 99),
    (F4, 62, 62, 118),
    (F5, 63, 63, 96),
    (F6, 64, 64, 97),
    (F7, 65, 65, 98),
    (F8, 66, 66, 100),
    (F9, 67, 67, 101),
    (F10, 68, 68, 109),
    (F11, 87, 87, 103),
    (F12, 88, 88, 111),
    (NumLock, 69, 69, 71),
    (ScrollLock, 70, 70, 107),
    (NumPad7, 71, 71, 89),
    (NumPad8, 72, 72, 91),
    (NumPad9, 73, 73, 92),
    (NumPadMinus, 74, 74, 78),
    (NumPad4, 75, 75, 86),
    (NumPad5, 76, 76, 87),
    (NumPad6, 77, 77, 88),
    (NumPadPlus, 78, 78, 69),
    (NumPad1, 79, 79, 83),
    (NumPad2, 80, 80, 84),
    (NumPad3, 81, 81, 85),
    (NumPad0, 82, 82, 82),
    (NumPadDot, 83, 83, 65),
    (NumPadEnter, 0xe01c, 96, 76),
    (RightCtrl, 0xe01d, 97, 62),
    (NumPadSlash, 0xe035, 98, 75),
    (RightAlt, 0xe038, 100, 61),
    (Home, 0xe047, 102, 115),
    (Up, 0xe048, 103, 126),
    (PageUp, 0xe049, 104, 116),
    (Left, 0xe04b, 105, 123),
    (Right, 0xe04d, 106, 124),
    (End, 0xe04f, 107, 119),
    (Down, 0xe050, 108, 125),
    (PageDown, 0xe051, 109, 121),
    (Insert, 0xe052, 110, 114),
    (Delete, 0xe053, 111, 117),
    (LeftSuper, 0xe05b, 125, 55),
    (RightSuper, 0xe05c, 126, 54),
];

pub fn scan(key: Key) -> Option<u16> {
    KEYS.iter().find(|row| row.0 == key).map(|row| row.1)
}

// Keys the viewer cannot see but Windows' own client sends, for Linux:
// RDP Set 1 and evdev.
#[cfg(target_os = "linux")]
const MORE: &[(u16, u16)] = &[
    (0x54, 99),
    (0x56, 86),
    (0x59, 117),
    (0x64, 183),
    (0x65, 184),
    (0x66, 185),
    (0x67, 186),
    (0x68, 187),
    (0x69, 188),
    (0x6a, 189),
    (0x6b, 190),
    (0x6c, 191),
    (0x6d, 192),
    (0x6e, 193),
    (0x70, 93),
    (0x73, 89),
    (0x76, 194),
    (0x79, 92),
    (0x7b, 94),
    (0x7d, 124),
    (0x7e, 121),
    (0xe010, 165),
    (0xe019, 163),
    (0xe020, 113),
    (0xe021, 140),
    (0xe022, 164),
    (0xe024, 166),
    (0xe02e, 114),
    (0xe030, 115),
    (0xe032, 172),
    (0xe037, 99),
    (0xe046, 119),
    (0xe05d, 127),
    (0xe06c, 155),
    (PAUSE, 119),
];
const PAUSE: u16 = 0xe11d;
/// The key next to the left Shift, and the one for menus.
#[cfg(target_os = "macos")]
const MORE: &[(u16, u16)] = &[(0x56, 10), (0xe05d, 110)];

pub fn native(scan: u16) -> Option<u16> {
    #[cfg(target_os = "macos")]
    if let Some((_, key)) = MORE.iter().find(|row| row.0 == scan) {
        return Some(*key);
    }
    #[cfg(target_os = "linux")]
    if let Some((_, key)) = MORE.iter().find(|row| row.0 == scan) {
        return Some(key + 8);
    }
    let row = KEYS.iter().find(|row| row.1 == scan)?;
    Some(if cfg!(windows) {
        row.1
    } else if cfg!(target_os = "macos") {
        row.3
    } else {
        row.2 + 8
    })
}

pub struct Controller {
    device: Option<Enigo>,
    remote: Layout,
    local: (i32, i32),
    held: Vec<Button>,
    keys: Vec<u16>,
    /// Pause arrives as two keys, the second of which looks like Num Lock.
    pause: bool,
    wheel: [i32; 2],
    #[cfg(target_os = "macos")]
    board: crate::mac::keys::Board,
    /// The display and, if it is not ours, how it takes keys.
    #[cfg(target_os = "linux")]
    at: Option<(String, Option<crate::x11::Keys>)>,
}

impl Controller {
    /// For one X display of a seat.
    #[cfg(target_os = "linux")]
    pub fn at(name: &str, remote: Layout, foreign: bool) -> Result<Self> {
        let device = Enigo::new(&Settings {
            linux_delay: 0,
            x11_display: Some(name.into()),
            ..Settings::default()
        })?;
        let keys = foreign.then(|| crate::x11::keys(name)).transpose()?;
        let mut new = Self::new(false, remote)?;
        new.device = Some(device);
        new.at = Some((name.into(), keys));
        Ok(new)
    }
    pub fn new(allowed: bool, remote: Layout) -> Result<Self> {
        let mut device = None;
        let mut local = (0, 0);
        if allowed {
            #[cfg(target_os = "linux")]
            anyhow::ensure!(
                std::env::var_os("WAYLAND_DISPLAY").is_none(),
                "Remote control requires an X11 session. Use view-only mode on Wayland."
            );
            let enigo = Enigo::new(&Settings {
                linux_delay: 0,
                ..Settings::default()
            })
            .context("Input permission or device unavailable")?;
            local = enigo.main_display()?;
            device = Some(enigo);
        }
        Ok(Self {
            device,
            remote,
            local,
            held: Vec::new(),
            keys: Vec::new(),
            pause: false,
            wheel: [0; 2],
            #[cfg(target_os = "macos")]
            board: Default::default(),
            #[cfg(target_os = "linux")]
            at: None,
        })
    }
    fn key(&mut self, scan: u16, direction: Direction) {
        if scan == 0x45 && std::mem::take(&mut self.pause) {
            return;
        }
        self.pause = scan == PAUSE;
        #[cfg(target_os = "macos")]
        {
            use enigo::Key::{VolumeDown, VolumeMute, VolumeUp};
            let loud = [
                (0xe020, VolumeMute),
                (0xe02e, VolumeDown),
                (0xe030, VolumeUp),
            ];
            if let Some((_, key)) = loud.into_iter().find(|row| row.0 == scan) {
                if let Some(d) = self.device.as_mut().filter(|_| direction == Press) {
                    let _ = d.key(key, Direction::Click);
                }
            } else if let Some(key) = native(scan) {
                let acts = self.board.key(scan, key, direction == Press);
                self.act(acts);
            }
        }
        #[cfg(not(target_os = "macos"))]
        if let (Some(d), Some(k)) = (&mut self.device, native(scan)) {
            #[cfg(target_os = "linux")]
            let k = if let Some((_, Some(keys))) = &self.at {
                let k = keys.moved.iter().find(|m| m.0 == k).map_or(k, |m| m.1);
                // The client repeats a held key. The display does so itself,
                // or leaves it to us.
                if direction == Press && self.keys.contains(&k) {
                    if !keys.repeats {
                        let _ = d.raw(k, Release);
                        let _ = d.raw(k, Press);
                    }
                    return;
                }
                k
            } else {
                k
            };
            self.keys.retain(|key| *key != k);
            if direction == Press {
                self.keys.push(k);
            }
            let _ = d.raw(k, direction);
        }
    }
    #[cfg(target_os = "macos")]
    fn act(&mut self, acts: Vec<crate::mac::keys::Act>) {
        use crate::mac::keys::{Act, press};
        let Some(d) = &mut self.device else {
            return;
        };
        for act in acts {
            match act {
                Act::Key(key, down) => {
                    self.keys.retain(|k| *k != key);
                    if down {
                        self.keys.push(key);
                    }
                    let _ = d.raw(key, if down { Press } else { Release });
                }
                Act::Text(text) => press(0, &text.encode_utf16().collect::<Vec<_>>()),
            }
        }
    }
    /// The client is gone or starts afresh: nothing may stay pressed.
    pub fn release(&mut self) {
        self.pause = false;
        #[cfg(target_os = "macos")]
        self.board.clear();
        self.wheel = [0; 2];
        if let Some(d) = &mut self.device {
            for key in self.keys.drain(..) {
                let _ = d.raw(key, Release);
            }
            for button in self.held.drain(..) {
                let _ = d.button(button, Release);
            }
        }
    }
    /// Make Caps Lock and Num Lock what they are at the client.
    #[cfg(target_os = "linux")]
    fn lock(&mut self, flags: ironrdp_pdu::input::fast_path::SynchronizeFlags) {
        use ironrdp_pdu::input::fast_path::SynchronizeFlags as Flags;
        let Some((name, _)) = &self.at else {
            return;
        };
        let Ok((caps, num)) = crate::x11::locks(name) else {
            return;
        };
        for (on, flag, scan) in [(caps, Flags::CAPS_LOCK, 58), (num, Flags::NUM_LOCK, 69)] {
            if on != flags.contains(flag) {
                self.key(scan, Press);
                self.key(scan, Release);
            }
        }
    }
    fn position(&mut self, x: u16, y: u16) {
        self.remote.point(x, y);
        if let Some(d) = &mut self.device {
            let remote = self.remote.current();
            // The screen of a seat always has the size the client sees.
            let local = if self.remote.seat() {
                (remote.width.into(), remote.height.into())
            } else {
                self.local
            };
            let x = scale(x, remote.width, local.0);
            let y = scale(y, remote.height, local.1);
            let _ = d.move_mouse(x, y, Coordinate::Abs);
        }
    }
    fn scroll(&mut self, value: i32, axis: Axis) {
        let pending = &mut self.wheel[usize::from(axis == Axis::Vertical)];
        *pending += value;
        let ticks = *pending / 120;
        *pending %= 120;
        if ticks != 0
            && let Some(d) = &mut self.device
        {
            let _ = d.scroll(ticks, axis);
        }
    }
}

fn set1(code: u8, extended: bool, extended1: bool) -> u16 {
    u16::from(code) | u16::from(extended) * 0xe000 | u16::from(extended1) * 0xe100
}

fn scale(value: u16, remote: u16, local: i32) -> i32 {
    let span = i64::from(remote.saturating_sub(1)).max(1);
    ((i64::from(value).min(span) * i64::from(local - 1) + span / 2) / span) as i32
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.release();
    }
}
impl RdpServerInputHandler for Controller {
    fn keyboard(&mut self, e: KeyboardEvent) {
        match e {
            KeyboardEvent::Pressed {
                code,
                extended,
                extended1,
            } => self.key(set1(code, extended, extended1), Press),
            KeyboardEvent::Released {
                code,
                extended,
                extended1,
            } => self.key(set1(code, extended, extended1), Release),
            KeyboardEvent::Synchronize(_flags) => {
                self.release();
                #[cfg(target_os = "linux")]
                self.lock(_flags);
                #[cfg(target_os = "macos")]
                {
                    use ironrdp_pdu::input::fast_path::SynchronizeFlags as Flags;
                    if self.board.caps(_flags.contains(Flags::CAPS_LOCK)) {
                        self.key(58, Press);
                        self.key(58, Release);
                    }
                }
            }
            #[cfg(target_os = "macos")]
            KeyboardEvent::UnicodePressed(unit) => {
                let acts = self.board.text(unit, native);
                self.act(acts);
            }
            #[cfg(not(target_os = "macos"))]
            KeyboardEvent::UnicodePressed(unit) => {
                if let (Some(d), Some(c)) = (&mut self.device, char::from_u32(u32::from(unit))) {
                    let _ = d.key(enigo::Key::Unicode(c), Direction::Click);
                }
            }
            _ => {}
        }
    }
    fn mouse(&mut self, e: MouseEvent) {
        if self.device.is_none() {
            return;
        }
        match e {
            MouseEvent::Move { x, y } => self.position(x, y),
            MouseEvent::Button {
                x,
                y,
                button,
                pressed,
            } => {
                self.position(x, y);
                let b = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::X1 => Button::Back,
                    MouseButton::X2 => Button::Forward,
                    _ => return,
                };
                #[cfg(target_os = "macos")]
                if pressed {
                    let acts = self.board.settle();
                    self.act(acts);
                }
                if pressed && !self.held.contains(&b) {
                    self.held.push(b);
                }
                if !pressed {
                    self.held.retain(|v| *v != b);
                }
                if let Some(d) = &mut self.device {
                    let _ = d.button(b, if pressed { Press } else { Release });
                }
            }
            MouseEvent::VerticalScroll { value } => self.scroll(-i32::from(value), Axis::Vertical),
            MouseEvent::HorizontalScroll { value } => {
                self.scroll(i32::from(value), Axis::Horizontal)
            }
            // FreeRDP's own input channel, in 1/65536 of the usual units.
            MouseEvent::Scroll { x, y } => {
                self.scroll(x / 65536, Axis::Horizontal);
                self.scroll(-(y / 65536), Axis::Vertical);
            }
            _ => {}
        }
    }
}

#[test]
fn mapping() {
    assert_eq!(scale(1023, 1024, 1920), 1919);
    assert_eq!(scale(65535, 1024, 1920), 1919);
    assert_eq!(scale(0, 1024, 1920), 0);
    for &(k, s, _, _) in KEYS {
        assert_eq!(scan(k), Some(s));
        assert!(native(s).is_some());
        assert_eq!(KEYS.iter().filter(|row| row.1 == s).count(), 1);
        #[cfg(target_os = "linux")]
        assert!(MORE.iter().all(|row| row.0 != s));
    }
    #[cfg(target_os = "linux")]
    for (scan, key) in [
        (set1(0x37, true, false), 107),
        (set1(0x5b, true, false), 133),
    ] {
        assert_eq!(native(scan), Some(key), "Print and Super");
    }
}
