//! Game mode's connection inside the channel of the signed-in session, for a
//! computer that takes nothing on another port. To QUIC it looks like a UDP socket.
use super::{
    link::{LONGEST, PACKET},
    trace::{Step, count},
};
use quinn::{
    AsyncUdpSocket, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use std::{
    io::{self, ErrorKind::BrokenPipe, IoSliceMut},
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
};
use tokio::sync::mpsc::{Receiver, Sender, channel, error::TrySendError};

/// QUIC wants an address for the other end.
pub const FAR: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 1);
/// Packets that may wait each way, more than a key picture has while the other
/// end is busy for a moment. Further ones are lost, as on a line that is too slow.
pub const ROOM: usize = 4096;

#[derive(Debug)]
pub struct Pipe {
    go: Sender<Vec<u8>>,
    come: Mutex<Receiver<Vec<u8>>>,
}

impl Pipe {
    /// `go` takes messages for the channel. Those from there belong into the
    /// sender that this returns; the connection ends when that is dropped.
    pub fn new(go: Sender<Vec<u8>>) -> (Arc<Self>, Sender<Vec<u8>>) {
        let (sink, come) = channel(ROOM);
        let come = Mutex::new(come);
        (Arc::new(Self { go, come }), sink)
    }
}

impl AsyncUdpSocket for Pipe {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Always)
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        match self.go.try_send([&[PACKET], transmit.contents].concat()) {
            Err(TrySendError::Closed(_)) => return Err(BrokenPipe.into()),
            Ok(()) => count(Step::Out),
            Err(TrySendError::Full(_)) => count(Step::Full),
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let Some(message) = ready!(self.come.lock().unwrap().poll_recv(cx)) else {
            return Poll::Ready(Err(BrokenPipe.into()));
        };
        count(Step::In);
        let packet = message.get(1..).unwrap_or_default();
        let len = packet.len().min(bufs[0].len());
        bufs[0][..len].copy_from_slice(&packet[..len]);
        meta[0] = RecvMeta {
            addr: FAR,
            len,
            stride: len,
            ecn: None,
            dst_ip: None,
        };
        Poll::Ready(Ok(1))
    }

    /// Port 0 in a ticket stands for this way.
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok((Ipv4Addr::LOCALHOST, 0).into())
    }

    /// QUIC then tries how large a packet may be.
    fn may_fragment(&self) -> bool {
        false
    }
}

#[derive(Debug)]
struct Always;
impl UdpPoller for Always {
    fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

// QUIC's largest packet on an ordinary line, and our first byte.
const _: () = assert!(1452 < LONGEST);
