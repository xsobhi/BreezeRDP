//! Where the visitors of this computer go: one address, set here. What the
//! other side sends has no say in it.
use anyhow::{Context, Result, bail, ensure};
use iroh_base::PublicKey;
#[cfg(unix)]
use std::path::PathBuf;
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpSocket,
    time::timeout,
};

const OURS: &str =
    "This port is BreezeRDP's own host. Use it through its door: breezerdp link on --host";

type Reader = Box<dyn AsyncRead + Send + Unpin>;
type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A Remote Desktop service on this computer. It sees no difference
    /// between the devices.
    Port(u16),
    /// Our own host for Linux, which is told which device it is.
    Host,
}

/// The socket of our own host. Only this user can open it.
#[cfg(unix)]
fn door() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").context("No XDG_RUNTIME_DIR")?;
    Ok(PathBuf::from(base).join("breezerdp/link.sock"))
}

impl Target {
    /// Says at once what would refuse every visitor later.
    pub fn check(&self) -> Result<()> {
        match self {
            Self::Port(port) if ours(*port) => bail!(OURS),
            Self::Host if !cfg!(unix) => {
                bail!("BreezeRDP's own host with sign-in is only for Linux")
            }
            _ => Ok(()),
        }
    }

    pub async fn open(&self, device: &PublicKey) -> Result<(Reader, Writer)> {
        let open = async {
            match self {
                Self::Port(port) => port_of(*port).await,
                Self::Host => host(device).await,
            }
        };
        timeout(Duration::from_secs(5), open)
            .await
            .context("The remote desktop here does not answer")?
    }
}

async fn port_of(port: u16) -> Result<(Reader, Writer)> {
    ensure!(!ours(port), OURS);
    let socket = TcpSocket::new_v4()?;
    // Little may stand in between, because what a person types waits behind it.
    socket.set_recv_buffer_size(4 * 1024)?;
    // Loopback has pieces of 64 kB, and Linux gives the sender room for many.
    #[cfg(all(unix, not(target_os = "macos")))]
    socket2::SockRef::from(&socket).set_tcp_mss(1400)?;
    let stream = socket.connect((Ipv4Addr::LOCALHOST, port).into()).await?;
    // macOS only makes them smaller, so there have to be some first. With large
    // ones it works as well, a little less smoothly.
    #[cfg(target_os = "macos")]
    let _ = socket2::SockRef::from(&stream).set_tcp_mss(1400);
    stream.set_nodelay(true)?;
    let (r, w) = stream.into_split();
    Ok((Box::new(r), Box::new(w)))
}

#[cfg(unix)]
async fn host(device: &PublicKey) -> Result<(Reader, Writer)> {
    let stream = tokio::net::UnixStream::connect(door()?)
        .await
        .context("BreezeRDP's host is not running with --link")?;
    introduce(stream, device).await
}

/// The host counts wrong passwords and codes for each device.
#[cfg(unix)]
async fn introduce(
    mut stream: tokio::net::UnixStream,
    device: &PublicKey,
) -> Result<(Reader, Writer)> {
    use tokio::io::AsyncWriteExt;
    let first = [&b"BRZLINK\x01"[..], device.as_bytes()].concat();
    stream.write_all(&first).await?;
    let (r, w) = stream.into_split();
    Ok((Box::new(r), Box::new(w)))
}

#[cfg(not(unix))]
async fn host(_: &PublicKey) -> Result<(Reader, Writer)> {
    anyhow::bail!("BreezeRDP's own host with sign-in is only for Linux")
}

/// Our own host would take every device for this computer itself: one lock
/// after wrong passwords for all, and perhaps no code.
#[cfg(target_os = "linux")]
fn ours(port: u16) -> bool {
    let sockets: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .flat_map(|text| {
            text.lines()
                .skip(1)
                .filter_map(|l| listener(l, port))
                .collect::<Vec<_>>()
        })
        .collect();
    let holds = |folder: PathBuf| {
        let files = std::fs::read_dir(folder.join("fd"))
            .into_iter()
            .flatten()
            .flatten();
        let mut links = files.filter_map(|f| std::fs::read_link(f.path()).ok());
        links.any(|l| sockets.iter().any(|s| l.as_os_str() == s.as_str()))
    };
    let own = |folder: &PathBuf| {
        let program = std::fs::read_link(folder.join("exe")).unwrap_or_default();
        let name = program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let process = folder
            .file_name()
            .and_then(|n| n.to_str()?.parse::<u32>().ok());
        name.starts_with("breezerdp") && process.is_some_and(|p| p != std::process::id())
    };
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    !sockets.is_empty() && all.map(|p| p.path()).filter(own).any(holds)
}

#[cfg(not(target_os = "linux"))]
fn ours(_: u16) -> bool {
    false
}

/// "socket:[inode]" of a line of /proc/net/tcp, if it listens on this port.
#[cfg(target_os = "linux")]
fn listener(line: &str, port: u16) -> Option<String> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let at = fields.get(1)?.rsplit(':').next()?;
    let here = u16::from_str_radix(at, 16) == Ok(port) && *fields.get(3)? == "0A";
    here.then(|| format!("socket:[{}]", fields.get(9).unwrap_or(&"")))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn the_host_hears_the_device_first_and_then_only_the_visitor() {
        let device = iroh_base::SecretKey::from_bytes(&[3; 32]).public();
        let (ours, mut host) = tokio::net::UnixStream::pair().unwrap();
        let (_r, mut w) = introduce(ours, &device).await.unwrap();
        w.write_all(b"rdp").await.unwrap();
        drop((_r, w));
        let mut all = Vec::new();
        host.read_to_end(&mut all).await.unwrap();
        assert_eq!(
            all,
            [&b"BRZLINK\x01"[..], device.as_bytes(), b"rdp"].concat()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_is_found_in_the_list_of_the_system() {
        let line = "   0: 0100007F:0D3D 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 4242 1 0";
        assert_eq!(listener(line, 3389).as_deref(), Some("socket:[4242]"));
        assert_eq!(listener(line, 3390), None);
        // Somebody connected to it is no listener.
        assert_eq!(listener(&line.replace(" 0A ", " 01 "), 3389), None);
        assert_eq!(listener("sl local_address", 3389), None);
    }
}
