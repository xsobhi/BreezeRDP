//! Keys as somebody at Windows or at a phone means them. Ctrl works as Command
//! there, as the Windows key does, and some shortcuts have others on a Mac.
//! Phones send most letters as text, not as keys.
use std::ffi::c_void;

const CMD: u16 = 55;
const SHIFT: u16 = 56;
const OPTION: u16 = 58;
const CONTROL: u16 = 59;
const RIGHT_SHIFT: u16 = 60;
const RIGHT_OPTION: u16 = 61;
const TAB: u16 = 48;

/// Set 1, as the client sends them.
mod scan {
    pub const CTRL: u16 = 29;
    pub const RIGHT_CTRL: u16 = 0xe01d;
    pub const SHIFT: u16 = 42;
    pub const RIGHT_SHIFT: u16 = 54;
    pub const ALT: u16 = 56;
    pub const RIGHT_ALT: u16 = 0xe038;
    pub const WIN: u16 = 0xe05b;
    pub const RIGHT_WIN: u16 = 0xe05c;
    pub const CAPS: u16 = 58;
    pub const Y: u16 = 21;
    pub const MODIFIERS: [u16; 8] = [
        CTRL,
        RIGHT_CTRL,
        SHIFT,
        RIGHT_SHIFT,
        ALT,
        RIGHT_ALT,
        WIN,
        RIGHT_WIN,
    ];
}

/// The keys of a US keyboard from these on, without and with Shift.
const ROWS: [(u16, &str, &str); 5] = [
    (2, "1234567890-=", "!@#$%^&*()_+"),
    (16, "qwertyuiop[]", "QWERTYUIOP{}"),
    (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    (57, " ", " "),
];

/// Where a character is on that keyboard, and whether with Shift.
fn find(c: char) -> Option<(u16, bool)> {
    ROWS.iter().find_map(|(from, plain, shifted)| {
        let at = |row: &str| row.find(c).map(|i| from + i as u16);
        at(plain)
            .map(|scan| (scan, false))
            .or_else(|| at(shifted).map(|scan| (scan, true)))
    })
}

/// What it becomes with Shift.
fn raised(c: char) -> String {
    for (_, plain, shifted) in ROWS {
        if let Some(c) = plain.find(c).and_then(|i| shifted.get(i..=i)) {
            return c.into();
        }
    }
    c.to_uppercase().collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    /// A key of the Mac goes down or up.
    Key(u16, bool),
    /// This text, whatever the layout of the Mac is.
    Text(String),
}

#[derive(Default)]
pub struct Board {
    /// What the client holds: its key and ours for it.
    held: Vec<(u16, u16)>,
    /// The keys such as Command that we hold.
    with: Vec<u16>,
    caps: bool,
    /// The first half of a character that comes in two.
    half: Option<u16>,
}

impl Board {
    fn has(&self, scan: u16) -> bool {
        self.held.iter().any(|h| h.0 == scan)
    }

    fn win(&self) -> bool {
        self.has(scan::WIN) || self.has(scan::RIGHT_WIN)
    }

    /// Ctrl means Command. With the right Alt it is how Windows says AltGr.
    fn ctrl(&self) -> bool {
        self.has(scan::CTRL) && !self.has(scan::RIGHT_ALT)
    }

    fn shift(&self) -> bool {
        self.has(scan::SHIFT) || self.has(scan::RIGHT_SHIFT)
    }

    /// The Mac's own Control is the right Ctrl, or Ctrl and the Windows key.
    fn wanted(&self) -> Vec<u16> {
        let (win, ctrl) = (self.win(), self.ctrl());
        [
            (CONTROL, self.has(scan::RIGHT_CTRL) || win && ctrl),
            (CMD, win != ctrl),
            (OPTION, self.has(scan::ALT)),
            (RIGHT_OPTION, self.has(scan::RIGHT_ALT)),
            (SHIFT, self.has(scan::SHIFT)),
            (RIGHT_SHIFT, self.has(scan::RIGHT_SHIFT)),
        ]
        .into_iter()
        .filter_map(|(key, on)| on.then_some(key))
        .collect()
    }

    fn hold(&mut self, wanted: Vec<u16>, acts: &mut Vec<Act>) {
        let gone = self.with.iter().filter(|k| !wanted.contains(k));
        acts.extend(gone.map(|&k| Act::Key(k, false)));
        let new = wanted.iter().filter(|k| !self.with.contains(k));
        acts.extend(new.map(|&k| Act::Key(k, true)));
        self.with = wanted;
    }

    /// The same shortcut as a Mac has it, if it is another one there.
    fn chord(&self, scan: u16, key: u16) -> (u16, Vec<u16>) {
        const LEFT: u16 = 123;
        const RIGHT: u16 = 124;
        const BACKSPACE: u16 = 51;
        const DELETE: u16 = 117;
        const Z: u16 = 6;
        let mut with = self.wanted();
        let mut swap = |from: &[u16], to| {
            with.retain(|k| !from.contains(k));
            with.push(to);
        };
        let ctrl = self.ctrl() && !self.win();
        let alone = self.has(scan::ALT) && !self.ctrl() && !self.win();
        match key {
            // By words.
            LEFT | RIGHT | BACKSPACE | DELETE if ctrl => swap(&[CMD, OPTION], OPTION),
            // The next tab, and the next program.
            TAB if ctrl => swap(&[CMD], CONTROL),
            TAB if alone => swap(&[OPTION], CMD),
            // Redo.
            _ if ctrl && scan == scan::Y && !self.shift() => {
                swap(&[], SHIFT);
                return (Z, with);
            }
            _ => {}
        }
        (key, with)
    }

    /// A key of the client, which is `key` on a Mac.
    pub fn key(&mut self, scan: u16, key: u16, down: bool) -> Vec<Act> {
        let mut acts = Vec::new();
        if scan::MODIFIERS.contains(&scan) {
            self.held.retain(|h| h.0 != scan);
            if down {
                self.held.push((scan, key));
            }
            self.hold(self.wanted(), &mut acts);
        } else if down {
            self.caps ^= scan == scan::CAPS;
            let (key, with) = self.chord(scan, key);
            // These stay until the next key: whoever goes through programs with
            // Alt and Tab has not chosen before Alt is up.
            self.hold(with, &mut acts);
            self.held.retain(|h| h.0 != scan);
            self.held.push((scan, key));
            acts.push(Act::Key(key, true));
        } else if let Some(at) = self.held.iter().position(|h| h.0 == scan) {
            acts.push(Act::Key(self.held.remove(at).1, false));
        }
        acts
    }

    /// Before a click: what is held counts as it is at the client.
    pub fn settle(&mut self) -> Vec<Act> {
        let mut acts = Vec::new();
        self.hold(self.wanted(), &mut acts);
        acts
    }

    /// Half a character at most, as RDP sends them. `native` knows our keys.
    pub fn text(&mut self, unit: u16, native: impl Fn(u16) -> Option<u16>) -> Vec<Act> {
        let units = [self.half.take().unwrap_or_default(), unit];
        let units = &units[usize::from(units[0] == 0)..];
        if units.len() == 1 && (0xd800..0xdc00).contains(&unit) {
            self.half = Some(unit);
            return Vec::new();
        }
        let Some(c) = String::from_utf16(units)
            .ok()
            .and_then(|s| s.chars().next())
        else {
            return Vec::new();
        };
        let place = match c {
            '\u{8}' => Some((14, false)),
            '\t' => Some((15, false)),
            '\r' | '\n' => Some((28, false)),
            '\u{1b}' => Some((1, false)),
            _ => find(c),
        };
        let shortcut = self
            .wanted()
            .iter()
            .any(|k| ![SHIFT, RIGHT_SHIFT].contains(k));
        match place {
            Some((scan, raised)) if shortcut || c.is_control() => {
                let Some(key) = native(scan) else {
                    return Vec::new();
                };
                // Phones begin with a capital letter by themselves.
                let extra = raised && !c.is_alphabetic() && !self.shift();
                let mut acts = Vec::new();
                if extra {
                    acts.extend(self.key(scan::SHIFT, SHIFT, true));
                }
                acts.extend(self.key(scan, key, true));
                acts.extend(self.key(scan, key, false));
                if extra {
                    acts.extend(self.key(scan::SHIFT, SHIFT, false));
                }
                acts
            }
            _ if c.is_control() => Vec::new(),
            _ if self.shift() => vec![Act::Text(raised(c))],
            _ => vec![Act::Text(c.into())],
        }
    }

    /// Nothing is held any more. Caps Lock stays as it is.
    pub fn clear(&mut self) {
        (self.held, self.with, self.half) = Default::default();
    }

    /// Whether Caps Lock has to be pressed to be as it is at the client.
    pub fn caps(&self, on: bool) -> bool {
        self.caps != on
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *const c_void;
    fn CGEventKeyboardSetUnicodeString(event: *const c_void, len: usize, text: *const u16);
    fn CGEventSetFlags(event: *const c_void, flags: u64);
    fn CGEventPost(to: u32, event: *const c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(it: *const c_void);
}

/// Press a key and let it go, with nothing held. With a text, macOS takes that
/// for what the key means, up to 20 units.
pub fn press(key: u16, text: &[u16]) {
    for down in [true, false] {
        // SAFETY: the event is ours, and the text is copied into it.
        unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), key, down);
            if event.is_null() {
                return;
            }
            CGEventSetFlags(event, 0);
            if !text.is_empty() {
                CGEventKeyboardSetUnicodeString(event, text.len(), text.as_ptr());
            }
            CGEventPost(0, event);
            CFRelease(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::native;

    /// "+" and "-" for down and up.
    fn told(acts: &[Act]) -> String {
        let one = |act: &Act| match act {
            Act::Key(key, down) => format!("{}{key}", if *down { '+' } else { '-' }),
            Act::Text(text) => format!("'{text}'"),
        };
        acts.iter().map(one).collect::<Vec<_>>().join(" ")
    }

    impl Board {
        fn press(&mut self, scan: u16) -> String {
            told(&self.key(scan, native(scan).unwrap(), true))
        }
        fn lift(&mut self, scan: u16) -> String {
            told(&self.key(scan, native(scan).unwrap(), false))
        }
        fn types(&mut self, text: &str) -> String {
            let units = text.encode_utf16();
            let acts: Vec<_> = units.flat_map(|u| self.text(u, native)).collect();
            told(&acts)
        }
    }

    #[test]
    fn text_from_a_phone() {
        let mut board = Board::default();
        assert_eq!(board.types("aA!é"), "'a' 'A' '!' 'é'");
        assert_eq!(board.types("م😀"), "'م' '😀'");
        assert_eq!(board.types("\r\u{8}"), "+36 -36 +51 -51");
        // Its own Shift key, and then a letter as text.
        assert_eq!(board.press(scan::SHIFT), "+56");
        assert_eq!(board.types("a1é"), "'A' '!' 'É'");
        assert_eq!(board.lift(scan::SHIFT), "-56");
        assert_eq!(board.types("a"), "'a'");
    }

    #[test]
    fn ctrl_is_command() {
        for ctrl in [scan::CTRL, scan::WIN, scan::RIGHT_WIN] {
            let mut board = Board::default();
            assert_eq!(board.press(ctrl), "+55");
            assert_eq!(board.press(46), "+8");
            assert_eq!(board.lift(46), "-8");
            // As text, and with the capital letter a phone makes of it.
            assert_eq!(board.types("cC"), "+8 -8 +8 -8");
            assert_eq!(board.types("+"), "+56 +24 -24 -56");
            assert_eq!(board.lift(ctrl), "-55");
        }
        let mut board = Board::default();
        assert_eq!(board.press(scan::RIGHT_CTRL), "+59");
        assert_eq!(board.types("c"), "+8 -8");
        assert_eq!(board.lift(scan::RIGHT_CTRL), "-59");
        board.press(scan::CTRL);
        assert_eq!(board.press(scan::WIN), "-55 +59");
        assert_eq!(board.lift(scan::WIN), "-59 +55");
    }

    #[test]
    fn shortcuts_as_a_mac_has_them() {
        let mut board = Board::default();
        board.press(scan::CTRL);
        assert_eq!(board.press(0xe04b), "-55 +58 +123", "a word to the left");
        assert_eq!(board.lift(0xe04b), "-123");
        assert_eq!(board.press(46), "-58 +55 +8", "copy again");
        assert_eq!(board.lift(46), "-8");
        assert_eq!(board.press(15), "-55 +59 +48", "the next tab");
        assert_eq!(board.lift(15), "-48");
        assert_eq!(board.types("y"), "-59 +55 +56 +6 -6", "redo");
        assert_eq!(board.types("z"), "-56 +6 -6", "undo");
        assert_eq!(board.lift(scan::CTRL), "-55");
        assert_eq!(board.press(scan::ALT), "+58");
        assert_eq!(board.press(15), "-58 +55 +48", "the next program");
        assert_eq!(board.lift(15), "-48", "still choosing");
        assert_eq!(board.press(15), "+48");
        assert_eq!(board.lift(15), "-48");
        assert_eq!(board.lift(scan::ALT), "-55");
        assert!(board.with.is_empty() && board.held.is_empty());
    }

    #[test]
    fn alt_gr_is_option() {
        let mut board = Board::default();
        board.press(scan::CTRL);
        assert_eq!(board.press(scan::RIGHT_ALT), "-55 +61");
        assert_eq!(board.press(16), "+12");
        board.lift(16);
        board.lift(scan::CTRL);
        assert_eq!(board.lift(scan::RIGHT_ALT), "-61");
    }

    #[test]
    fn caps_lock_follows_the_client() {
        let mut board = Board::default();
        assert!(board.caps(true) && !board.caps(false));
        board.press(scan::CAPS);
        board.lift(scan::CAPS);
        board.clear();
        assert!(!board.caps(true));
    }
}
