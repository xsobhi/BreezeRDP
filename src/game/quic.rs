//! The encrypted connection. The host's port gives no answer at all to anybody
//! who does not hold a ticket: not a refusal, not a protocol version, nothing.
use super::{
    key::Tickets,
    quiet::Quiet,
    wire::{PROTOCOL, Ticket},
};
use crate::auth;
use anyhow::{Context as _, Result, ensure};
use quinn::{
    AckFrequencyConfig, AsyncUdpSocket, ClientConfig, Connection, ConnectionId, Endpoint,
    EndpointConfig, Runtime, ServerConfig, TokioRuntime, TransportConfig, VarInt, congestion,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
    rustls::pki_types::{CertificateDer, PrivateKeyDer},
    udp,
};
use quinn_proto::HashedConnectionIdGenerator;
use sha2::{Digest, Sha256};
use std::{
    any::Any,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(5);
const WELCOME: u8 = 1;

/// `rate` follows the line, by arrival times. QUIC's own window would halve on a
/// single lost packet and leave pictures waiting in its queue.
#[derive(Clone)]
struct Open;

impl congestion::Controller for Open {
    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}
    fn window(&self) -> u64 {
        self.initial_window()
    }
    fn clone_box(&self) -> Box<dyn congestion::Controller> {
        Box::new(Self)
    }
    /// Above what quinn spaces out: `Sender` does that.
    fn initial_window(&self) -> u64 {
        1 << 40
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl congestion::ControllerFactory for Open {
    fn build(self: Arc<Self>, _: Instant, _: u16) -> Box<dyn congestion::Controller> {
        Box::new(Self)
    }
}

fn transport() -> Result<Arc<TransportConfig>> {
    // Every second packet by default: a thousand answers a second for nothing.
    let mut acks = AckFrequencyConfig::default();
    acks.ack_eliciting_threshold(VarInt::from_u32(10));
    acks.max_ack_delay(Some(Duration::from_millis(10)));
    let mut config = TransportConfig::default();
    config
        .congestion_controller_factory(Arc::new(Open))
        .ack_frequency_config(Some(acks))
        .keep_alive_interval(Some(Duration::from_secs(1)))
        .max_idle_timeout(Some(PATIENCE.try_into()?))
        // Pieces should arrive one by one, so that their times show the line's speed.
        .enable_segmentation_offload(false)
        .datagram_receive_buffer_size(Some(8 << 20))
        .datagram_send_buffer_size(8 << 20);
    Ok(Arc::new(config))
}

fn socket(at: SocketAddr) -> Result<Arc<dyn AsyncUdpSocket>> {
    let socket = std::net::UdpSocket::bind(at)?;
    // A key picture comes in one go; Windows keeps 64 KB by default. Best effort.
    let state = udp::UdpSocketState::new((&socket).into())?;
    let _ = state.set_recv_buffer_size((&socket).into(), 4 << 20);
    let _ = state.set_send_buffer_size((&socket).into(), 4 << 20);
    Ok(TokioRuntime.wrap_udp_socket(socket)?)
}

/// The host's port. Exists only while the signed-in session has game mode on.
pub struct Door {
    endpoint: Endpoint,
    tickets: Arc<Tickets>,
    pin: [u8; 32],
}

impl Door {
    /// `cert` and `key`: those of the RDP connection, so the viewer knows them already.
    pub fn open(
        at: SocketAddr,
        cert: CertificateDer<'static>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self> {
        let pin = Sha256::digest(&cert).into();
        let mut tls = auth::server_config(cert, key)?;
        tls.alpn_protocols = vec![PROTOCOL.into()];
        let mut config = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
        config.transport_config(transport()?);
        let tickets = Arc::new(Tickets::default());
        let make = rand::random();
        let mut ids = EndpointConfig::default();
        ids.cid_generator(move || Box::new(HashedConnectionIdGenerator::from_key(make)));
        let quiet = Quiet {
            socket: socket(at)?,
            tickets: tickets.clone(),
            make,
        };
        let endpoint = Endpoint::new_with_abstract_socket(
            ids,
            Some(config),
            Arc::new(quiet),
            Arc::new(TokioRuntime),
        )?;
        Ok(Self {
            endpoint,
            tickets,
            pin,
        })
    }

    /// Give this to the viewer through the signed-in session only.
    pub fn ticket(&self) -> Result<Ticket> {
        let port = self.endpoint.local_addr()?.port();
        Ok(self.tickets.issue(Instant::now(), port, self.pin))
    }

    /// The next viewer with a valid ticket.
    pub async fn visitor(&self) -> Result<Connection> {
        loop {
            let incoming = self.endpoint.accept().await.context("Game mode is off")?;
            let knock = incoming.orig_dst_cid();
            if !self.tickets.expects(Instant::now(), &knock) {
                incoming.ignore();
                continue;
            }
            match timeout(PATIENCE, self.greet(incoming, &knock)).await {
                Ok(Ok(connection)) => return Ok(connection),
                Ok(Err(e)) => eprintln!("Game mode: a viewer was turned away: {e:#}"),
                Err(_) => eprintln!("Game mode: a viewer did not finish signing in"),
            }
        }
    }

    async fn greet(&self, incoming: quinn::Incoming, knock: &[u8]) -> Result<Connection> {
        let connection = incoming.await?;
        let (mut say, mut hear) = connection.accept_bi().await?;
        let mut secret = [0; 32];
        hear.read_exact(&mut secret).await?;
        if !self.tickets.redeem(Instant::now(), knock, &secret) {
            connection.close(VarInt::from_u32(1), b"");
            anyhow::bail!("the ticket is not valid");
        }
        say.write_all(&[WELCOME]).await?;
        say.finish()?;
        Ok(connection)
    }
}

/// Opens game mode on the computer the session is signed in to.
pub async fn enter(host: IpAddr, ticket: &Ticket) -> Result<Connection> {
    let mut tls = auth::pinned(ticket.pin)?;
    tls.alpn_protocols = vec![PROTOCOL.into()];
    let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    let knock = ConnectionId::new(&ticket.knock);
    config
        .transport_config(transport()?)
        .initial_dst_cid_provider(Arc::new(move || knock));
    let any: IpAddr = match host {
        IpAddr::V4(_) => [0; 4].into(),
        IpAddr::V6(_) => [0; 16].into(),
    };
    let endpoint = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        socket((any, 0).into())?,
        Arc::new(TokioRuntime),
    )?;
    let at = SocketAddr::new(host, ticket.port);
    let sign_in = async {
        // The name is not looked at: the certificate itself is known.
        let connection = endpoint.connect_with(config, at, "breezerdp")?.await?;
        let (mut say, mut hear) = connection.open_bi().await?;
        say.write_all(&ticket.secret).await?;
        let mut answer = [0];
        hear.read_exact(&mut answer).await?;
        ensure!(answer == [WELCOME], "Unexpected answer");
        anyhow::Ok(connection)
    };
    timeout(PATIENCE, sign_in)
        .await
        .context("Game mode: no answer. A firewall may block UDP.")?
}
