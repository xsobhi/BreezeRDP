//! The connection core as a library: the same files the viewer is built from,
//! plus a small session API for other front ends (Android). Not built on
//! Windows, where the core also asks the viewer's window for its size.
#![cfg(not(windows))]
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
mod monitors;
mod phone;
mod pictures;
mod profile;
mod session;
mod sound;
#[cfg(any(target_os = "android", test))]
mod speaker;
mod transfer;
mod trust;
mod udp;
// The viewer's part of it is not used here.
#[allow(unused_imports)]
mod vault;

pub use auth::Certificate;
pub use client::Options;
pub use phone::News;
pub use profile::Profile;
pub use session::{Desktop, Event, Frame, Input, accept, probe};
pub use trust::{Doubt, Question, readable};
