//! The door for devices that come through our own tunnel. To this computer all
//! of them would have its own address, so the tunnel says in front of each
//! connection whose key it has checked: `BRZLINK`, the version, the key.
use crate::session;
use anyhow::{Context, Result, ensure};
use std::{fs, os::unix::fs::MetadataExt, path::Path, time::Duration};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
    time::timeout,
};

const HELLO: &[u8; 8] = b"BRZLINK\x01";
/// Bytes that may wait in the socket. What the user types waits behind them.
const QUEUE: i32 = 16_384;
const PATIENCE: Duration = Duration::from_secs(2);

/// A socket in `folder` that only this user can open.
pub fn open(folder: &Path) -> Result<UnixListener> {
    ensure!(
        fs::symlink_metadata(folder)?.mode() & 0o077 == 0,
        "Others can look into {}. Run chmod 700 on it",
        folder.display()
    );
    let path = folder.join("link.sock");
    ensure!(
        std::os::unix::net::UnixStream::connect(&path).is_err(),
        "Another host has {} already",
        path.display()
    );
    let _ = fs::remove_file(&path);
    let door = UnixListener::bind(&path)
        .with_context(|| format!("Cannot listen on {}", path.display()))?;
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(door)
}

/// The key of the device that comes. After this the stream is plain RDP.
pub async fn meet(stream: &mut UnixStream) -> Result<[u8; 32]> {
    // SAFETY: geteuid only reads.
    let me = unsafe { libc::geteuid() };
    ensure!(stream.peer_cred()?.uid() == me, "Another user");
    let mut hello = [0; 40];
    timeout(PATIENCE, stream.read_exact(&mut hello))
        .await
        .context("Too slow")??;
    let (name, key) = hello.split_at(HELLO.len());
    ensure!(name == HELLO, "Not the tunnel");
    session::set(stream, libc::SOL_SOCKET, libc::SO_SNDBUF, QUEUE)?;
    Ok(key.try_into()?)
}
