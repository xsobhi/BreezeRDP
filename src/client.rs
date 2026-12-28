use crate::{
    Profile, auth,
    clipboard::Clipboard,
    late::Late,
    link::known,
    meter::Line,
    monitors::{self, Want},
    paint::{Inlet, Painted, Painter},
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
use ironrdp_graphics::pointer::DecodedPointer;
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
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, time::timeout};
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
    /// Play the computer's sound here.
    pub sound: bool,
    /// Keep the server's picture cache on this computer for the next session.
    pub pictures: bool,
    /// The phone's folder for it; None: the user's own, as the viewer has it.
    pub pictures_in: Option<std::path::PathBuf>,
    /// Fewer pictures and effects.
    pub saver: bool,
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

/// The start window asks for the password again after this one.
pub const WRONG: &str = "Wrong user name or password.";

fn first_size(profile: Profile, window: Option<(usize, usize)>) -> conn::DesktopSize {
    #[cfg(windows)]
    let window = window.or_else(crate::native::work_area);
    if let Some((width, height)) =
        window.and_then(|area| crate::profile::requested_size(area, profile))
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

/// H.264 is offered only with the decoder that Windows, macOS or the phone brings
/// along. Without one the server uses its other codecs, which IronRDP decodes itself.
pub fn h264() -> Option<Box<dyn H264Decoder>> {
    #[cfg(all(test, target_os = "macos"))]
    if std::env::var_os("BREEZERDP_NO_PICTURES").is_some() {
        return Some(Box::new(crate::mac::tests::Blind));
    }
    #[cfg(windows)]
    {
        use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
        // The graphics channel takes the planes, so the matrix is not used.
        match MediaFoundationH264Decoder::new(YuvMatrix::Bt709Full) {
            Ok(decoder) => return Some(Box::new(decoder)),
            Err(e) => eprintln!("No H.264: {e}"),
        }
    }
    #[cfg(all(target_os = "android", not(test)))]
    if let Some(decoder) = crate::mediacodec::Decoder::new() {
        return Some(Box::new(decoder));
    }
    #[cfg(target_os = "macos")]
    return Some(Box::new(crate::mac::decode::Decoder::new()));
    #[cfg(not(target_os = "macos"))]
    None
}

/// The decoder shows HEVC too, for a host of BreezeRDP.
fn hevc() -> bool {
    #[cfg(target_os = "macos")]
    return crate::mac::decode::hevc();
    // Only with a chip for it, and after the same test as H.264, once.
    #[cfg(all(target_os = "android", not(test)))]
    {
        use crate::mediacodec::Video;
        static WORKS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        return *WORKS
            .get_or_init(|| chip_shows(Video::Hevc, include_bytes!("probe.hevc").to_vec()));
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "android", not(test)))))]
    false
}

/// And AV1: only the phone, so far.
fn av1() -> bool {
    #[cfg(all(target_os = "android", not(test)))]
    {
        use crate::mediacodec::{AV1_MARK, Video};
        static WORKS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        return *WORKS.get_or_init(|| {
            let marked = [&AV1_MARK[..], include_bytes!("probe.av1")].concat();
            chip_shows(Video::Av1, marked)
        });
    }
    #[cfg(not(all(target_os = "android", not(test))))]
    false
}

#[cfg(all(target_os = "android", not(test)))]
fn chip_shows(video: crate::mediacodec::Video, picture: Vec<u8>) -> bool {
    crate::mediacodec::hardware(video) && h264().is_some_and(|d| red_above_blue(d, &picture))
}

/// The decoder, once it has turned a small known picture (64x64, red above blue)
/// into the right colors. Some Windows editions have none, or one that only starts.
pub fn tested_h264() -> Option<Box<dyn H264Decoder>> {
    red_above_blue(h264()?, include_bytes!("probe.h264")).then(h264)?
}

fn red_above_blue(mut decoder: Box<dyn H264Decoder>, stream: &[u8]) -> bool {
    let Ok(picture) = decoder.decode(stream) else {
        return false;
    };
    let (Some(red), Some(blue)) = (picture.data().get(..4), picture.data().last_chunk::<4>())
    else {
        return false;
    };
    red[0] > 200 && red[2] < 60 && blue[0] < 60 && blue[2] > 200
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

/// The data saver confirms pictures no faster than this, so that no more come.
const SAVER_PACE: Duration = Duration::from_millis(100);

fn channels(
    decoder: Option<Box<dyn H264Decoder>>,
    pictures: Option<Pictures>,
    pace: Duration,
) -> (ironrdp_dvc::DrdynvcClient, Painter) {
    let avc = decoder.is_some();
    let graphics = GraphicsPipelineClient::new(Box::new(Graphics { avc }), decoder)
        .with_h264_decoder_factory(Box::new(h264));
    let graphics = match pictures {
        Some(pictures) => graphics.with_persistent_cache(Box::new(pictures)),
        None => graphics,
    };
    let display = ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new()));
    let (painter, inlet): (_, Inlet) = Painter::new(graphics, pace);
    let channels = ironrdp_dvc::DrdynvcClient::new()
        .with_dynamic_channel(display)
        .with_dynamic_channel(inlet.with_hevc(avc && hevc()).with_av1(avc && av1()));
    (channels, painter)
}

#[allow(deprecated)]
fn config(opts: Options) -> Result<conn::Config> {
    let quality = if opts.saver {
        Profile::Slow
    } else {
        opts.profile
    };
    let (connection_type, performance_flags) = experience(quality);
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
        // The phone's sound needs it; the viewers are as before.
        enable_audio_playback: cfg!(target_os = "android") && opts.sound,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: (opts.sound && sound::HERE).then_some(conn::AudioPlaybackMode::Client),
        performance_flags,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: Some(CompressionType::Rdp61),
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: opts.udp.then_some(
            MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR
                | MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP,
        ),
        support_dyn_vc_gfx_protocol: true,
        rdp_version: RdpVersion::V5_PLUS,
    })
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
pub struct SocketOpen(String);
impl std::fmt::Display for SocketOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The computer showed another certificate than the trusted one, or signs in
/// more weakly than before. Nothing was sent; a person has to look.
#[derive(Debug)]
pub struct Untrusted(&'static str);
impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// The line dropped, as opposed to the computer or the sign-in saying no.
pub fn interrupted(error: &anyhow::Error) -> bool {
    use std::io::{Error, ErrorKind::*};
    error.downcast_ref::<Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            UnexpectedEof
                | ConnectionAborted
                | ConnectionReset
                | BrokenPipe
                | TimedOut
                | NotConnected
        )
        // Between two networks, as when a phone leaves Wi-Fi.
        || cfg!(target_os = "android")
            && matches!(
                e.kind(),
                NetworkDown | NetworkUnreachable | HostUnreachable | AddrNotAvailable
            )
    })
}

/// UDP died under the desktop. Either end can notice first, and a server that
/// does closes TCP as well.
pub fn lost_udp(over_udp: bool, error: &anyhow::Error) -> bool {
    error.is::<crate::udp::Lost>() || over_udp && interrupted(error)
}

/// How the computer wants its pointer to look.
#[derive(Clone, Debug, Default)]
pub enum Cursor {
    /// The arrow of this side.
    #[default]
    Arrow,
    Hidden,
    /// RGBA, not premultiplied, top row first.
    Shape(Arc<DecodedPointer>),
}

pub struct Session {
    /// Changed, and not taken yet.
    cursor: Option<Cursor>,
    activation: conn::connection_activation::ConnectionActivationFactory,
    refresh: bool,
    suppress: bool,
    socket: TokioFramed<TlsStream<Line>>,
    stage: ActiveStage,
    early: VecDeque<(Action, Vec<u8>)>,
    udp: udp::Channel,
    /// Answers on their way out over UDP.
    replies: Vec<TunnelMessage>,
    silence: Silence,
    input: Database,
    late: Late,
    pub image: DecodedImage,
    painter: Painter,
    /// The next picture is the first of a new desktop.
    anew: bool,
    clipboard: Option<Clipboard>,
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
    let error = anyhow::Error::new(error);
    // What a host does with an address that is not on its list.
    let hung_up = error.chain().any(|e| {
        use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, UnexpectedEof};
        e.downcast_ref::<std::io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                ConnectionAborted | ConnectionReset | UnexpectedEof
            )
        })
    });
    let words = match error.downcast_ref::<ConnectorError>().map(|e| e.kind()) {
        Some(ConnectorErrorKind::Negotiation(_) | ConnectorErrorKind::Reason(_)) => {
            "The computer asks for a kind of sign-in that BreezeRDP does not have. It must allow NLA or TLS."
        }
        _ if hung_up => {
            "The computer hung up at once. It may not let in the place you connect from, or the port is wrong."
        }
        _ => "The computer answered, but not like a Remote Desktop server. Is the port right?",
    };
    error.context(words)
}

fn logon_error(error: ConnectorError, nla: bool) -> anyhow::Error {
    let words = match error.kind() {
        // NTSTATUS values from the server, MS-ERREF 2.3.1.
        ConnectorErrorKind::Credssp(e) => match e.nstatus.as_ref().map(|s| s.0) {
            Some(0xC000_006D | 0xC000_006A | 0xC000_0064 | 0x8009_030C) => WRONG,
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
        // Without NLA a server says no in many ways, often just by leaving.
        _ => {
            "The computer ended the connection while the desktop was starting. Check the user name and password."
        }
    };
    anyhow::Error::new(error).context(words)
}

/// TCP and the open part of the negotiation. Returns before TLS, and before
/// anything but the user name was sent.
async fn negotiate(
    options: Options,
    channels: impl Future<Output = Result<ironrdp_dvc::DrdynvcClient>>,
    clipboard: Option<ironrdp_cliprdr::CliprdrClient>,
) -> Result<(Line, ClientConnector, rdp::ShouldUpgrade, bool)> {
    let tcp = if known::is(&options.host) {
        known::open(&options.host).await.map_err(|e| {
            if known::refused(&e) {
                return e;
            }
            let words = SocketOpen(e.to_string());
            e.context(words)
        })?
    } else {
        let open = TcpStream::connect((options.host.clone(), options.port));
        timeout(Duration::from_secs(12), open)
            .await
            .map_err(anyhow::Error::from)
            .and_then(|opened| opened.map_err(anyhow::Error::from))
            .context(SocketOpen("Could not reach the computer. Check the address and port. If it is on a private network, is your VPN connected?".into()))?
    };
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
    let mut socket = TokioFramed::new(Line(tcp));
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
    tls: &TlsStream<Line>,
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
            pictures_in: None,
            saver: false,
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
    socket: &mut TokioFramed<TlsStream<Line>>,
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
            let peer = socket.get_inner().0.get_ref().0.0.peer_addr();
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
    let pace = if options.saver {
        SAVER_PACE
    } else {
        Duration::ZERO
    };
    let entry = options.pictures.then(|| options.entry());
    let folder = options.pictures_in.as_deref();
    let pictures = entry.and_then(|entry| pictures::open(&entry, folder).ok());
    let mut painter = None;
    let channels = async {
        let (channels, drawing) = channels(decoder.await?, pictures, pace);
        painter = Some(drawing);
        Ok(if sound {
            sound::dynamic(channels)
        } else {
            channels
        })
    };
    let (tcp, mut machine, start, nla) = negotiate(options, channels, remote).await?;
    if !nla && known.is_some_and(|k| k.nla) {
        bail!(Untrusted(
            "This computer used NLA before and does not offer it now. The password was not sent. Connect again and decide in the question that appears."
        ));
    }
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
                _ => return anyhow::Error::new(e).context(NO_TLS),
            };
            anyhow::Error::new(e).context(Untrusted(words))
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
        enable_server_pointer: true,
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
        cursor: None,
        activation: result.activation_factory,
        refresh: result.refresh_rect_support,
        suppress: result.suppress_output_support,
        socket,
        stage,
        early: VecDeque::new(),
        udp,
        replies: Vec::new(),
        silence: Silence::new(Instant::now()),
        image,
        painter: painter.context("no graphics")?,
        anew: false,
        input: Database::new(),
        late: Late::default(),
        clipboard,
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
        let room = self.painter.room();
        let (kind, payload) = match self.early.pop_front() {
            Some(early) => early,
            None => tokio::select! {
                painted = self.painter.next(&mut self.image) => return self.painted(painted),
                next = self.socket.read_pdu(), if room => {
                    let (kind, payload) = next.context("The connection to the computer was lost.")?;
                    (kind, payload.into())
                }
                event = self.udp.next(), if room => return self.side_channel(event),
            },
        };
        Ok(self
            .stage
            .process(&mut self.image, kind, &payload, self.socket.last_read_at())?)
    }

    fn painted(&mut self, painted: Result<Painted>) -> Result<Vec<ActiveStageOutput>> {
        let Painted { drawn, answers } = match painted {
            Err(e) if self.over_udp() => return Err(udp::Lost(format!("{e:#}")).into()),
            painted => painted?,
        };
        let mut outputs = Vec::new();
        if self
            .stage
            .dvc_tunnel_for_channel(answers.channel_id())
            .is_some()
        {
            for message in answers.into_messages() {
                self.replies.push(message.encode_unframed_pdu()?.into());
            }
        } else if !answers.messages().is_empty() {
            let packet = self.stage.encode_dvc_messages(answers.into_messages())?;
            outputs.push(ActiveStageOutput::ResponseFrame(packet));
        }
        self.anew |= drawn.as_ref().is_some_and(|drawn| drawn.reset);
        if let Some(mut area) = drawn.and_then(|drawn| drawn.region) {
            if std::mem::take(&mut self.anew) {
                (area.left, area.top) = (0, 0);
                (area.right, area.bottom) = (self.image.width() - 1, self.image.height() - 1);
            }
            outputs.push(ActiveStageOutput::GraphicsUpdate(area));
        }
        Ok(outputs)
    }

    /// Decode and draw what has already come.
    async fn finish_painting(&mut self) -> Result<Vec<ActiveStageOutput>> {
        let mut outputs = Vec::new();
        while !self.painter.done() {
            let painted = self.painter.next(&mut self.image).await;
            outputs.append(&mut self.painted(painted)?);
        }
        Ok(outputs)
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
        if self.replies.is_empty() {
            return Ok(());
        }
        let sender = self.udp.sender();
        let sender = sender.ok_or_else(|| udp::Lost("closed".into()))?;
        for message in self.replies.drain(..) {
            let sent = sender.send_message(message).await;
            sent.map_err(|e| udp::Lost(format!("send: {e}")))?;
        }
        Ok(())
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
                    let clipboard = self.clipboard.as_mut();
                    if !clipboard.is_some_and(|c| c.queue().takes(&data)) {
                        self.socket.write_all(&data).await?;
                    }
                }
                ActiveStageOutput::GraphicsUpdate(_) => changed = true,
                ActiveStageOutput::PointerDefault => self.cursor = Some(Cursor::Arrow),
                ActiveStageOutput::PointerHidden => self.cursor = Some(Cursor::Hidden),
                ActiveStageOutput::PointerBitmap(shape) => {
                    self.cursor = Some(Cursor::Shape(shape));
                }
                ActiveStageOutput::Terminate(reason) => {
                    bail!("Server closed the session ({reason:?})")
                }
                ActiveStageOutput::DeactivateAll => {
                    // What came before belongs to the old desktop.
                    for output in self.finish_painting().await? {
                        if let ActiveStageOutput::ResponseFrame(data) = output {
                            self.socket.write_all(&data).await?;
                        }
                    }
                    self.send_replies().await?;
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

    /// The pointer's new look, if it changed since the last call.
    pub fn cursor(&mut self) -> Option<Cursor> {
        self.cursor.take()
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

    /// Call it often. Fails when UDP carries the desktop and went silent.
    pub async fn watch(&mut self) -> Result<()> {
        if !self.over_udp() || !self.refresh {
            return Ok(());
        }
        let tcp = &self.socket.get_inner().0.get_ref().0.0;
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

    /// TCP's round trip in milliseconds, if the system tells.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn round_trip(&self) -> Option<u32> {
        silence::round_trip(&self.socket.get_inner().0.get_ref().0.0)
    }

    /// Stop the computer's pictures while nobody looks, or ask for them again,
    /// all of them. Nothing where the computer does not offer that.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub async fn show_picture(&mut self, yes: bool) -> Result<()> {
        if !self.suppress {
            return Ok(());
        }
        let size = (self.image.width(), self.image.height());
        let packet = self.stage.encode_suppress_output(yes.then_some(size))?;
        // What was asked about UDP before has no answer to wait for.
        self.silence.rest(Instant::now());
        Ok(self.socket.write_all(&packet).await?)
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

    /// Parts of a large paste or of a file still wait to be written.
    pub fn clipboard_waits(&mut self) -> bool {
        self.clipboard
            .as_mut()
            .is_some_and(|c| c.queue().part().is_some())
    }

    /// The phone's way: a size enlarged by `scale` percent, for servers that
    /// enlarge their desktop themselves. False: too early, try again.
    pub async fn resize_scaled(&mut self, width: u32, height: u32, scale: u32) -> Result<bool> {
        let Some(batch) = self.stage.prepare_resize(width, height, Some(scale), None) else {
            return Ok(false);
        };
        self.send_channel(batch?).await?;
        self.late.take();
        Ok(true)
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

    /// Write the picture cache to the disk, if it is to be kept. Nothing can
    /// be drawn after that.
    pub async fn keep_pictures(&mut self) {
        self.painter.forget();
        let channels = self
            .stage
            .get_svc_processor_mut::<ironrdp_dvc::DrdynvcClient>();
        if let Some(channels) = channels
            && let Some(id) = channels
                .get_dvc::<Inlet>()
                .map(|graphics| graphics.channel_id())
        {
            channels.close_channel(id);
            let _ = self.finish_painting().await;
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
            pictures_in: None,
            saver: false,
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

    #[tokio::test]
    async fn a_host_that_hangs_up_at_once_is_told_from_a_wrong_port() {
        for (answer, words) in [
            (&b""[..], "hung up at once"),
            (b"SSH-2.0-x\r\n\r\n", "not like"),
        ] {
            let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = door.local_addr().unwrap().port();
            let host = async {
                let mut visitor = door.accept().await.unwrap().0;
                tokio::io::AsyncWriteExt::write_all(&mut visitor, answer)
                    .await
                    .unwrap();
                // Read what came, or the system throws the answer away.
                let _ = tokio::io::AsyncReadExt::read(&mut visitor, &mut [0; 512]).await;
            };
            let (seen, ()) = tokio::join!(probe("127.0.0.1", port), host);
            let error = seen.err().unwrap().to_string();
            assert!(error.contains(words), "{error}");
        }
    }

    #[test]
    fn retry_only_on_transport_loss() {
        assert!(interrupted(
            &std::io::Error::from(std::io::ErrorKind::ConnectionReset).into()
        ));
        assert!(!interrupted(&anyhow::anyhow!("Server closed the session")));
        assert!(!interrupted(
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()
        ));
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
