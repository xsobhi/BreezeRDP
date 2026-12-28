//! The connection core as a library: the same files the viewer is built from,
//! plus a small session API for other front ends (Android). Not built on
//! Windows, where the core also asks the viewer's window for its size, and not
//! on a Mac, where it takes the decoder of the program.
#![cfg(not(any(windows, target_os = "macos")))]
// The library uses part of what the program needs.
#![allow(dead_code)]

#[cfg(any(target_os = "android", test))]
mod adpcm;
#[cfg(target_os = "android")]
mod android;
mod auth;
mod client;
mod clipboard;
mod files;
mod late;
#[cfg(any(target_os = "android", test))]
mod mediacodec;
mod meter;
mod monitors;
mod paint;
mod phone;
mod phone_session;
mod pictures;
mod profile;
mod silence;
mod sound;
#[cfg(any(target_os = "android", test))]
mod speaker;
mod transfer;
mod trust;
mod udp;
// The viewer's part of it is not used here.
#[allow(unused_imports)]
mod vault;

/// The phone has no Link: no computer is a paired one.
mod link {
    pub mod known {
        use anyhow::{Result, bail};
        pub fn is(_: &str) -> bool {
            false
        }
        pub async fn open(_: &str) -> Result<tokio::net::TcpStream> {
            bail!("This app has no Link")
        }
        pub fn refused(_: &anyhow::Error) -> bool {
            false
        }
    }
}

pub use auth::Certificate;
pub use client::{Cursor, Options};
pub use phone::News;
pub use phone_session::{Desktop, Event, Frame, Input, Line, accept, known, probe};
pub use profile::Profile;
pub use trust::{Doubt, Question, readable};
