//! What films the screen for a viewer, whatever the screen is.
use anyhow::Result;
use quinn::Connection;
use std::sync::Arc;

/// The screen at this moment.
#[derive(Clone, Copy)]
pub struct Now {
    /// It can be filmed. Not so the lock screen and permission prompts.
    pub open: bool,
    /// One program fills it.
    pub full: bool,
}

pub type Film = Arc<dyn Fn(Connection, u8) -> Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct Camera {
    /// Films the screen for one viewer until the connection ends. Has a thread of
    /// its own, from which it can start tasks.
    /// Gets the formats that the viewer knows.
    pub film: Film,
    pub now: fn() -> Now,
}

/// The film stopped, but a new one can start as soon as the viewer asks.
#[derive(Debug)]
pub struct Again;
impl std::fmt::Display for Again {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The screen has changed")
    }
}

/// How the host ends the connection.
pub const BROKEN: u32 = 1;
pub const AGAIN: u32 = 2;
