//! What the host's encoder is asked for, and what it gives back.
use super::size::Size;

/// What the encoder should do with the next picture of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Order {
    /// Too much is under way: leave this one out, before encoding it.
    pub skip: bool,
    pub bitrate: u32,
    pub size: Size,
    pub repair: Option<Repair>,
    /// Share of the packets lost lately.
    pub loss: f64,
}

/// The viewer cannot use changes to the previous picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repair {
    /// It has this one: make a change to it, or a key picture.
    From(u32),
    Key,
}

pub struct Picture {
    /// The picture this is a change to. None: a key picture.
    pub base: Option<u32>,
    pub data: Vec<u8>,
}
