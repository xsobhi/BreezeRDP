//! The UDP side channel of a session. Optional: whatever fails here leaves the
//! desktop on TCP. The protocol itself is IronRDP's.
use crate::{auth, trust};
use anyhow::{Result, ensure};
use ironrdp_pdu::rdp::multitransport::{MultitransportRequestPdu, RequestedProtocol};
use ironrdp_rdpeudp::ConnectionConfig;
use ironrdp_rdpeudp_tokio::{
    TunnelConfig, UdpTlsConfig, UdpTransport, UdpTransportConfig, UdpTransportSender,
    connect_udp_with_socket,
};
use ironrdp_tls::CertificateValidation;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{net::UdpSocket, task::JoinHandle, time::timeout};

/// The desktop had moved to UDP and that connection ended, and why. TCP alone
/// still works.
#[derive(Debug)]
pub struct Lost(pub String);
pub const SILENT: &str = "silent";

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The UDP connection to the computer was lost ({})",
            self.0
        )
    }
}

impl std::error::Error for Lost {}

enum State {
    Off,
    Opening(u32, JoinHandle<Result<UdpTransport>>),
    Open(UdpTransport),
    Closing(JoinHandle<String>),
}

pub enum Event {
    /// Answer to the server's request: its number, and whether UDP works.
    Answer(u32, bool),
    /// Data for the desktop. IronRDP itself answers the server's measurements,
    /// which come as messages without data.
    Data(Vec<u8>),
    /// And why.
    Closed(String),
}

pub struct Channel {
    state: State,
    /// Arrived before the server's message on TCP that moves the desktop here.
    pub held: Option<Vec<u8>>,
}

impl Drop for Channel {
    fn drop(&mut self) {
        if let State::Opening(_, task) = &self.state {
            task.abort();
        }
    }
}

impl Channel {
    pub fn new() -> Self {
        Self {
            state: State::Off,
            held: None,
        }
    }

    pub fn opening(&self) -> bool {
        matches!(self.state, State::Opening(..))
    }

    /// Starts in the background: sign-in goes on over TCP meanwhile. `leaf` is
    /// the certificate this session accepted on TCP.
    pub fn start(
        &mut self,
        request: MultitransportRequestPdu,
        peer: SocketAddr,
        leaf: Vec<u8>,
    ) -> bool {
        if !matches!(self.state, State::Off)
            || request.requested_protocol != RequestedProtocol::UdpFecR
        {
            return false;
        }
        let id = request.request_id;
        self.state = State::Opening(id, tokio::spawn(connect(request, peer, leaf)));
        true
    }

    pub fn sender(&self) -> Option<UdpTransportSender> {
        match &self.state {
            State::Open(transport) => Some(transport.sender()),
            _ => None,
        }
    }

    /// May be cancelled at any time.
    pub async fn next(&mut self) -> Event {
        loop {
            match &mut self.state {
                State::Opening(id, task) => {
                    let (id, opened) = (*id, task.await);
                    self.state = State::Off;
                    match opened {
                        Ok(Ok(transport)) => self.state = State::Open(transport),
                        Ok(Err(e)) => eprintln!("No UDP, staying on TCP: {e:#}"),
                        Err(e) => eprintln!("No UDP, staying on TCP: {e}"),
                    }
                    return Event::Answer(id, !matches!(self.state, State::Off));
                }
                State::Open(transport) if self.held.is_none() => {
                    if let Some(message) = transport.recv_message().await {
                        let came = message.data.len() as u64;
                        crate::meter::USED.fetch_add(came, Ordering::Relaxed);
                        crate::meter::RECEIVED.fetch_add(came, Ordering::Relaxed);
                        return Event::Data(message.data);
                    }
                    if let State::Open(transport) = std::mem::replace(&mut self.state, State::Off) {
                        self.state = State::Closing(tokio::spawn(ending(transport)));
                    }
                }
                State::Closing(task) => {
                    let why = task.await.unwrap_or_else(|e| e.to_string());
                    self.state = State::Off;
                    return Event::Closed(why);
                }
                _ => std::future::pending().await,
            }
        }
    }
}

async fn ending(transport: UdpTransport) -> String {
    match timeout(Duration::from_secs(1), transport.shutdown()).await {
        Ok(Err(e)) => format!("{:#}", anyhow::Error::from(e)),
        _ => "the computer closed it".into(),
    }
}

/// How long a computer that lost UDP under a desktop gets TCP alone. Not for
/// ever: it may have been the line, or a laptop that slept.
const AVOID: u64 = 7 * 24 * 3600;
/// Silence proves less: the computer itself may have stood still.
const AVOID_SILENT: u64 = 3600;

/// Lines of `address  seconds since 1970  reason`.
fn avoided_in(list: &str, address: &str, now: u64) -> bool {
    list.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some(address)
            && words
                .next()
                .and_then(|at| at.parse().ok())
                .is_some_and(|at: u64| now.abs_diff(at) < AVOID)
    })
}

fn avoid_in(list: &str, address: &str, now: u64, why: &str) -> String {
    let others = list
        .lines()
        .filter(|line| line.split_whitespace().next() != Some(address));
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    others.fold(String::new(), |all, line| all + line + "\n") + &format!("{address} {now} {why}\n")
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

pub const LIST: &str = "tcp-only.txt";

/// Whether UDP broke under a desktop of this computer lately.
pub fn avoided(address: &str) -> bool {
    trust::config_file(LIST).is_ok_and(|path| avoided_at(&path, address))
}

pub fn avoided_at(path: &Path, address: &str) -> bool {
    trust::read(path).is_ok_and(|list| avoided_in(&list, address, now()))
}

pub fn avoid(address: &str, why: &anyhow::Error) -> Result<()> {
    avoid_at(&trust::config_file(LIST)?, address, why)
}

pub fn avoid_at(path: &Path, address: &str, why: &anyhow::Error) -> Result<()> {
    let at = written(now(), why);
    let list = avoid_in(&trust::read(path)?, address, at, &format!("{why:#}"));
    trust::write(path, list)
}

/// The time to write down, so that the entry ends when it should.
fn written(now: u64, why: &anyhow::Error) -> u64 {
    if why
        .downcast_ref::<Lost>()
        .is_some_and(|lost| lost.0 == SILENT)
    {
        now.saturating_sub(AVOID - AVOID_SILENT)
    } else {
        now
    }
}

#[test]
fn a_computer_that_lost_udp_gets_tcp_for_a_week() {
    let list = avoid_in("b:3389 5 old\n", "a:3389", 1000, "read:\n end of file");
    assert_eq!(list, "b:3389 5 old\na:3389 1000 read: end of file\n");
    let list = avoid_in(&list, "a:3389", 2000, "again");
    assert_eq!(list, "b:3389 5 old\na:3389 2000 again\n");
    assert!(avoided_in(&list, "a:3389", 2000 + AVOID - 1));
    assert!(!avoided_in(&list, "a:3389", 2000 + AVOID));
    assert!(!avoided_in(&list, "a:33", 2000));
    assert!(!avoided_in("a:3389\na:3389 x\n", "a:3389", 0));
    // After a silence for an hour only.
    let now = AVOID * 9;
    let list = avoid_in("", "a:3389", written(now, &Lost(SILENT.into()).into()), "");
    assert!(avoided_in(&list, "a:3389", now + AVOID_SILENT - 1));
    assert!(!avoided_in(&list, "a:3389", now + AVOID_SILENT));
}

const ROOM: usize = 4 << 20;

/// The certificate must be the very one accepted on TCP, whether by pin, by a
/// person or by the system. The request carries a secret from the TCP side.
async fn connect(
    request: MultitransportRequestPdu,
    peer: SocketAddr,
    leaf: Vec<u8>,
) -> Result<UdpTransport> {
    auth::use_ring();
    let same = Arc::new(AtomicBool::new(false));
    let seen = same.clone();
    let mut tls = UdpTlsConfig::new(String::new());
    tls.certificate_validation = CertificateValidation::Strict;
    // IronRDP asks this only about certificates the system does not trust for
    // the name. No certificate is for this address, so it asks every time.
    tls.certificate_validation_callback = Some(Arc::new(move |certificate, _, _| {
        seen.store(certificate == leaf, Ordering::Relaxed);
        certificate == leaf
    }));
    let config = ConnectionConfig {
        initial_sequence_number: rand::random(),
        ..Default::default()
    };
    let tunnel = TunnelConfig {
        request_id: request.request_id,
        security_cookie: request.security_cookie,
    };
    let mut whole = UdpTransportConfig::new(peer, "0.0.0.0".into(), tunnel);
    (whole.connection_config, whole.tls) = (config, tls);
    let any: IpAddr = match peer {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).await?;
    // Moving pictures come in bursts of hundreds of datagrams. The system's
    // usual room is for about 50, and what does not fit is lost.
    socket2::SockRef::from(&socket).set_recv_buffer_size(ROOM)?;
    let open = connect_udp_with_socket(whole, socket);
    let transport = timeout(Duration::from_secs(20), open).await??;
    ensure!(
        same.load(Ordering::Relaxed),
        "The certificate on UDP is not the one accepted on TCP."
    );
    Ok(transport)
}
