//! What the signed-in session hands the viewer so that it may open game mode.
use super::link::VERSION;
use anyhow::{Context, Result, ensure};

/// Holds a secret: no Debug, and never logged.
#[derive(Clone, PartialEq)]
pub struct Ticket {
    /// 0: game mode's connection runs inside the channel this came through.
    pub port: u16,
    /// The signed-in session goes on beside it, with its own picture and sound.
    pub beside: bool,
    /// Seen by anybody on the line: only tells the host that the packet is expected.
    pub knock: [u8; 16],
    /// Shown to the host inside the encrypted connection, once.
    pub secret: [u8; 32],
    /// SHA-256 of the certificate the host will show.
    pub pin: [u8; 32],
}

impl Ticket {
    const LEN: usize = 84;

    pub fn write(&self) -> Vec<u8> {
        let port = self.port.to_le_bytes();
        let beside = [u8::from(self.beside)];
        [
            &[VERSION][..],
            &port,
            &beside,
            &self.knock,
            &self.secret,
            &self.pin,
        ]
        .concat()
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == Self::LEN && bytes[0] == VERSION,
            "Game mode of the other computer is another version"
        );
        let part = |from: usize, to: usize| bytes.get(from..to).context("Short ticket");
        Ok(Self {
            port: u16::from_le_bytes(part(1, 3)?.try_into()?),
            beside: bytes[3] != 0,
            knock: part(4, 20)?.try_into()?,
            secret: part(20, 52)?.try_into()?,
            pin: part(52, 84)?.try_into()?,
        })
    }
}
