//! The host's UDP socket, deaf to everybody without a ticket.
use super::key::Tickets;
use quinn::{AsyncUdpSocket, ConnectionId, ConnectionIdGenerator, UdpPoller, udp};
use quinn_proto::HashedConnectionIdGenerator;
use std::{
    io::{self, IoSliceMut},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Instant,
};

/// Passes on only what a ticket holder may send, so that QUIC never sees, and
/// never answers, anything else.
#[derive(Debug)]
pub struct Quiet {
    pub socket: Arc<dyn AsyncUdpSocket>,
    pub tickets: Arc<Tickets>,
    /// Marks the connection IDs that this host gives out.
    pub make: u64,
}

impl Quiet {
    fn expected(&self, packet: &[u8]) -> bool {
        let ours = |id: &[u8]| {
            id.len() == 8
                && HashedConnectionIdGenerator::from_key(self.make)
                    .validate(&ConnectionId::new(id))
                    .is_ok()
        };
        match packet {
            // An established connection.
            [first, rest @ ..] if first & 0x80 == 0 => rest.get(..8).is_some_and(ours),
            // The handshake, version 1.
            [_, 0, 0, 0, 1, length, rest @ ..] => {
                let id = rest.get(..usize::from(*length)).unwrap_or_default();
                ours(id) || self.tickets.expects(Instant::now(), id)
            }
            _ => false,
        }
    }
}

impl AsyncUdpSocket for Quiet {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.socket.clone().create_io_poller()
    }
    fn try_send(&self, transmit: &udp::Transmit) -> io::Result<()> {
        self.socket.try_send(transmit)
    }
    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [udp::RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let count = ready!(self.socket.poll_recv(cx, bufs, meta))?;
        for (buf, meta) in bufs.iter().zip(meta.iter_mut()).take(count) {
            let packets = &buf[..meta.len];
            if !packets.chunks(meta.stride.max(1)).all(|p| self.expected(p)) {
                meta.len = 0;
            }
        }
        Poll::Ready(Ok(count))
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
    fn max_transmit_segments(&self) -> usize {
        self.socket.max_transmit_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.socket.max_receive_segments()
    }
    fn may_fragment(&self) -> bool {
        self.socket.may_fragment()
    }
}
