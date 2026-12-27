//! How much this viewer sent and received, encryption included.
// shortcut: over UDP only the content of what came is counted, not what was lost
// and sent again. Count datagrams when UDP is on by default.
use std::{
    io,
    pin::Pin,
    sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};

/// Of all connections of this process: a new one after an interruption goes on.
pub static USED: AtomicU64 = AtomicU64::new(0);

/// What came in alone, for the phone's line figures.
pub static RECEIVED: AtomicU64 = AtomicU64::new(0);
/// The video the phone's decoder showed last: 0 none, 1 H.264, 2 HEVC.
pub static VIDEO: AtomicU8 = AtomicU8::new(0);

pub struct Line(pub TcpStream);

impl AsyncRead for Line {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.0).poll_read(cx, buf);
        let came = (buf.filled().len() - before) as u64;
        USED.fetch_add(came, Relaxed);
        RECEIVED.fetch_add(came, Relaxed);
        result
    }
}

impl AsyncWrite for Line {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            USED.fetch_add(n as u64, Relaxed);
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// The start of the line in which the viewer tells it to the window that opened it.
pub const TOLD: &str = "Data used: ";

pub fn words(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    match mb {
        ..100. => format!("{TOLD}{mb:.1} MB"),
        ..1000. => format!("{TOLD}{mb:.0} MB"),
        _ => format!("{TOLD}{:.2} GB", mb / 1000.),
    }
}

/// Goes on for ever. A person at a terminal is told at the end only.
pub async fn tell() {
    let mut last = String::new();
    while !io::IsTerminal::is_terminal(&io::stderr()) {
        let now = words(USED.load(Relaxed));
        if now != last {
            eprintln!("{now}");
            last = now;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

#[tokio::test]
async fn both_ways_are_counted() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap());
    let (near, far) = tokio::join!(near, listener.accept());
    let (mut near, mut far) = (Line(near.unwrap()), far.unwrap().0);
    // Other tests count too, so at least.
    let before = USED.load(Relaxed);
    near.write_all(&[1; 30_000]).await.unwrap();
    assert!(USED.load(Relaxed) >= before + 30_000);
    far.write_all(&[1; 500_000]).await.unwrap();
    near.read_exact(&mut vec![0; 500_000]).await.unwrap();
    assert!(USED.load(Relaxed) >= before + 530_000);
    assert_eq!(words(1_234_567), "Data used: 1.2 MB");
    assert_eq!(words(345_600_000), "Data used: 346 MB");
    assert_eq!(words(2_345_600_000), "Data used: 2.35 GB");
}
