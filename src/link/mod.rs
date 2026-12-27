//! Link: a computer without open ports, and a session that outlives a change
//! of network. The bytes of any RDP server go over one end-to-end encrypted
//! connection, directly where both routers allow it, and otherwise through our
//! own meeting server, which cannot read them.
//!
//! `carry`, `resume`: a session goes on over a new connection where it stopped.
//! `net`, `names`, `floor`: the way there, with nobody else's servers.
//! `dial`, `way`: the viewer's end. `gate`, `hello`, `home`: the far end.
//! `keys`, `pass`, `list`, `pair`: who may come in.
mod carry;
#[cfg(windows)]
mod com;
pub mod command;
pub mod dial;
mod floor;
mod gate;
mod hello;
mod home;
mod keys;
pub mod known;
#[cfg(feature = "lab")]
mod lab;
mod list;
mod names;
mod net;
pub mod pair;
// Reading and checking is for the other end.
#[cfg_attr(not(test), allow(dead_code))]
mod pass;
mod resume;
#[cfg(windows)]
mod service;
mod settings;
mod start;
mod target;
mod way;

/// Run by the crate `sec`, which measures memory and needs a process alone.
#[cfg(all(test, feature = "lab"))]
pub mod sec_tests;
#[cfg(test)]
pub mod tests;

use anyhow::{Context, Result};
use std::path::PathBuf;

const ALPN: &[u8] = b"breeze-link/1";

/// Settings, keys and lists of this user on this computer.
pub fn folder() -> Result<PathBuf> {
    Ok(crate::trust::local_folder()?.join("link"))
}

/// The far computer's own. On Windows a service may need it, not this user.
fn far_folder() -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(folder) = service::folder() {
        return Ok(folder);
    }
    folder()
}

pub fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |s| s.as_secs())
}

fn computer_name() -> String {
    let name = std::env::var("COMPUTERNAME").ok();
    let name = name.or_else(|| std::fs::read_to_string("/etc/hostname").ok());
    list::clean(&name.unwrap_or_else(|| "Computer".into()))
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    bytes.try_into().ok().context("Wrong length")
}
