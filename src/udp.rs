//! The UDP side channel of a session. Optional: whatever fails here leaves the
//! desktop on TCP. The protocol itself is IronRDP's.
use crate::auth;
use anyhow::{Result, ensure};
use ironrdp_core::{decode, encode_vec};
use ironrdp_pdu::rdp::{
    autodetect::{
        AutoDetectRequest, AutoDetectResponse, BW_RESULTS_CONTINUOUS, BW_START_RELIABLE_UDP,
        BW_STOP_RELIABLE_UDP,
    },
    multitransport::{MultitransportRequestPdu, RequestedProtocol},
};
use ironrdp_rdpeudp::ConnectionConfig;
use ironrdp_rdpeudp_tokio::{
    MultitransportBootstrap, TunnelMessage, UdpTlsConfig, UdpTransport, UdpTransportSender,
};
use ironrdp_tls::CertificateValidation;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{task::JoinHandle, time::timeout};

/// The desktop had moved to UDP and that connection ended. TCP alone still works.
#[derive(Debug)]
pub struct Lost;
impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The UDP connection to the computer was lost.")
    }
}

impl std::error::Error for Lost {}

enum State {
    Off,
    Opening(u32, JoinHandle<Result<UdpTransport>>),
    Open(UdpTransport),
}

pub enum Event {
    /// Answer to the server's request: its number, and whether UDP works.
    Answer(u32, bool),
    /// Data for the desktop, and what the server's measurements call for.
    Data(Vec<u8>, Option<TunnelMessage>),
    Closed,
}

pub struct Channel {
    state: State,
    /// Arrived before the server's message on TCP that moves the desktop here.
    pub held: Option<Vec<u8>>,
    /// Start and bytes so far of a bandwidth measurement by the server.
    measuring: Option<(Instant, u32)>,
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
            measuring: None,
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
        {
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
                    let Some(message) = transport.recv_message().await else {
                        self.state = State::Off;
                        return Event::Closed;
                    };
                    let reply = self.measure(&message);
                    return Event::Data(message.data, reply);
                }
                _ => std::future::pending().await,
            }
        }
    }

    // MS-RDPBCGR 3.2.5.14: the server times data on the channel it uses.
    fn measure(&mut self, message: &TunnelMessage) -> Option<TunnelMessage> {
        let mut sub_headers = Vec::new();
        if let Some((_, bytes)) = &mut self.measuring {
            *bytes = bytes.saturating_add(message.data.len() as u32);
        }
        for header in &message.sub_headers {
            let request = encode_vec(header).ok()?;
            let response = match decode(&request).ok()? {
                AutoDetectRequest::RttRequest {
                    sequence_number, ..
                } => AutoDetectResponse::RttResponse { sequence_number },
                AutoDetectRequest::BandwidthMeasureStart {
                    request_type: BW_START_RELIABLE_UDP,
                    ..
                } => {
                    self.measuring = Some((Instant::now(), message.data.len() as u32));
                    continue;
                }
                AutoDetectRequest::BandwidthMeasureStop {
                    sequence_number,
                    request_type: BW_STOP_RELIABLE_UDP,
                    ..
                } => {
                    let (time, byte_count) = self
                        .measuring
                        .take()
                        .map_or((0, 0), |(at, bytes)| (at.elapsed().as_millis(), bytes));
                    AutoDetectResponse::BandwidthMeasureResults {
                        sequence_number,
                        response_type: BW_RESULTS_CONTINUOUS,
                        time_delta_ms: time.clamp(1, u128::from(u32::MAX)) as u32,
                        byte_count,
                    }
                }
                _ => continue,
            };
            sub_headers.push(decode(&encode_vec(&response).ok()?).ok()?);
        }
        (!sub_headers.is_empty()).then_some(TunnelMessage {
            sub_headers,
            data: Vec::new(),
        })
    }
}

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
    let mut channel = MultitransportBootstrap::new(request);
    let open = channel.connect(peer, "0.0.0.0".into(), config, tls);
    timeout(Duration::from_secs(20), open).await??;
    ensure!(
        same.load(Ordering::Relaxed),
        "The certificate on UDP is not the one accepted on TCP."
    );
    channel
        .take_transport()
        .ok_or_else(|| anyhow::anyhow!("No UDP connection"))
}
