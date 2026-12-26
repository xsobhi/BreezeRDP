//! Where the visitors of this computer go: one address, set here. What the
//! other side sends has no say in it.
use anyhow::{Context, Result, ensure};
use iroh_base::PublicKey;
#[cfg(unix)]
use std::path::PathBuf;
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpSocket,
    time::timeout,
};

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
    ensure!(
        !ours(port),
        "This port is BreezeRDP's own host. Use it through its socket: link on --host"
    );
    let socket = TcpSocket::new_v4()?;
    // Little may stand in between, because what a person types waits behind it.
    socket.set_recv_buffer_size(4 * 1024)?;
    // Loopback has pieces of 64 kB, and Linux gives the sender room for many.
    #[cfg(unix)]
    socket2::SockRef::from(&socket).set_tcp_mss(1400)?;
    let stream = socket.connect((Ipv4Addr::LOCALHOST, port).into()).await?;
    stream.set_nodelay(true)?;
    let (r, w) = stream.into_split();
    Ok((Box::new(r), Box::new(w)))
}

#[cfg(unix)]
async fn host(device: &PublicKey) -> Result<(Reader, Writer)> {
    use tokio::io::AsyncWriteExt;
    let path = door()?;
    let mut stream = tokio::net::UnixStream::connect(&path)
        .await
        .with_context(|| format!("BreezeRDP's host has no door at {}", path.display()))?;
    stream
        .write_all(&[&b"BRZLINK\x01"[..], device.as_bytes()].concat())
        .await?;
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
