//! Sound on its way from the host's speakers to the viewer's. Pieces of 10 ms,
//! 48000 times a second, left and right. Each packet has the piece before it as
//! well, so that a single lost packet is never heard.
use super::wire::SOUND;

pub const RATE: u32 = 48_000;
/// Samples of a piece, per side.
pub const PIECE: usize = 480;
const HEAD: usize = 8;

pub struct Sound<'a> {
    pub number: u32,
    /// Nothing was played before this one, so nothing is missing either.
    pub first: bool,
    pub data: &'a [u8],
    /// The piece before. Empty: none.
    pub before: &'a [u8],
}

impl<'a> Sound<'a> {
    pub fn write(&self) -> Vec<u8> {
        let mut out = vec![SOUND, self.first.into()];
        out.extend(self.number.to_le_bytes());
        out.extend((self.data.len() as u16).to_le_bytes());
        out.extend(self.data);
        out.extend(self.before);
        out
    }

    pub fn read(packet: &'a [u8]) -> Option<Self> {
        let (head, rest) = packet.split_at_checked(HEAD)?;
        let length = u16::from_le_bytes([head[6], head[7]]);
        let (data, before) = rest.split_at_checked(length.into())?;
        (!data.is_empty()).then(|| Self {
            number: u32::from_le_bytes([2, 3, 4, 5].map(|at| head[at])),
            first: head[1] != 0,
            data,
            before,
        })
    }
}

/// Cuts what the host plays into pieces, and leaves out long silence.
#[derive(Default)]
pub struct Cutter {
    samples: Vec<f32>,
    silent: u32,
    playing: bool,
}

impl Cutter {
    /// `piece` gets each full one, and whether it is the first after silence.
    pub fn add(&mut self, samples: &[f32], mut piece: impl FnMut(&[f32], bool)) {
        self.samples.extend(samples);
        let mut rest = &self.samples[..];
        while let Some((part, after)) = rest.split_at_checked(PIECE * 2) {
            rest = after;
            let quiet = part.iter().all(|s| *s == 0.);
            self.silent = if quiet { self.silent + 1 } else { 0 };
            // Half a second more, for pauses in speech and music.
            let play = !quiet || self.playing && self.silent < 50;
            if play {
                piece(part, !self.playing);
            }
            self.playing = play;
        }
        let used = self.samples.len() - rest.len();
        self.samples.drain(..used);
    }

    /// The host has stopped playing altogether.
    pub fn pause(&mut self) {
        *self = Self::default();
    }
}
