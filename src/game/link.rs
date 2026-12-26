//! How the viewer gets its ticket: over a channel of our own inside the
//! signed-in RDP session. A viewer or host that does not know the channel never
//! hears of it, and everything else works as before. `ask` is the viewer's end,
//! `gate` the host's. The first byte of a message says what it is.
use ironrdp_core::{Encode, EncodeResult, WriteCursor, ensure_size};
use ironrdp_dvc::DvcEncode;

pub const NAME: &str = "BreezeRDP::Game";
/// From the host instead of a ticket, and then why.
pub const NO: u8 = 0;
/// From the viewer, and then the video formats it knows: a ticket, please. The
/// ticket itself begins with the same number.
pub const VERSION: u8 = 1;
/// From the viewer: does a program fill the screen? The host answers with the
/// same number and 0 or 1.
pub const STATE: u8 = 2;
/// Both ways: a packet of game mode's own connection, see `pipe`.
pub const PACKET: u8 = 3;
/// From the host instead of a ticket: ask again in a moment.
pub const LATER: u8 = 4;

/// Longer messages are not read.
pub const LONGEST: usize = 1500;

pub struct Raw(pub Vec<u8>);

impl Encode for Raw {
    fn encode(&self, to: &mut WriteCursor<'_>) -> EncodeResult<()> {
        ensure_size!(in: to, size: self.0.len());
        to.write_slice(&self.0);
        Ok(())
    }
    fn name(&self) -> &'static str {
        NAME
    }
    fn size(&self) -> usize {
        self.0.len()
    }
}
impl DvcEncode for Raw {}
