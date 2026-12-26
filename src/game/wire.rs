//! Everything game mode puts on the line but the words, which are in `word`, and
//! the sound, in `sound`. Little endian. A change needs a new `PROTOCOL` name: the
//! handshake then refuses an older partner instead of misreading it.
use anyhow::{Context, Result, ensure};

pub const PROTOCOL: &[u8] = b"breeze-game/2";
/// Bytes in front of every piece of a picture.
pub const PIECE_HEAD: usize = 17;

const PIECE: u8 = 1;
const PIECE_AGAIN: u8 = 2;
const REPORT: u8 = 3;
const MORE: u8 = 4;
const REPAIR: u8 = 5;
/// Words both ways, see `talk`.
pub const TALK: u8 = 6;
/// Sound for the viewer, see `sound`.
pub const SOUND: u8 = 7;

/// One part of an encoded picture, or a spare part that can stand in for any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Pictures of a session count up from 0 without gaps.
    pub picture: u32,
    /// The picture this one is a change to. None: it stands alone (key picture).
    pub base: Option<u32>,
    pub index: u16,
    /// How many pieces carry the picture. Spare ones follow after them.
    pub data: u16,
    pub spare: u16,
    /// Bytes of the picture without the filling at the end.
    pub len: u32,
    /// Sent on request, not with the picture.
    pub again: bool,
}

impl Piece {
    pub fn head(&self) -> [u8; PIECE_HEAD] {
        let mut out = [0; PIECE_HEAD];
        out[0] = if self.again { PIECE_AGAIN } else { PIECE };
        out[1..5].copy_from_slice(&self.picture.to_le_bytes());
        // A base further back than this cannot be named; `Sender` then asks for a key picture.
        let back = self.base.map_or(0, |b| self.picture.wrapping_sub(b) as u16);
        out[5..7].copy_from_slice(&back.to_le_bytes());
        out[7..9].copy_from_slice(&self.index.to_le_bytes());
        out[9..11].copy_from_slice(&self.data.to_le_bytes());
        out[11..13].copy_from_slice(&self.spare.to_le_bytes());
        out[13..17].copy_from_slice(&self.len.to_le_bytes());
        out
    }

    /// The piece and the length of its head. Refuses what cannot be a picture.
    pub fn read(datagram: &[u8]) -> Option<Self> {
        let (&kind, _) = datagram.split_first()?;
        if !matches!(kind, PIECE | PIECE_AGAIN) || datagram.len() <= PIECE_HEAD {
            return None;
        }
        let two = |at: usize| u16::from_le_bytes([datagram[at], datagram[at + 1]]);
        let four = |at: usize| u32::from_le_bytes(datagram[at..at + 4].try_into().unwrap());
        let (picture, back) = (four(1), two(5));
        let piece = Self {
            picture,
            base: (back != 0)
                .then(|| picture.checked_sub(back.into()))
                .flatten(),
            index: two(7),
            data: two(9),
            spare: two(11),
            len: four(13),
            again: kind == PIECE_AGAIN,
        };
        let size = datagram.len() - PIECE_HEAD;
        let fits = piece.len as usize <= usize::from(piece.data) * size;
        let sane = piece.data > 0
            && u32::from(piece.index) < u32::from(piece.data) + u32::from(piece.spare)
            && size.is_multiple_of(2)
            && (back == 0 || piece.base.is_some());
        (fits && sane).then_some(piece)
    }
}

/// What the viewer tells the host, one per datagram. Each may get lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToHost {
    /// How a picture arrived. Times are the viewer's clock in microseconds.
    Report {
        picture: u32,
        /// Pieces that arrived, and how many of them at once with the first.
        got: u16,
        once: u16,
        /// No more pieces of this picture are expected.
        over: bool,
        first: u32,
        last: u32,
        /// All pieces since the start, without those sent again.
        total: u32,
    },
    /// Send this many more pieces of a picture. 0: nothing of it arrived.
    More { picture: u32, count: u16 },
    /// Give up on what is missing and go on from this picture, the last whole one.
    Repair { good: Option<u32> },
}

impl ToHost {
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(22);
        match *self {
            Self::Report {
                picture,
                got,
                once,
                over,
                first,
                last,
                total,
            } => {
                out.push(REPORT);
                out.extend(picture.to_le_bytes());
                out.extend(got.to_le_bytes());
                out.extend(once.to_le_bytes());
                out.push(over.into());
                for value in [first, last, total] {
                    out.extend(value.to_le_bytes());
                }
            }
            Self::More { picture, count } => {
                out.push(MORE);
                out.extend(picture.to_le_bytes());
                out.extend(count.to_le_bytes());
            }
            Self::Repair { good } => {
                out.push(REPAIR);
                out.extend(good.unwrap_or(u32::MAX).to_le_bytes());
            }
        }
        out
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let four = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let two = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        let picture = four(1)?;
        Some(match bytes[0] {
            REPORT => Self::Report {
                picture,
                got: two(5)?,
                once: two(7)?,
                over: *bytes.get(9)? != 0,
                first: four(10)?,
                last: four(14)?,
                total: four(18)?,
            },
            MORE => Self::More {
                picture,
                count: two(5)?,
            },
            REPAIR => Self::Repair {
                good: (picture != u32::MAX).then_some(picture),
            },
            _ => return None,
        })
    }
}

/// What the signed-in session hands the viewer so that it may open game mode.
/// Holds a secret: no Debug, and never logged.
#[derive(Clone, PartialEq)]
pub struct Ticket {
    pub port: u16,
    /// Seen by anybody on the line: only tells the host that the packet is expected.
    pub knock: [u8; 16],
    /// Shown to the host inside the encrypted connection, once.
    pub secret: [u8; 32],
    /// SHA-256 of the certificate the host will show.
    pub pin: [u8; 32],
}

impl Ticket {
    const LEN: usize = 83;

    pub fn write(&self) -> Vec<u8> {
        let port = self.port.to_le_bytes();
        [&[1][..], &port, &self.knock, &self.secret, &self.pin].concat()
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == Self::LEN && bytes[0] == 1,
            "Game mode of the other computer is another version"
        );
        let part = |from: usize, to: usize| bytes.get(from..to).context("Short ticket");
        Ok(Self {
            port: u16::from_le_bytes(part(1, 3)?.try_into()?),
            knock: part(3, 19)?.try_into()?,
            secret: part(19, 51)?.try_into()?,
            pin: part(51, 83)?.try_into()?,
        })
    }
}
