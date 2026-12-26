use crate::{
    Profile, auth,
    clipboard::Clipboard,
    game::{Answer, Ask, Pipe},
    late::Late,
    monitors::{self, Want},
    pictures::{self, Pictures},
    silence::{self, Silence},
    sound,
    trust::{self, Seen, Store},
    udp, vault,
};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_connector::{
    self as conn, ClientConnector, ClientConnectorState, ConnectorError, ConnectorErrorKind,
    Credentials, Sequence as _,
    credssp::{CredsspAuth, CredsspSequence},
};
use ironrdp_dvc::{DvcMessageBatch, pdu::SoftSyncTunnelType};
use ironrdp_egfx::{
    client::{GraphicsPipelineClient, GraphicsPipelineHandler},
    decode::H264Decoder,
    pdu::{CapabilitiesV8Flags, CapabilitiesV81Flags, CapabilitiesV107Flags, CapabilitySet},
};
use ironrdp_input::{Database, Operation};
use ironrdp_pdu::{
    Action,
    gcc::{ConnectionType, KeyboardType, MultiTransportFlags, RdpVersion},
    nego::SecurityProtocol,
    rdp::{
        capability_sets::{MajorPlatformType, RailSupportLevel, client_codecs_capabilities},
        client_info::{CompressionType, PerformanceFlags, TimezoneInfo},
        finalization_messages::FontPdu,
        headers::{ShareDataPdu, ShareDataPduType, decode_share_data, encode_share_data},
        multitransport::MultitransportResponsePdu,
    },
};
use ironrdp_rdpeudp_tokio::TunnelMessage;
use ironrdp_server::PixelFormat;
use ironrdp_session::{
    ActiveStage, ActiveStageBuilder, ActiveStageOutput, DrawingOrdersConfig, image::DecodedImage,
};
use ironrdp_tokio::{self as rdp, FramedWrite, TokioFramed, reqwest::ReqwestNetworkClient};
use std::{
    collections::VecDeque,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, sync::mpsc::Receiver, time::timeout};
use tokio_rustls::{client::TlsStream, rustls::pki_types::ServerName};

#[derive(Clone)]
pub struct Options {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub domain: Option<String>,
    pub pin: Option<[u8; 32]>,
    pub profile: Profile,
    /// Of the desktop at first. None: what suits this screen.
    pub size: Option<(usize, usize)>,
    pub password: String,
    /// Offer the computer to send the desktop over UDP.
    pub udp: bool,
    pub clipboard: bool,
    pub sound: bool,
    /// Keep the server's picture cache on this computer for the next session.
    pub pictures: bool,
}

impl Options {
    /// Name of what is saved for this account on this computer.
    fn entry(&self) -> String {
        let user = match &self.domain {
            Some(domain) => format!("{domain}\\{}", self.user),
            None => self.user.clone(),
        };
        vault::entry(&trust::address(&self.host, self.port), &user)
    }
}

fn first_size(profile: Profile, window: Option<(usize, usize)>) -> conn::DesktopSize {
    #[cfg(windows)]
    let window = window.or_else(crate::native::work_area);
    if let Some((width, height)) =
        window.and_then(|area| crate::viewer::requested_size(area, profile))
    {
        return conn::DesktopSize {
            width: width as u16,
            height: height as u16,
        };
    }
    let width = profile.width().min(1920) as u16;
    conn::DesktopSize {
        width,
        height: width * 9 / 16,
    }
}

/// What the server may leave out of the desktop to save bandwidth.
fn experience(profile: Profile) -> (ConnectionType, PerformanceFlags) {
    let plain = PerformanceFlags::DISABLE_FULLWINDOWDRAG
        | PerformanceFlags::DISABLE_MENUANIMATIONS
        | PerformanceFlags::DISABLE_WALLPAPER
        | PerformanceFlags::DISABLE_CURSOR_SHADOW;
    let smooth = PerformanceFlags::ENABLE_FONT_SMOOTHING;
    match profile {
        Profile::Slow => (ConnectionType::BroadbandLow, plain | smooth),
        Profile::Balanced => (ConnectionType::Autodetect, plain | smooth),
        Profile::Native => (
            ConnectionType::Autodetect,
            smooth | PerformanceFlags::ENABLE_DESKTOP_COMPOSITION,
        ),
    }
}

/// H.264 is offered only with the decoder that Windows brings along. Without
/// one the server uses its other codecs, which IronRDP decodes itself.
pub fn h264() -> Option<Box<dyn H264Decoder>> {
    #[cfg(windows)]
    {
        use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
        // The graphics channel takes the planes, so the matrix is not used.
        match MediaFoundationH264Decoder::new(YuvMatrix::Bt709Full) {
            Ok(decoder) => return Some(Box::new(decoder)),
            Err(e) => eprintln!("No H.264: {e}"),
        }
    }
    #[cfg(all(test, not(windows)))]
    if std::env::var("BREEZE_BLIND").is_ok() {
        return Some(Box::new(crate::game::tests::blind::Blind));
    }
    None
}

/// The decoder, once it has turned a small known picture (64x64, red above blue)
/// into the right colors. Some Windows editions have none, or one that only starts.
pub fn tested_h264() -> Option<Box<dyn H264Decoder>> {
    let picture = h264()?.decode(include_bytes!("probe.h264")).ok()?;
    let (red, blue) = (picture.data().get(..4)?, picture.data().last_chunk::<4>()?);
    let right = red[0] > 200 && red[2] < 60 && blue[0] < 60 && blue[2] > 200;
    right.then(h264)?
}

struct Graphics {
    avc: bool,
}
impl GraphicsPipelineHandler for Graphics {
    // All with the full 100 MB of bitmap cache, which spares a slow line most.
    fn capabilities(&self) -> Vec<CapabilitySet> {
        let (mut v10, mut v81) = (
            CapabilitiesV107Flags::empty(),
            CapabilitiesV81Flags::empty(),
        );
        if self.avc {
            v81 |= CapabilitiesV81Flags::AVC420_ENABLED;
        } else {
            v10 |= CapabilitiesV107Flags::AVC_DISABLED;
        }
        vec![
            CapabilitySet::V10_7 { flags: v10 },
            CapabilitySet::V8_1 { flags: v81 },
            CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::empty(),
            },
        ]
    }
}

fn channels(
    decoder: Option<Box<dyn H264Decoder>>,
    pictures: Option<Pictures>,
) -> ironrdp_dvc::DrdynvcClient {
    let avc = decoder.is_some();
    let graphics = GraphicsPipelineClient::new(Box::new(Graphics { avc }), decoder)
        .with_h264_decoder_factory(Box::new(h264));
    let graphics = match pictures {
        Some(pictures) => graphics.with_persistent_cache(Box::new(pictures)),
        None => graphics,
    };
    let display = ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new()));
    ironrdp_dvc::DrdynvcClient::new()
        .with_dynamic_channel(display)
        .with_dynamic_channel(graphics)
        .with_dynamic_channel(Ask::default())
}

#[allow(deprecated)]
fn config(opts: Options) -> Result<conn::Config> {
    let (connection_type, performance_flags) = experience(opts.profile);
    let codecs = client_codecs_capabilities(&[]).map_err(anyhow::Error::msg)?;
    Ok(conn::Config {
        desktop_size: first_size(opts.profile, opts.size),
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        // Offer both, the server picks. `handshake` refuses to go on with TLS
        // alone where NLA was used before. Plain RDP security is never offered.
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: opts.user,
            password: opts.password,
        },
        domain: opts.domain,
        // xrdp never resizes the session of a client older than build 420.
        client_build: 18363,
        client_name: "BreezeRDP".into(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type,
        ime_file_name: String::new(),
        bitmap: Some(conn::BitmapConfig {
            lossy_compression: true,
            color_depth: 32,
            codecs,
            drawing_orders: true,
        }),
        dig_product_id: String::new(),
        client_dir: "BreezeRDP".into(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        hardware_id: None,
        request_data: None,
        // Servers without NLA open the session directly instead of asking again.
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: (opts.sound && sound::HERE).then_some(conn::AudioPlaybackMode::Client),
        performance_flags,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: Some(CompressionType::Rdp61),
        enable_server_pointer: false,
        pointer_software_rendering: false,
        multitransport_flags: opts.udp.then_some(
            MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR
                | MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP,
        ),
        support_dyn_vc_gfx_protocol: true,
        rdp_version: RdpVersion::V5_PLUS,
    })
}

/// Every so often one picture held back is confirmed; Windows then sends one more.
/// Measured on Windows 11: without any confirmation it stops drawing the desktop
/// after 104 s and ends the session 171 s later.
pub(crate) const BREATH: Duration = Duration::from_secs(20);

/// Whether a packet ends with RDPGFX_FRAME_ACKNOWLEDGE_PDU (MS-RDPEGFX 2.2.2.13).
fn says_drawn(packet: &[u8]) -> bool {
    (packet.last_chunk::<20>()).is_some_and(|pdu| pdu[..8] == [13, 0, 0, 0, 20, 0, 0, 0])
}

fn framebuffer(size: conn::DesktopSize) -> Result<DecodedImage> {
    ensure!(
        size.width > 0
            && size.height > 0
            && u32::from(size.width) * u32::from(size.height) <= 16_777_216,
        "Unsupported desktop size"
    );
    Ok(DecodedImage::new(
        PixelFormat::RgbA32,
        size.width,
        size.height,
    ))
}

#[derive(Debug)]
pub struct SocketOpen;
impl std::fmt::Display for SocketOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Could not reach the computer. Check the address and port. If it is on a private network, is your VPN connected?",
        )
    }
}

pub struct Session {
    pub peer: IpAddr,
    activation: conn::connection_activation::ConnectionActivationFactory,
    refresh: bool,
    suppress: bool,
    socket: TokioFramed<TlsStream<TcpStream>>,
    stage: ActiveStage,
    early: VecDeque<(Action, Vec<u8>)>,
    udp: udp::Channel,
    /// Answers on their way out over UDP.
    replies: Vec<TunnelMessage>,
    /// "This picture is drawn", kept back so that the server draws no more.
    /// Since when nothing was confirmed, and what waits over TCP.
    pub(crate) held: Option<(Instant, Vec<Vec<u8>>)>,
    silence: Silence,
    input: Database,
    late: Late,
    pub image: DecodedImage,
    clipboard: Option<Clipboard>,
    /// The person wants to hear the other computer.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub sound: bool,
}

pub async fn connect(options: Options) -> Result<Session> {
    connect_with(options, Store::open()).await
}

pub async fn connect_with(options: Options, store: Result<Store>) -> Result<Session> {
    timeout(Duration::from_secs(30), Box::pin(handshake(options, store)))
        .await
        .context("The computer did not finish the sign-in in time.")?
}

// One place turns protocol errors into words for the person signing in.
fn negotiation_error(error: ConnectorError) -> anyhow::Error {
    let words = match error.kind() {
        ConnectorErrorKind::Negotiation(_) | ConnectorErrorKind::Reason(_) => {
            "The computer asks for a kind of sign-in that BreezeRDP does not have. It must allow NLA or TLS."
        }
        _ => "The computer answered, but not like a Remote Desktop server. Is the port right?",
    };
    anyhow::Error::new(error).context(words)
}

fn logon_error(error: ConnectorError, nla: bool) -> anyhow::Error {
    let words = match error.kind() {
        // NTSTATUS values from the server, MS-ERREF 2.3.1.
        ConnectorErrorKind::Credssp(e) => match e.nstatus.as_ref().map(|s| s.0) {
            Some(0xC000_006D | 0xC000_006A | 0xC000_0064 | 0x8009_030C) => {
                "Wrong user name or password."
            }
            Some(0xC000_006E | 0xC000_015B | 0xC000_006F | 0xC000_0070) => {
                "The computer does not allow this account to sign in remotely."
            }
            Some(0xC000_0071 | 0xC000_0224) => {
                "The password has expired. Change it on the computer first."
            }
            Some(0xC000_0072 | 0xC000_0193) => "This account is disabled or has expired.",
            Some(0xC000_0234) => {
                "This account is locked after too many wrong passwords. Try again later."
            }
            _ => "The computer refused the sign-in. Check the user name and password.",
        },
        ConnectorErrorKind::AccessDenied => {
            "The computer does not allow this account to sign in remotely."
        }
        _ if nla => "The computer ended the sign-in. Check the user name and password.",
        _ => "The computer ended the connection while the desktop was starting.",
    };
    anyhow::Error::new(error).context(words)
}

/// TCP and the open part of the negotiation. Returns before TLS, and before
/// anything but the user name was sent.
async fn negotiate(
    options: Options,
    channels: impl Future<Output = Result<ironrdp_dvc::DrdynvcClient>>,
    clipboard: Option<ironrdp_cliprdr::CliprdrClient>,
) -> Result<(TcpStream, ClientConnector, rdp::ShouldUpgrade, bool)> {
    let open = TcpStream::connect((options.host.clone(), options.port));
    let tcp = timeout(Duration::from_secs(12), open)
        .await
        .map_err(anyhow::Error::from)
        .and_then(|opened| opened.map_err(anyhow::Error::from))
        .context(SocketOpen)?;
    tcp.set_nodelay(true)?;
    let sound = options.sound;
    let mut machine = ClientConnector::new(config(options)?, tcp.local_addr()?)
        .with_static_channel(channels.await?);
    if let Some(clipboard) = clipboard {
        machine.attach_static_channel(clipboard);
    }
    if sound {
        sound::attach(&mut machine);
    }
    let mut socket = TokioFramed::new(tcp);
    let start = rdp::connect_begin(&mut socket, &mut machine)
        .await
        .map_err(negotiation_error)?;
    let ClientConnectorState::EnhancedSecurityUpgrade { selected_protocol } = &machine.state else {
        bail!("Unexpected negotiation state");
    };
    let nla = selected_protocol.intersects(SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX);
    ensure!(
        nla || *selected_protocol == SecurityProtocol::SSL,
        "The computer did not agree to an encrypted connection."
    );
    let (tcp, tail) = socket.into_inner();
    ensure!(tail.is_empty(), "Unexpected bytes at TLS upgrade");
    Ok((tcp, machine, start, nla))
}

fn leaf(
    tls: &TlsStream<TcpStream>,
) -> Result<&tokio_rustls::rustls::pki_types::CertificateDer<'static>> {
    let certs = tls.get_ref().1.peer_certificates();
    certs
        .and_then(|c| c.first())
        .context("Missing server certificate")
}

const NO_TLS: &str = "The encrypted connection could not be set up.";

/// Look at the certificate and the sign-in method, then hang up. Sends
/// neither user name nor password.
pub async fn probe(host: &str, port: u16) -> Result<Seen> {
    let look = async {
        let options = Options {
            host: host.into(),
            port,
            user: String::new(),
            domain: None,
            pin: None,
            profile: Profile::Slow,
            size: None,
            password: String::new(),
            udp: false,
            clipboard: false,
            sound: false,
            pictures: false,
        };
        let none = async { Ok(ironrdp_dvc::DrdynvcClient::new()) };
        let (tcp, _, _, nla) = negotiate(options, none, None).await?;
        let (tls, observer) = auth::Observer::connector()?;
        let mut tls = tls
            .connect(ServerName::try_from(host.to_owned())?, tcp)
            .await
            .context(NO_TLS)?;
        let certificate = auth::Certificate::read(leaf(&tls)?)?;
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut tls).await;
        Ok(Seen {
            certificate,
            system: observer.system_trust(),
            nla,
        })
    };
    timeout(Duration::from_secs(30), Box::pin(look))
        .await
        .context("The computer did not answer in time.")?
}

/// `connect_finalize` with a look at the license request, and with UDP opened
/// on the side: its answer goes out later, from the running session.
async fn finalize(
    mut machine: ClientConnector,
    socket: &mut TokioFramed<TlsStream<TcpStream>>,
    name: String,
    leaf: Vec<u8>,
    channel: &mut udp::Channel,
    old_xrdp: &mut bool,
) -> conn::ConnectorResult<conn::ConnectionOutcome> {
    use conn::{MultitransportResult, Sequence, custom_err};
    let mut buf = ironrdp_core::WriteBuf::new();
    if machine.should_perform_credssp() {
        let key = auth::public_key(&leaf.as_slice().into())
            .map_err(|e| conn::reason_err!("certificate", "{e}"))?;
        let (credssp, request) =
            CredsspSequence::init_for_connector(&machine, name.into(), key, CredsspAuth::Ntlm)?;
        let mut network = ReqwestNetworkClient::new();
        let done =
            rdp::perform_credssp_with_context(socket, &mut network, &mut buf, credssp, request);
        machine.complete_credssp(done.await?)?;
    }
    loop {
        if let Some(request) = machine.multitransport_request().cloned() {
            let peer = socket.get_inner().0.get_ref().0.peer_addr();
            if machine.multitransport_soft_sync_negotiated() == Some(true)
                && peer.is_ok_and(|peer| channel.start(request, peer, leaf.clone()))
            {
                buf.clear();
                machine.complete_multitransport(MultitransportResult::Success, &mut buf)?;
            } else {
                let no = MultitransportResult::Failure(MultitransportResponsePdu::E_ABORT);
                rdp::complete_multitransport(&mut machine, socket, no).await?;
            }
            continue;
        }
        let licensing = matches!(
            machine.state,
            ClientConnectorState::LicensingExchange { .. }
        );
        match machine.next_pdu_hint() {
            Some(hint) if licensing => {
                let pdu = socket.read_by_hint(hint).await;
                let mut pdu = pdu.map_err(|e| custom_err!("read license", e))?.to_vec();
                *old_xrdp |= lengthen_license_key(&mut pdu);
                buf.clear();
                let written = machine.step(&pdu, socket.last_read_at(), &mut buf)?;
                if written.size().is_some() {
                    let sent = socket.write_all(buf.filled()).await;
                    sent.map_err(|e| custom_err!("write license", e))?;
                }
            }
            _ => rdp::single_sequence_step(socket, &mut machine, &mut buf).await?,
        }
        if let Some(outcome) = machine.state.take_outcome() {
            return Ok(outcome);
        }
    }
}

// xrdp plays the license exchange with a fixed 511-bit key and ignores the
// answer. IronRDP wants 512 bits, so set the top bit. This key only covers the
// license data, inside TLS. A server that does use it would refuse the answer.
// True if it was that key: only xrdp up to version 0.10.0 has it.
fn lengthen_license_key(pdu: &mut [u8]) -> bool {
    use ironrdp_pdu::rdp::server_license::{LicensePdu, cert::CertificateType};
    let request = ironrdp_pdu::mcs::decode_send_data_indication(pdu)
        .and_then(|data| data.decode_user_data::<LicensePdu>());
    let Ok(LicensePdu::ServerLicenseRequest(request)) = request else {
        return false;
    };
    let Some(CertificateType::Proprietary(cert)) =
        request.server_certificate.map(|c| c.certificate)
    else {
        return false;
    };
    // Little-endian, followed by eight zero bytes.
    let modulus = cert.public_key.modulus;
    if modulus.len() == 72
        && let Some(at) = pdu.windows(72).position(|w| w == modulus)
    {
        let short = pdu[at + 63] < 0x80;
        pdu[at + 63] |= 0x80;
        return short;
    }
    false
}

// xrdp draws and sends pointers as soon as it offers a new desktop size, before
// the client has agreed. IronRDP's sequence drops or refuses those, so they
// wait until the new desktop is there.
fn comes_early(kind: Action, pdu: &[u8], io_channel: u16) -> bool {
    if matches!(kind, Action::FastPath) {
        return true;
    }
    let Ok(data) = ironrdp_pdu::mcs::decode_send_data_indication(pdu) else {
        return false;
    };
    data.channel_id != io_channel
        || decode_share_data(data).is_ok_and(|data| {
            matches!(
                data.pdu,
                ShareDataPdu::Update(_)
                    | ShareDataPdu::Pointer(_)
                    | ShareDataPdu::Compressed { .. }
            )
        })
}

// The font map ends the exchange. xrdp may compress it, which IronRDP's sequence
// refuses. Returns the plain one, always the same, and relabels the original as
// a message the session only unpacks: later ones refer back to its bytes.
fn compressed_font_map(pdu: &mut [u8]) -> Result<Option<Vec<u8>>> {
    let data = ironrdp_pdu::mcs::decode_send_data_indication(pdu).and_then(decode_share_data);
    let Ok(data) = data else { return Ok(None) };
    let ShareDataPdu::Compressed {
        pdu_type: ShareDataPduType::FontMap,
        data: body,
    } = data.pdu
    else {
        return Ok(None);
    };
    let kind = pdu.len() - body.len() - 4;
    pdu[kind] = ShareDataPduType::BitmapCacheErrorPdu as u8;
    let mut plain = ironrdp_core::WriteBuf::new();
    encode_share_data(
        data.initiator_id,
        data.channel_id,
        data.share_id,
        ShareDataPdu::FontMap(FontPdu::default()),
        &mut plain,
    )?;
    // Made as a client's message. A server's differs only in this byte.
    plain.filled_mut()[7] = 0x68;
    Ok(Some(plain.filled().to_vec()))
}

async fn handshake(options: Options, store: Result<Store>) -> Result<Session> {
    let name = options.host.clone();
    let address = trust::address(&name, options.port);
    let explicit = options.pin;
    // A pin given by hand works without the list. Otherwise the list decides,
    // so a list that cannot be read stops the connection here.
    let mut store = match explicit {
        Some(_) => store.ok(),
        None => Some(store?),
    };
    let known = store.as_ref().and_then(|s| s.get(&address));
    let tls = auth::connector(explicit.or(known.and_then(|k| k.pin)))?;
    let (mut clipboard, remote) = match options.clipboard.then(Clipboard::start) {
        Some(Ok((clipboard, backend))) => (
            Some(clipboard),
            Some(ironrdp_cliprdr::CliprdrClient::new(backend)),
        ),
        Some(Err(error)) => {
            eprintln!("{error:#}");
            (None, None)
        }
        None => (None, None),
    };
    // Starting the decoder takes a moment, about as long as reaching the server.
    let decoder = tokio::task::spawn_blocking(tested_h264);
    let sound = options.sound;
    let entry = options.pictures.then(|| options.entry());
    let pictures = entry.and_then(|entry| pictures::open(&entry).ok());
    let channels = async {
        let channels = channels(decoder.await?, pictures);
        Ok(if sound {
            sound::dynamic(channels)
        } else {
            channels
        })
    };
    let (tcp, mut machine, start, nla) = negotiate(options, channels, remote).await?;
    let peer = tcp.peer_addr()?.ip();
    ensure!(
        nla || !known.is_some_and(|k| k.nla),
        "This computer used NLA before and does not offer it now. The password was not sent. Connect again and decide in the question that appears."
    );
    let tls = tls
        .connect(ServerName::try_from(name.clone())?, tcp)
        .await
        .map_err(|e| {
            use tokio_rustls::rustls::Error;
            let words = match e.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
                Some(Error::General(m)) if m == auth::MISMATCH && explicit.is_some() => {
                    "The certificate does not match the pin. The password was not sent."
                }
                Some(Error::General(m)) if m == auth::MISMATCH => {
                    "The certificate of this computer has changed. The password was not sent. Connect again to compare the fingerprints."
                }
                Some(Error::InvalidCertificate(_)) => {
                    "The certificate of this computer is not trusted yet. The password was not sent."
                }
                _ => NO_TLS,
            };
            anyhow::Error::new(e).context(words)
        })?;
    let certificate = leaf(&tls)?.to_vec();
    let mut socket = TokioFramed::new(tls);
    // The certificate is verified. Only from here on may the password go out.
    rdp::mark_as_upgraded(start, &mut machine);
    let (mut udp, mut old_xrdp) = (udp::Channel::new(), false);
    let outcome = finalize(
        machine,
        &mut socket,
        name,
        certificate,
        &mut udp,
        &mut old_xrdp,
    );
    let outcome = Box::pin(outcome).await;
    let result = outcome
        .and_then(conn::ConnectionOutcome::into_connected)
        .map_err(|e| logon_error(e, nla))?;
    if nla
        && explicit.is_none()
        && let Some(Err(e)) = store.as_mut().map(|s| s.saw_nla(&address))
    {
        eprintln!("Could not remember that this computer uses NLA: {e:#}");
    }
    if let Some(clipboard) = &mut clipboard {
        let channels = &result.static_channels;
        let id = channels.get_channel_id_by_type::<ironrdp_cliprdr::CliprdrClient>();
        clipboard.joined(id, old_xrdp);
    }
    let image = framebuffer(result.desktop_size)?;
    let mut stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: false,
        pointer_software_rendering: false,
    }
    .build();
    stage.set_drawing_orders(
        result
            .drawing_orders_color_depth
            .map(|color_depth| DrawingOrdersConfig { color_depth }),
    );
    if udp.opening() {
        stage.expect_reliable_udp_dvc_tunnel()?;
    }
    Ok(Session {
        peer,
        activation: result.activation_factory,
        refresh: result.refresh_rect_support,
        suppress: result.suppress_output_support,
        socket,
        stage,
        early: VecDeque::new(),
        udp,
        replies: Vec::new(),
        held: None,
        silence: Silence::new(Instant::now()),
        image,
        input: Database::new(),
        late: Late::default(),
        clipboard,
        sound,
    })
}

impl Session {
    // Windows can deactivate the desktop and negotiate a new surface after
    // sign-in. Keep the existing transport, credentials and virtual channels.
    async fn reactivate(&mut self) -> Result<()> {
        use conn::connection_activation::ConnectionActivationState;
        let mut sequence = self.activation.create();
        let mut scratch = ironrdp_core::WriteBuf::new();
        loop {
            match sequence.connection_activation_state() {
                ConnectionActivationState::Finalized {
                    desktop_size,
                    share_id,
                    static_channel_chunk_size,
                    enable_server_pointer,
                    pointer_software_rendering,
                    drawing_orders_color_depth,
                    refresh_rect_support,
                    suppress_output_support,
                    ..
                } => {
                    ensure!(
                        self.stage.reactivate(
                            sequence.io_channel_id(),
                            sequence.user_channel_id(),
                            share_id,
                            enable_server_pointer,
                            pointer_software_rendering,
                            static_channel_chunk_size
                        ),
                        "Invalid channel size"
                    );
                    self.stage.set_drawing_orders(
                        drawing_orders_color_depth
                            .map(|color_depth| DrawingOrdersConfig { color_depth }),
                    );
                    // The graphics channel does not repeat what is already here.
                    if (self.image.width(), self.image.height())
                        != (desktop_size.width, desktop_size.height)
                    {
                        self.image = framebuffer(desktop_size)?;
                    }
                    self.refresh = refresh_rect_support;
                    self.suppress = suppress_output_support;
                    return Ok(());
                }
                ConnectionActivationState::Redirected { .. } => {
                    bail!("Automatic server redirection is disabled")
                }
                _ if sequence.next_pdu_hint().is_none() => {
                    rdp::single_sequence_step(&mut self.socket, &mut sequence, &mut scratch).await?
                }
                _ => {
                    let (kind, pdu) = self.socket.read_pdu().await?;
                    let mut pdu = Vec::from(pdu);
                    ensure!(self.early.len() < 4096, "Too much data while resizing");
                    let pdu = match compressed_font_map(&mut pdu)? {
                        Some(font_map) => {
                            self.early.push_back((kind, pdu));
                            font_map
                        }
                        None if comes_early(kind, &pdu, sequence.io_channel_id()) => {
                            self.early.push_back((kind, pdu));
                            continue;
                        }
                        None => pdu,
                    };
                    scratch.clear();
                    let at = self.socket.last_read_at();
                    if sequence.step(&pdu, at, &mut scratch)?.size().is_some() {
                        self.socket.write_all(scratch.filled()).await?;
                    }
                }
            }
        }
    }

    // Only the waiting part may be cancelled by the viewer's event loop.
    pub async fn read(&mut self) -> Result<Vec<ActiveStageOutput>> {
        if self.stage.reliable_udp_dvc_tunnel_in_use()
            && let Some(held) = self.udp.held.take()
        {
            return self.desktop_data(&held);
        }
        let (kind, payload) = match self.early.pop_front() {
            Some(early) => early,
            None => tokio::select! {
                next = self.socket.read_pdu() => {
                    let (kind, payload) = next.context("The connection to the computer was lost.")?;
                    (kind, payload.into())
                }
                event = self.udp.next() => return self.side_channel(event),
            },
        };
        Ok(self
            .stage
            .process(&mut self.image, kind, &payload, self.socket.last_read_at())?)
    }

    fn side_channel(&mut self, event: udp::Event) -> Result<Vec<ActiveStageOutput>> {
        match event {
            udp::Event::Answer(id, works) => {
                let answer = if works {
                    MultitransportResponsePdu::success(id)
                } else {
                    MultitransportResponsePdu::abort(id)
                };
                let answer = self.stage.encode_multitransport_response(&answer)?;
                let moved = self.stage.settle_reliable_udp_dvc_tunnel(works)?;
                Ok([Some(answer), moved]
                    .into_iter()
                    .flatten()
                    .map(ActiveStageOutput::ResponseFrame)
                    .collect())
            }
            udp::Event::Data(data) => {
                self.silence.heard(Instant::now());
                if data.is_empty() {
                    Ok(Vec::new())
                } else if self.stage.reliable_udp_dvc_tunnel_in_use() {
                    self.desktop_data(&data)
                } else {
                    self.udp.held = Some(data);
                    Ok(Vec::new())
                }
            }
            udp::Event::Closed(why) if self.stage.reliable_udp_dvc_tunnel_in_use() => {
                Err(udp::Lost(why).into())
            }
            udp::Event::Closed(_) => {
                self.stage.disable_reliable_udp_dvc_tunnel()?;
                Ok(Vec::new())
            }
        }
    }

    fn desktop_data(&mut self, data: &[u8]) -> Result<Vec<ActiveStageOutput>> {
        let udp = SoftSyncTunnelType::RELIABLE_UDP;
        let (batch, outputs) = self
            .stage
            .process_dvc_tunnel(&mut self.image, udp, data)
            .map_err(|e| udp::Lost(format!("{:#}", anyhow::Error::from(e))))?;
        for message in batch.into_messages() {
            self.replies.push(message.encode_unframed_pdu()?.into());
        }
        Ok(outputs)
    }

    async fn send_replies(&mut self) -> Result<()> {
        let hold = self.held.is_some();
        let due = |m: &mut TunnelMessage| !(hold && says_drawn(&m.data));
        let replies: Vec<_> = self.replies.extract_if(.., due).collect();
        for message in replies {
            self.reply(message).await?;
        }
        Ok(())
    }

    async fn reply(&mut self, message: TunnelMessage) -> Result<()> {
        let sender = self.udp.sender();
        let sender = sender.ok_or_else(|| udp::Lost("closed".into()))?;
        let sent = sender.send_message(message).await;
        Ok(sent.map_err(|e| udp::Lost(format!("send: {e}")))?)
    }

    // Channels the server moved to UDP must be answered there.
    async fn send_channel(&mut self, batch: DvcMessageBatch) -> Result<()> {
        if self
            .stage
            .dvc_tunnel_for_channel(batch.channel_id())
            .is_some()
        {
            for message in batch.into_messages() {
                self.replies.push(message.encode_unframed_pdu()?.into());
            }
            return self.send_replies().await;
        }
        let packet = self.stage.encode_dvc_messages(batch.into_messages())?;
        Ok(self.socket.write_all(&packet).await?)
    }

    pub async fn outputs(&mut self, outputs: Vec<ActiveStageOutput>) -> Result<bool> {
        self.send_replies().await?;
        let mut changed = false;
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(data) => {
                    if let Some((_, held)) = self.held.as_mut().filter(|_| says_drawn(&data)) {
                        held.push(data);
                        continue;
                    }
                    let clipboard = self.clipboard.as_mut();
                    if !clipboard.is_some_and(|c| c.queue().takes(&data)) {
                        self.socket.write_all(&data).await?;
                    }
                }
                ActiveStageOutput::GraphicsUpdate(_) => changed = true,
                ActiveStageOutput::Terminate(reason) => {
                    bail!("Server closed the session ({reason:?})")
                }
                ActiveStageOutput::DeactivateAll => {
                    timeout(Duration::from_secs(30), self.reactivate())
                        .await
                        .context("Desktop reactivation timed out")??;
                    changed = true;
                    let late = self.late.take();
                    for output in self.stage.process_fastpath_input(&mut self.image, &late)? {
                        if let ActiveStageOutput::ResponseFrame(data) = output {
                            self.socket.write_all(&data).await?;
                        }
                    }
                }
                _ => {}
            }
        }
        if self.stage.take_bitmap_recovery_request() {
            for packet in self.stage.request_full_redraw(
                self.image.width(),
                self.image.height(),
                self.refresh,
                self.suppress,
            )? {
                self.socket.write_all(&packet).await?;
            }
        }
        Ok(changed)
    }

    pub async fn send(&mut self, actions: Option<Vec<Operation>>) -> Result<()> {
        let events = match actions {
            Some(actions) => self.input.apply(actions),
            None => self.input.release_all(),
        };
        self.late.note(&events);
        self.silence.input();
        let outputs = self
            .stage
            .process_fastpath_input(&mut self.image, &events)?;
        self.outputs(outputs).await?;
        Ok(())
    }

    /// Tell the server which lock keys are on, after the window got the focus.
    #[cfg(windows)]
    pub async fn locks(&mut self, scroll: bool, num: bool, caps: bool) -> Result<()> {
        let event = ironrdp_input::synchronize_event(scroll, num, caps, false);
        let outputs = self
            .stage
            .process_fastpath_input(&mut self.image, &[event])?;
        self.outputs(outputs).await?;
        Ok(())
    }

    /// Confirms the oldest picture held back, when it is time, see `BREATH`.
    async fn breathe(&mut self) -> Result<()> {
        let due = |held: &&mut (Instant, _)| held.0.elapsed() > BREATH;
        let Some((since, held)) = self.held.as_mut().filter(due) else {
            return Ok(());
        };
        *since = Instant::now();
        if !held.is_empty() {
            self.socket.write_all(&held.remove(0)).await?;
        } else if let Some(at) = self.replies.iter().position(|m| says_drawn(&m.data)) {
            let message = self.replies.remove(at);
            self.reply(message).await?;
        }
        Ok(())
    }

    /// Call it often. Fails when UDP carries the desktop and went silent.
    pub async fn watch(&mut self) -> Result<()> {
        self.breathe().await?;
        if !self.over_udp() || !self.refresh {
            return Ok(());
        }
        let tcp = self.socket.get_inner().0.get_ref().0;
        match self.silence.next(Instant::now(), || silence::clear(tcp)) {
            silence::Act::Nothing => {}
            silence::Act::Ask => {
                for packet in self.stage.request_full_redraw(16, 16, true, false)? {
                    self.socket.write_all(&packet).await?;
                }
            }
            silence::Act::Lost => return Err(udp::Lost(udp::SILENT.into()).into()),
        }
        Ok(())
    }

    pub fn over_udp(&self) -> bool {
        self.stage.reliable_udp_dvc_tunnel_in_use()
    }

    /// Whether the viewer's window has the focus.
    pub fn focus(&mut self, focused: bool) {
        if let Some(clipboard) = &mut self.clipboard {
            clipboard.focus(focused);
        }
    }

    pub fn stop_files(&mut self) {
        if let Some(clipboard) = &mut self.clipboard {
            clipboard.stop_files(&mut self.stage);
        }
    }

    /// Pass on what the clipboards want from each other. Returns something to
    /// tell the person, if any.
    pub async fn clipboard(&mut self) -> Result<Option<String>> {
        let Some(clipboard) = &mut self.clipboard else {
            return Ok(None);
        };
        let notice = clipboard.collect(&mut self.stage)?;
        // As long as the line takes it at once, 170 Mbit/s at most.
        for _ in 0..16 {
            let Some(part) = clipboard.queue().part() else {
                break;
            };
            let (length, start) = (part.len(), Instant::now());
            self.socket.write_all(part).await?;
            clipboard.queue().wrote(length, start.elapsed());
        }
        Ok(notice)
    }

    /// How many monitors its desktop may have, 0 if the server has not said.
    pub fn monitors(&self) -> u32 {
        let told = self.stage.display_control_capabilities();
        told.map_or(0, |told| told.max_num_monitors())
    }

    /// False: too early, try again.
    pub async fn resize(&mut self, want: &Want) -> Result<bool> {
        let batch = match want {
            Want::Size(width, height) => self.stage.prepare_resize(*width, *height, None, None),
            Want::Monitors(places) => {
                let layout = monitors::layout(places)?;
                match self.stage.prepare_monitor_layout(&layout) {
                    // More pixels than this server takes. Its desktop stays.
                    Some(Err(_)) => return Ok(true),
                    batch => batch,
                }
            }
        };
        let Some(batch) = batch else {
            return Ok(false);
        };
        self.send_channel(batch?).await?;
        self.late.take();
        Ok(true)
    }

    /// Say something to the other computer about game mode. False: it does not
    /// offer that.
    pub async fn say_game(&mut self, message: impl Into<Vec<u8>>) -> Result<bool> {
        let ask = self.stage.get_dvc_mut::<Ask>();
        let Some(message) = ask.and_then(|mut a| a.processor_mut().say(message.into())) else {
            return Ok(false);
        };
        self.send_channel(message?).await?;
        Ok(true)
    }

    /// What it answers.
    pub fn game_answer(&mut self) -> Option<Result<Answer>> {
        (self.stage.get_dvc_mut::<Ask>())?.processor_mut().answer()
    }

    /// For game mode through this connection. The second one returns what to
    /// `say_game`.
    pub fn game_pipe(&mut self) -> Option<(Arc<Pipe>, Receiver<Vec<u8>>)> {
        Some((self.stage.get_dvc_mut::<Ask>())?.processor_mut().pipe())
    }

    /// While something else shows the desktop, the computer need not send it.
    pub async fn pause(&mut self, pause: bool) -> Result<()> {
        if self.suppress {
            let all = (self.image.width(), self.image.height());
            let packet = self.stage.encode_suppress_output((!pause).then_some(all))?;
            self.socket.write_all(&packet).await?;
            self.silence.rest(Instant::now(), pause);
        }
        Ok(())
    }

    /// The same for a server that must go on drawing: it sends one picture
    /// every 20 s, as long as its last ones are not confirmed. Needs `watch`.
    pub async fn hold(&mut self, hold: bool) -> Result<()> {
        if hold {
            self.held
                .get_or_insert_with(|| (Instant::now(), Vec::new()));
        } else {
            for packet in self.held.take().into_iter().flat_map(|(_, held)| held) {
                self.socket.write_all(&packet).await?;
            }
            self.send_replies().await?;
        }
        self.silence.rest(Instant::now(), hold);
        Ok(())
    }

    /// Write the picture cache to the disk, if it is to be kept. Nothing can
    /// be drawn after that.
    pub fn keep_pictures(&mut self) {
        let channels = self
            .stage
            .get_svc_processor_mut::<ironrdp_dvc::DrdynvcClient>();
        if let Some(channels) = channels
            && let Some(id) = channels
                .get_dvc::<GraphicsPipelineClient>()
                .map(|graphics| graphics.channel_id())
        {
            channels.close_channel(id);
        }
    }

    pub async fn close(&mut self) -> Result<()> {
        self.send(None).await?;
        let outputs = self.stage.graceful_shutdown()?;
        self.outputs(outputs).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const NLA: u8 = 8;
    const TLS: u8 = 1;
    const PLAIN: u8 = 0;

    fn store() -> Store {
        let name = format!("breezerdp-client-{:x}.txt", rand::random::<u64>());
        Store::load(std::env::temp_dir().join(name)).unwrap()
    }

    fn remove(store: &Store) {
        let _ = std::fs::remove_file(store.path());
    }

    // A server that picks `protocol`, then records what arrives through TLS.
    async fn serve(listener: &TcpListener, id: &auth::Identity, protocol: u8) -> (Vec<u8>, usize) {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 4];
        tcp.read_exact(&mut request).await.unwrap();
        let length = usize::from(u16::from_be_bytes([request[2], request[3]]));
        request.resize(length, 0);
        tcp.read_exact(&mut request[4..]).await.unwrap();
        let confirm = [
            3, 0, 0, 19, 14, 0xd0, 0, 0, 0, 0, 0, 2, 0, 8, 0, protocol, 0, 0, 0,
        ];
        tcp.write_all(&confirm).await.unwrap();
        let Ok(mut tls) = id.tls.accept(tcp).await else {
            return (request, 0);
        };
        // One read is enough: any byte here comes after the certificate check.
        let mut buf = [0; 4096];
        (request, tls.read(&mut buf).await.unwrap_or(0))
    }

    // The error of a sign-in and the number of bytes sent through TLS.
    async fn sign_in(
        listener: &TcpListener,
        id: &auth::Identity,
        protocol: u8,
        store: &Store,
    ) -> (String, usize) {
        let options = Options {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            user: "alex".into(),
            domain: None,
            pin: None,
            profile: Profile::Slow,
            size: None,
            password: "secret".into(),
            udp: true,
            clipboard: false,
            sound: false,
            pictures: false,
        };
        let list = Store::load(store.path().into());
        let (result, (_, sent)) = tokio::join!(
            Box::pin(connect_with(options, list)),
            serve(listener, id, protocol)
        );
        (result.err().expect("no real server here").to_string(), sent)
    }

    #[test]
    fn udp_is_offered_only_when_asked_for() {
        let own = crate::auth::identity().unwrap();
        let offer = |udp| {
            let options = crate::gfx_tests::options(1, &own, udp);
            config(options).unwrap().multitransport_flags
        };
        assert!(offer(false).is_none() && offer(true).is_some());
    }

    #[test]
    fn slow_lines_ask_for_a_plain_desktop() {
        let (line, flags) = experience(Profile::Slow);
        assert_eq!(line, ConnectionType::BroadbandLow);
        assert!(flags.contains(PerformanceFlags::DISABLE_WALLPAPER));
        assert!(flags.contains(PerformanceFlags::DISABLE_FULLWINDOWDRAG));
        for profile in [Profile::Slow, Profile::Balanced, Profile::Native] {
            assert!(
                experience(profile)
                    .1
                    .contains(PerformanceFlags::ENABLE_FONT_SMOOTHING)
            );
        }
        assert!(
            !experience(Profile::Native)
                .1
                .contains(PerformanceFlags::DISABLE_WALLPAPER)
        );
    }

    #[test]
    fn xrdp_license_key_gets_512_bits() {
        // The license request every xrdp 0.9 sends, a constant in its source.
        let hex = "0300015102f08068000403eb70814280003e0101023e017b3c31a6aee874f6b4a50390e7c2c7 \
            39ba531c30546e9005d005ce4418918381000004002c0000004d006900630072006f0073006f \
            0066007400200043006f00720070006f0072006100740069006f006e00000008000000320033 \
            00360000000d000400010000000300b80001000000010000000100000006005c005253413148 \
            000000000200003f0000000100010001c7c9f78e5a38e429c300952ddd4c3e50450b0d9e2a5d \
            186364c42cf78f29d53fc5352234ffad3ae6e39506ae5582e3c8c7b4a847c85071742953896d \
            9ced70000000000000000008004800a8f431b9ab4be6b4f43989d6b1daf61eecb1f0543b5e3e \
            6a71b4f775c8162f2400dee982995f330ba9a694afcb11c3f2db0942682956580156db590369 \
            db7d370000000000000000010000000e000e006d6963726f736f66742e636f6d00"
            .replace(" ", "");
        let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        let before: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
        let mut pdu = before.clone();
        assert!(lengthen_license_key(&mut pdu));
        let changed: Vec<_> = (0..pdu.len()).filter(|&i| pdu[i] != before[i]).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!((before[changed[0]], pdu[changed[0]]), (0x70, 0xf0));
        // Anything else stays as it came.
        let mut other = before[..40].to_vec();
        assert!(!lengthen_license_key(&mut other));
        assert_eq!(other, before[..40]);
    }

    #[test]
    fn drawing_waits_for_the_new_desktop() {
        // MCS Send Data Indication on `channel` with one Share Data PDU.
        let message = |channel: u8, kind: u8| {
            let mut pdu = vec![3, 0, 0, 34, 2, 0xf0, 0x80, 0x68, 0, 6, 3, channel, 0x70, 20];
            pdu.extend([
                20, 0, 0x17, 0, 0xea, 3, 1, 0, 1, 0, 0, 1, 8, 0, kind, 0, 0, 0,
            ]);
            pdu.extend([0, 0]);
            pdu
        };
        let early = |pdu: &[u8]| comes_early(Action::X224, pdu, 1003);
        assert!(early(&message(0xeb, 0x02))); // update
        assert!(early(&message(0xeb, 0x1b))); // pointer
        assert!(early(&message(0xec, 0x1f))); // another channel
        assert!(!early(&message(0xeb, 0x1f))); // synchronize
        assert!(!early(b"junk"));
        assert!(comes_early(Action::FastPath, &[], 1003));

        // A compressed font map, as xrdp sends it.
        let mut packed = vec![3, 0, 0, 40, 2, 0xf0, 0x80, 0x68, 0, 6, 3, 0xeb, 0x70, 26];
        packed.extend([
            26, 0, 0x17, 0, 0xea, 3, 1, 0, 1, 0, 0, 1, 26, 0, 0x28, 0xe1, 26, 0,
        ]);
        packed.extend([0, 0, 0, 0, 3, 0, 4, 0]);
        let plain = compressed_font_map(&mut packed).unwrap().unwrap();
        let read = |pdu: &[u8]| {
            let data = ironrdp_pdu::mcs::decode_send_data_indication(pdu).unwrap();
            decode_share_data(data).unwrap().pdu
        };
        assert!(matches!(read(&plain), ShareDataPdu::FontMap(_)));
        assert!(matches!(
            read(&packed),
            ShareDataPdu::Compressed { pdu_type: ShareDataPduType::BitmapCacheErrorPdu, data } if data.len() == 8
        ));
        assert!(compressed_font_map(&mut packed).unwrap().is_none());
    }

    #[tokio::test]
    async fn no_password_before_trust() {
        let id = auth::identity().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let at = trust::address("127.0.0.1", port);
        let mut store = store();

        // The look offers TLS and NLA, reports the choice and sends nothing.
        for (protocol, nla) in [(TLS, false), (NLA, true)] {
            let (seen, (request, sent)) =
                tokio::join!(probe("127.0.0.1", port), serve(&listener, &id, protocol));
            let seen = seen.unwrap();
            assert_eq!((seen.nla, seen.system), (nla, false));
            assert_eq!(seen.certificate.pin, id.pin);
            assert_eq!(request[request.len() - 4..], [11, 0, 0, 0]);
            assert!(!request.windows(8).any(|w| w == b"mstshash"));
            assert_eq!(sent, 0);
        }
        // Unknown certificate: refused, for both kinds of sign-in.
        for protocol in [TLS, NLA] {
            let (error, sent) = sign_in(&listener, &id, protocol, &store).await;
            assert!(error.contains("not trusted yet"), "{error}");
            assert_eq!(sent, 0);
        }
        // Trusted with NLA, now TLS only: refused although the key is right.
        let accept = |store: &mut Store, nla| {
            let certificate = auth::Certificate {
                pin: id.pin,
                name: String::new(),
                issuer: String::new(),
                from: String::new(),
                until: String::new(),
            };
            let seen = Seen {
                certificate,
                system: false,
                nla,
            };
            let question = store.question(&at, &seen).unwrap();
            store.accept(&question).unwrap();
        };
        accept(&mut store, true);
        let (error, sent) = sign_in(&listener, &id, TLS, &store).await;
        assert!(error.contains("used NLA before"), "{error}");
        assert_eq!(sent, 0);
        // The person allowed that: now data flows.
        accept(&mut store, false);
        let (_, sent) = sign_in(&listener, &id, TLS, &store).await;
        assert!(sent > 0);
        // Another certificate, and a server without encryption.
        let other = auth::identity().unwrap();
        for protocol in [TLS, NLA] {
            let (error, sent) = sign_in(&listener, &other, protocol, &store).await;
            assert!(error.contains("has changed"), "{error}");
            assert_eq!(sent, 0);
        }
        let (error, sent) = sign_in(&listener, &id, PLAIN, &store).await;
        assert!(error.contains("does not have"), "{error}");
        assert_eq!(sent, 0);
        remove(&store);
    }
}
