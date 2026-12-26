//! What the host says about each picture, in front of its data: the size for the
//! decoder, and what the viewer's numbers need from the other side.
use super::codec::Codec;
use std::time::Duration;

const LEN: usize = 23;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Head {
    pub codec: Codec,
    pub size: (u16, u16),
    /// When this came on the host's screen, on the host's own clock in microseconds.
    pub at: u32,
    /// From the change on the screen until work on it began.
    pub waited: Duration,
    /// Colours and encoder.
    pub worked: Duration,
    /// What the encoder aims at, in bit/s.
    pub bitrate: u32,
    /// Lost packets lately, in hundredths of a percent.
    pub loss: u16,
}

impl Head {
    pub fn before(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(LEN + data.len());
        out.push(self.codec as u8);
        out.extend(self.size.0.to_le_bytes());
        out.extend(self.size.1.to_le_bytes());
        out.extend(self.at.to_le_bytes());
        for time in [self.waited, self.worked] {
            out.extend((time.as_micros() as u32).to_le_bytes());
        }
        out.extend(self.bitrate.to_le_bytes());
        out.extend(self.loss.to_le_bytes());
        out.extend(data);
        out
    }

    /// None: not a picture this version understands.
    pub fn split(bytes: &[u8]) -> Option<(Self, &[u8])> {
        let (head, data) = bytes.split_first_chunk::<LEN>()?;
        let (codec, head) = head.split_first()?;
        let codec = Codec::of(*codec)?;
        let two = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        let four = |at: usize| u32::from(two(at)) | u32::from(two(at + 2)) << 16;
        let size = (two(0), two(2));
        // The colours are at half size. The limit is what H.264 decoders take.
        let fits = |side: u16| (16..=8192).contains(&side) && side.is_multiple_of(2);
        (fits(size.0) && fits(size.1)).then_some((
            Self {
                codec,
                size,
                at: four(4),
                waited: Duration::from_micros(four(8).into()),
                worked: Duration::from_micros(four(12).into()),
                bitrate: four(16),
                loss: two(20),
            },
            data,
        ))
    }
}
