//! What the two computers tell each other beside pictures and sound, as it goes
//! over the line. Belongs to `wire`: a change here needs a new `PROTOCOL` too.

/// State of a gamepad, laid out as Windows does (XInput).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    pub buttons: u16,
    /// Left and right.
    pub triggers: [u8; 2],
    /// Left x and y, right x and y.
    pub sticks: [i16; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    // From the viewer.
    /// Scancode of set 1, with 0xe000 for the extended ones.
    Key {
        code: u16,
        down: bool,
    },
    /// Left, right, middle, back, forward.
    Button {
        which: u8,
        down: bool,
    },
    /// Up and down, or sideways. 120 units to a step.
    Wheel {
        upright: bool,
        units: i16,
    },
    /// The mouse moved by this much, for games.
    Slide {
        x: i16,
        y: i16,
    },
    /// The pointer is here, as a share of the screen up to 65535.
    Place {
        x: u16,
        y: u16,
    },
    /// Of up to four gamepads. None: it is gone.
    Pad {
        which: u8,
        state: Option<Pad>,
    },
    /// Let go of all keys and buttons.
    LetGo,
    /// Whether to send sound.
    Sound(bool),
    // From the host.
    /// The pointer is hidden, as games do while they take the mouse for themselves.
    Pointer {
        hidden: bool,
    },
    Rumble {
        which: u8,
        heavy: u8,
        light: u8,
    },
    Hint(Hint),
}

/// Why something does not work over there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    ViewOnly = 0,
    NoPadDriver = 1,
    NoSound = 2,
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (part, rest) = bytes.split_at_checked(count)?;
    *bytes = rest;
    Some(part)
}

impl Word {
    pub fn write(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Key { code, down } => {
                out.extend([1, down.into()]);
                out.extend(code.to_le_bytes());
            }
            Self::Button { which, down } => out.extend([2, which, down.into()]),
            Self::Wheel { upright, units } => {
                out.extend([3, upright.into()]);
                out.extend(units.to_le_bytes());
            }
            Self::Slide { x, y } => {
                out.push(4);
                out.extend([x, y].map(i16::to_le_bytes).concat());
            }
            Self::Place { x, y } => {
                out.push(5);
                out.extend([x, y].map(u16::to_le_bytes).concat());
            }
            Self::Pad { which, state: None } => out.extend([6, which]),
            Self::Pad {
                which,
                state: Some(pad),
            } => {
                out.extend([7, which]);
                out.extend(pad.buttons.to_le_bytes());
                out.extend(pad.triggers);
                out.extend(pad.sticks.map(i16::to_le_bytes).concat());
            }
            Self::LetGo => out.push(8),
            Self::Sound(on) => out.extend([9, on.into()]),
            Self::Pointer { hidden } => out.extend([10, hidden.into()]),
            Self::Rumble {
                which,
                heavy,
                light,
            } => out.extend([11, which, heavy, light]),
            Self::Hint(hint) => out.extend([12, hint as u8]),
        }
    }

    /// Takes the next word off the front. None: there is none that we know.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let two = |part: &[u8], at: usize| u16::from_le_bytes([part[at], part[at + 1]]);
        let signed = |part: &[u8], at: usize| two(part, at).cast_signed();
        let kind = take(bytes, 1)?[0];
        let size = [0, 3, 2, 3, 4, 4, 1, 13, 0, 1, 1, 3, 1].get(usize::from(kind));
        let part = take(bytes, *size?)?;
        Some(match kind {
            1 => Self::Key {
                down: part[0] != 0,
                code: two(part, 1),
            },
            2 => Self::Button {
                which: part[0],
                down: part[1] != 0,
            },
            3 => Self::Wheel {
                upright: part[0] != 0,
                units: signed(part, 1),
            },
            4 => Self::Slide {
                x: signed(part, 0),
                y: signed(part, 2),
            },
            5 => Self::Place {
                x: two(part, 0),
                y: two(part, 2),
            },
            6 => Self::Pad {
                which: part[0],
                state: None,
            },
            7 => Self::Pad {
                which: part[0],
                state: Some(Pad {
                    buttons: two(part, 1),
                    triggers: [part[3], part[4]],
                    sticks: [5, 7, 9, 11].map(|at| signed(part, at)),
                }),
            },
            8 => Self::LetGo,
            9 => Self::Sound(part[0] != 0),
            10 => Self::Pointer {
                hidden: part[0] != 0,
            },
            11 => Self::Rumble {
                which: part[0],
                heavy: part[1],
                light: part[2],
            },
            12 => Self::Hint(match part[0] {
                0 => Hint::ViewOnly,
                1 => Hint::NoPadDriver,
                2 => Hint::NoSound,
                _ => return None,
            }),
            _ => return None,
        })
    }
}
