//! The graphics channel and UDP against IronRDP's own server, on loopback.
use crate::{Profile, auth, client, udp, viewer};
use anyhow::{Context, Result, ensure};
use ironrdp_egfx::{
    pdu::{Avc420Region, CapabilitiesAdvertisePdu, CapabilitySet, Color, Point},
    server::GraphicsPipelineHandler,
};
use ironrdp_graphics::clearcodec::ClearCodecEncoder;
use ironrdp_pdu::geometry::ExclusiveRectangle;
use ironrdp_server::{
    CliprdrServerFactory, Credentials, DesktopSize, DisplayContext, DisplayUpdate,
    EgfxServerMessage, GfxContext, GfxServerFactory, KeyboardEvent, MouseEvent, RdpServer,
    RdpServerDisplay, RdpServerDisplayUpdates, RdpServerInputHandler, ServerEvent,
    ServerEventSender, ServerResult, SoundServerFactory,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::mpsc::UnboundedSender, time::timeout};

const W: u16 = 200;
const H: u16 = 120;
const PICTURES: u8 = 150;
/// Where the H.264 picture goes, on a computer that decodes it.
const VIDEO: (u32, u32) = (136, 0);

struct Input;
impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, _: KeyboardEvent) {}
    fn mouse(&mut self, _: MouseEvent) {}
}

struct Handler(Arc<Mutex<Option<CapabilitySet>>>, Arc<AtomicU32>);
impl GraphicsPipelineHandler for Handler {
    fn capabilities_advertise(&mut self, _: &CapabilitiesAdvertisePdu) {}
    fn on_ready(&mut self, chosen: &CapabilitySet) {
        *self.0.lock().unwrap() = Some(chosen.clone());
    }
    fn on_frame_ack(&mut self, _: u32, _: u32, _: u32) {
        self.1.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Default)]
pub struct Desktop {
    sender: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
    chosen: Arc<Mutex<Option<CapabilitySet>>>,
    /// Pictures the viewer has confirmed.
    drawn: Arc<AtomicU32>,
    /// When each picture of the measurement below was sent.
    pictures: Option<Arc<Mutex<Vec<Instant>>>>,
}
impl ServerEventSender for Desktop {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.sender.lock().unwrap() = Some(sender);
    }
}
impl GfxServerFactory for Desktop {
    fn build_gfx_handler(&self, _: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        Box::new(Handler(self.chosen.clone(), self.drawn.clone()))
    }
}

fn area(left: u16, top: u16, w: u16, h: u16) -> ExclusiveRectangle {
    ExclusiveRectangle {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

/// Blue, green, red, unused: the order on the wire.
fn picture() -> Vec<u8> {
    let pixel = |i: usize| {
        let (x, y) = (i % usize::from(W), i / usize::from(W));
        [(x * 5) as u8, (y * 3) as u8, (x * y) as u8, 255]
    };
    (0..usize::from(W) * usize::from(H))
        .flat_map(pixel)
        .collect()
}

/// What `picture` looks like after all the commands below.
fn expected() -> Vec<u8> {
    let mut p = picture();
    let row = usize::from(W) * 4;
    let mut copy = |from: (usize, usize), to: (usize, usize)| {
        for y in 0..20 {
            let a = (from.1 + y) * row + from.0 * 4;
            p.copy_within(a..a + 30 * 4, (to.1 + y) * row + to.0 * 4);
        }
    };
    copy((10, 10), (100, 50));
    copy((60, 5), (3, 90));
    for y in 70..80 {
        for pixel in p[y * row + 150 * 4..y * row + 170 * 4]
            .as_chunks_mut::<4>()
            .0
        {
            *pixel = [1, 2, 3, 255];
        }
    }
    for pixel in p.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    p
}

/// H.264 is not exact: its red and blue halves are compared loosely, the rest exactly.
pub fn arrived(image: &[u8], video: bool) -> bool {
    let (mut image, mut expected) = (image.to_vec(), expected());
    let near = |a: &[u8], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 8);
    for y in 0..if video { 64 } else { 0 } {
        let start = (y * usize::from(W) + VIDEO.0 as usize) * 4;
        let color = if y < 32 { [255, 36, 10] } else { [13, 28, 249] };
        let row = &mut image[start..start + 64 * 4];
        if !(28..36).contains(&y) && !row.as_chunks::<4>().0.iter().all(|p| near(&p[..3], color)) {
            return false;
        }
        row.fill(0);
        expected[start..start + 64 * 4].fill(0);
    }
    image == expected
}

#[derive(Clone)]
struct Updates(Desktop, DisplayContext, bool);
impl Updates {
    /// Hands over all that the graphics channel has to send.
    fn flush(&self, gfx: &mut ironrdp_egfx::server::GraphicsPipelineServer) {
        let flags = ironrdp_svc::ChannelFlags::SHOW_PROTOCOL;
        let channel = gfx.channel_id().unwrap();
        let messages =
            ironrdp_dvc::encode_dvc_messages(channel, gfx.drain_output(), flags).unwrap();
        let sender = self.0.sender.lock().unwrap().clone().unwrap();
        let _ = sender.send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
            messages,
        }));
    }

    /// Every kind of command `expected` counts on. Returns the surface.
    fn commands(&self) -> u16 {
        let mut gfx = self.1.gfx_handle.as_ref().unwrap().lock().unwrap();
        gfx.set_max_frames_in_flight(0);
        let id = gfx.create_surface(W, H).unwrap();
        assert!(gfx.map_surface_to_output(id, 0, 0));
        let text = ClearCodecEncoder::new().encode(&picture(), W, H);
        gfx.send_clearcodec_frame(id, area(0, 0, W, H), text, 1)
            .unwrap();
        let to = |x, y| vec![Point { x, y }];
        gfx.try_send_surface_to_cache(id, area(60, 5, 30, 20), 9, 77, 2)
            .unwrap();
        gfx.try_send_surface_to_surface(id, area(10, 10, 30, 20), id, to(100, 50), 3)
            .unwrap();
        gfx.try_send_cache_to_surface(9, id, to(3, 90), 4).unwrap();
        let color = Color {
            b: 1,
            g: 2,
            r: 3,
            xa: 255,
        };
        gfx.try_send_solid_fill(id, color, vec![area(150, 70, 20, 10)], 5)
            .unwrap();
        if gfx.supports_avc420() {
            let video = gfx.create_surface(64, 64).unwrap();
            assert!(gfx.map_surface_to_output(video, VIDEO.0, VIDEO.1));
            let whole = [Avc420Region::full_frame(64, 64, 20)];
            gfx.try_send_avc420_frame(video, include_bytes!("probe.h264"), &whole, 6)
                .unwrap();
        }
        self.flush(&mut gfx);
        id
    }

    /// Ten pictures of about 2.5 KB a second, each with its number in the corner.
    async fn measured(self, id: u16, sent: Arc<Mutex<Vec<Instant>>>) {
        const SIDE: u16 = 24;
        tokio::time::sleep(Duration::from_secs(5)).await;
        for number in 0..PICTURES {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let mut noise: Vec<u8> = (0..usize::from(SIDE).pow(2) * 4)
                .map(|_| rand::random())
                .collect();
            noise[..4].copy_from_slice(&[number, 200, 100, 255]);
            let block = ClearCodecEncoder::new().encode(&noise, SIDE, SIDE);
            let mut gfx = self.1.gfx_handle.as_ref().unwrap().lock().unwrap();
            gfx.send_clearcodec_frame(id, area(0, 0, SIDE, SIDE), block, 10)
                .unwrap();
            sent.lock().unwrap().push(Instant::now());
            self.flush(&mut gfx);
        }
    }
}
#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        while !self.2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            // Later than the answer about UDP, so that both ways are used.
            if self.0.chosen.lock().unwrap().is_none() {
                continue;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            let id = self.commands();
            self.2 = true;
            if let Some(sent) = self.0.pictures.clone() {
                // The server drops this future whenever something else happens.
                tokio::spawn(self.clone().measured(id, sent));
            }
        }
        std::future::pending().await
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Desktop {
    async fn size(&mut self) -> DesktopSize {
        DesktopSize {
            width: W,
            height: H,
        }
    }
    async fn updates(
        &mut self,
        ctx: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        Ok(Box::new(Updates(self.clone(), ctx, false)))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
    Tcp,
    Udp,
    /// The server offers UDP, but nothing comes back.
    Silent,
    /// The server offers UDP, and nobody asked for it.
    Unasked,
    /// UDP works at first, then nothing comes through any more.
    Cut,
}

pub fn server(
    at: SocketAddr,
    udp: SocketAddr,
    desktop: &Desktop,
    own: &auth::Identity,
    clipboard: Option<Box<dyn CliprdrServerFactory>>,
    sound: Option<Box<dyn SoundServerFactory>>,
) -> RdpServer {
    let mut server = RdpServer::builder()
        .with_addr(at)
        .with_hybrid(own.tls.clone(), own.key.clone())
        .with_input_handler(Input)
        .with_display_handler(desktop.clone())
        .with_gfx_factory(Some(Box::new(desktop.clone())))
        .with_udp_transport(udp)
        .with_cliprdr_factory(clipboard)
        .with_sound_factory(sound)
        .build();
    server.set_credentials(Some(Credentials {
        username: "breeze".into(),
        password: "secret".into(),
        domain: None,
    }));
    server.enable_autodetect();
    server
}

pub fn options(port: u16, own: &auth::Identity, udp: bool) -> client::Options {
    client::Options {
        host: "127.0.0.1".into(),
        port,
        user: "breeze".into(),
        domain: None,
        pin: Some(own.pin),
        profile: Profile::Slow,
        size: None,
        password: "secret".into(),
        udp,
        clipboard: false,
        sound: false,
        pictures: false,
    }
}

/// Passes TCP and UDP on to `to`, UDP only until `cut`.
async fn relay(listener: TcpListener, to: SocketAddr, cut: Arc<AtomicBool>) -> Result<()> {
    let front = tokio::net::UdpSocket::bind(listener.local_addr()?).await?;
    let back = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    back.connect(to).await?;
    let (mut viewer, mut one, mut two) = (to, [0; 2048], [0; 2048]);
    loop {
        tokio::select! {
            tcp = listener.accept() => {
                let (mut near, mut far) = (tcp?.0, tokio::net::TcpStream::connect(to).await?);
                tokio::spawn(async move { tokio::io::copy_bidirectional(&mut near, &mut far).await });
            }
            got = front.recv_from(&mut one) => {
                let (n, from) = got?;
                viewer = from;
                if !cut.load(Ordering::Relaxed) { back.send(&one[..n]).await?; }
            }
            got = back.recv(&mut two) => {
                let n = got?;
                if !cut.load(Ordering::Relaxed) { front.send_to(&two[..n], viewer).await?; }
            }
        }
    }
}

async fn scenario(line: Line) -> Result<()> {
    let identity = auth::identity()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let at = listener.local_addr()?;
    // The client goes to the UDP port with the number of the TCP one.
    let sink = matches!(line, Line::Silent | Line::Unasked)
        .then(|| UdpSocket::bind(at))
        .transpose()?;
    let elsewhere: SocketAddr = "127.0.0.1:0".parse()?;
    let desktop = Desktop::default();
    let udp = if sink.is_some() { elsewhere } else { at };
    let mut server = server(at, udp, &desktop, &identity, None, None);
    let cut = Arc::new(AtomicBool::new(false));
    let door = TcpListener::bind("127.0.0.1:0").await?;
    let port = if line == Line::Cut { &door } else { &listener }
        .local_addr()?
        .port();
    let options = options(port, &identity, !matches!(line, Line::Tcp | Line::Unasked));
    let passing = tokio::spawn(relay(door, at, cut.clone()));
    let serve = async {
        let (tcp, _) = listener.accept().await?;
        Ok::<(), anyhow::Error>(server.run_connection(tcp).await?)
    };
    let view = async {
        let started = Instant::now();
        let mut session = Box::pin(client::connect(options)).await?;
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "UDP held up the sign-in"
        );
        session.hold(true).await?;
        let video = client::tested_h264().is_some();
        while !arrived(session.image.data(), video) {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        ensure!(session.over_udp() == matches!(line, Line::Udp | Line::Cut));
        // Drawn, and nothing said about it until now.
        let drawn = || desktop.drawn.load(Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(100)).await;
        ensure!(drawn() == 0, "{} confirmed", drawn());
        if line == Line::Silent {
            session.hold(false).await?;
        }
        // Not for ever: Windows would end the session.
        if let Some((since, _)) = &mut session.held {
            *since -= client::BREATH;
        }
        while drawn() == 0 {
            session.watch().await?;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        session.hold(false).await?;
        if line == Line::Cut {
            cut.store(true, Ordering::Relaxed);
            let lost = loop {
                match session.read().await {
                    Ok(outputs) => {
                        session.outputs(outputs).await?;
                    }
                    Err(e) => break e,
                }
            };
            ensure!(viewer::lost_udp(session.over_udp(), &lost), "{lost:#}");
            return Ok(());
        }
        session.close().await
    };
    tokio::select! {
        result = Box::pin(serve) => result.context("The server ended first")?,
        result = timeout(Duration::from_secs(40), Box::pin(view)) => {
            result.context("The picture is not right")??;
        }
    }
    passing.abort();
    if let Some(sink) = sink {
        sink.set_nonblocking(true)?;
        let came = sink.recv_from(&mut [0; 2048]).is_ok();
        ensure!(came == (line == Line::Silent), "UDP packets: {came}");
    }
    let chosen = desktop.chosen.lock().unwrap().clone();
    let Some(CapabilitySet::V10_7 { flags }) = chosen else {
        anyhow::bail!("{chosen:?}");
    };
    // Without a decoder nothing with H.264 may be offered.
    ensure!(flags.bits() & 0x20 != 0 || client::h264().is_some());
    Ok(())
}

#[tokio::test]
async fn graphics_over_tcp() {
    Box::pin(scenario(Line::Tcp)).await.unwrap();
}

#[tokio::test]
async fn graphics_over_udp() {
    Box::pin(scenario(Line::Udp)).await.unwrap();
}

#[tokio::test]
async fn silent_udp_leaves_the_desktop_on_tcp() {
    Box::pin(scenario(Line::Silent)).await.unwrap();
}

#[tokio::test]
async fn without_the_switch_no_udp_packet_leaves() {
    Box::pin(scenario(Line::Unasked)).await.unwrap();
}

#[tokio::test]
async fn udp_that_dies_ends_the_session_as_lost() {
    Box::pin(scenario(Line::Cut)).await.unwrap();
}

/// How late pictures are on this line, over TCP and over UDP. For a line that is
/// slow or loses packets; BREEZE_PORT fixes the port that line is set up for.
#[tokio::test]
#[ignore = "a measurement"]
async fn lateness() {
    let port = std::env::var("BREEZE_PORT").map_or(0, |p| p.parse().unwrap());
    for udp in [false, true] {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let desktop = Desktop {
            pictures: Some(sent.clone()),
            ..Default::default()
        };
        let own = auth::identity().unwrap();
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_reuseaddr(true).unwrap();
        socket
            .bind(SocketAddr::from(([127, 0, 0, 1], port)))
            .unwrap();
        let listener = socket.listen(1).unwrap();
        let at = listener.local_addr().unwrap();
        let mut server = server(at, at, &desktop, &own, None, None);
        let view = async {
            let mut session = Box::pin(client::connect(options(at.port(), &own, udp))).await?;
            let (mut late, mut next) = (Vec::new(), 0);
            while next < PICTURES {
                let outputs = session.read().await?;
                session.outputs(outputs).await?;
                let [red, green, blue, _] = *session.image.data().first_chunk().unwrap();
                if (red, green) == (100, 200) && blue >= next && blue < PICTURES {
                    let sent = sent.lock().unwrap();
                    late.extend((next..=blue).map(|n| sent[usize::from(n)].elapsed().as_millis()));
                    next = blue + 1;
                }
            }
            ensure!(session.over_udp() == udp);
            Ok(late)
        };
        let serve = async {
            let (tcp, _) = listener.accept().await.unwrap();
            server.run_connection(tcp).await
        };
        let mut late: Vec<u128> = tokio::select! {
            ended = Box::pin(serve) => panic!("The server ended first: {ended:?}"),
            late = timeout(Duration::from_secs(120), Box::pin(view)) => late.unwrap().unwrap(),
        };
        late.sort_unstable();
        let at = |percent| late[(late.len() - 1) * percent / 100];
        println!(
            "udp {udp}: ms late, median {}, 95 % {}, most {}",
            at(50),
            at(95),
            at(100)
        );
    }
}

/// The UDP side of a server with the certificate of `server`, and a client that
/// accepted the certificate of `trusted` on TCP.
async fn open(server: &auth::Identity, trusted: &auth::Identity) -> bool {
    use ironrdp_pdu::rdp::{
        headers::{BasicSecurityHeader, BasicSecurityHeaderFlags},
        multitransport::{MultitransportRequestPdu, RequestedProtocol},
    };
    use ironrdp_rdpeudp_tokio::{TunnelConfig, TunnelMessage, UdpAcceptConfig, accept_udp};
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = socket.local_addr().unwrap();
    let (request_id, security_cookie) = (7, [9; 16]);
    let config = UdpAcceptConfig {
        tls_config: server.tls.config().clone(),
        tunnel_config: TunnelConfig {
            request_id,
            security_cookie,
        },
        connection_config: Default::default(),
        accept_timeout: Duration::from_secs(10),
    };
    let serving = tokio::spawn(accept_udp(socket, config));
    let request = MultitransportRequestPdu {
        security_header: BasicSecurityHeader {
            flags: BasicSecurityHeaderFlags::TRANSPORT_REQ,
        },
        request_id,
        requested_protocol: RequestedProtocol::UdpFecR,
        security_cookie,
    };
    let mut channel = udp::Channel::new();
    assert!(channel.start(request.clone(), at, trusted.leaf.clone()));
    assert!(!channel.start(request, at, trusted.leaf.clone()));
    let udp::Event::Answer(7, works) = channel.next().await else {
        panic!("No answer");
    };
    let served = serving.await.unwrap();
    assert_eq!(works, served.is_ok());
    if let Ok(mut served) = served {
        // The server measures the line: question number 5.
        let ask = TunnelMessage {
            sub_headers: vec![ironrdp_core::decode(&[6, 0, 5, 0, 1, 0]).unwrap()],
            data: vec![],
        };
        served.send_message(ask).await.unwrap();
        for wanted in [vec![], vec![1]] {
            let udp::Event::Data(data) = channel.next().await else {
                panic!("No data");
            };
            assert_eq!(data, wanted);
            if data.is_empty() {
                served.send(vec![1]).await.unwrap();
            }
        }
        channel.sender().unwrap().send(vec![2]).await.unwrap();
        let answer = served.recv_message().await.unwrap();
        assert_eq!((answer.sub_headers.len(), answer.data), (1, vec![]));
        assert_eq!(answer.sub_headers[0].data[..2], [5, 0]);
        // Exactly one answer, although two of us could.
        let after = served.recv_message().await.unwrap();
        assert_eq!((after.sub_headers.len(), after.data), (0, vec![2]));
        served.shutdown().await.unwrap();
        let ended = timeout(Duration::from_secs(20), channel.next()).await;
        assert!(matches!(ended, Ok(udp::Event::Closed(_))));
    }
    works
}

#[tokio::test]
async fn udp_takes_only_the_certificate_accepted_on_tcp() {
    let (one, other) = (auth::identity().unwrap(), auth::identity().unwrap());
    assert!(open(&one, &one).await);
    assert!(!open(&other, &one).await);
}
