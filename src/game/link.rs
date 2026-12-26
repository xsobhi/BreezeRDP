//! How the viewer gets its ticket: over a channel of our own inside the
//! signed-in RDP session. A viewer or host that does not know the channel never
//! hears of it, and everything else works as before. `ask` is the viewer's end,
//! `gate` the host's.
use ironrdp_core::{Encode, EncodeResult, WriteCursor, ensure_size};
use ironrdp_dvc::DvcEncode;

pub const NAME: &str = "BreezeRDP::Game";
pub const VERSION: u8 = 1;
/// Video formats, one bit each.
pub const H264: u8 = 1;
/// Instead of a ticket.
pub const NO: u8 = 0;
/// Longer messages are not read.
pub const LONGEST: usize = 256;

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
