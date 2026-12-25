//! The graphics channel against IronRDP's own server, on loopback.
use crate::{Profile, auth, client};
use anyhow::{Context, Result, ensure};
use ironrdp_egfx::{
    pdu::{CapabilitiesAdvertisePdu, CapabilitySet, Color, Point},
    server::GraphicsPipelineHandler,
};
use ironrdp_graphics::clearcodec::ClearCodecEncoder;
use ironrdp_pdu::geometry::ExclusiveRectangle;
use ironrdp_server::{
    Credentials, DesktopSize, DisplayContext, DisplayUpdate, EgfxServerMessage, GfxContext,
    GfxServerFactory, KeyboardEvent, MouseEvent, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, RdpServerInputHandler, ServerEvent, ServerEventSender, ServerResult,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::mpsc::UnboundedSender, time::timeout};

const W: u16 = 200;
const H: u16 = 120;

struct Input;
impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, _: KeyboardEvent) {}
    fn mouse(&mut self, _: MouseEvent) {}
}

struct Handler(Arc<Mutex<Option<CapabilitySet>>>);
impl GraphicsPipelineHandler for Handler {
    fn capabilities_advertise(&mut self, _: &CapabilitiesAdvertisePdu) {}
    fn on_ready(&mut self, chosen: &CapabilitySet) {
        *self.0.lock().unwrap() = Some(chosen.clone());
    }
}

#[derive(Clone, Default)]
struct Desktop {
    sender: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
    chosen: Arc<Mutex<Option<CapabilitySet>>>,
}
impl ServerEventSender for Desktop {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.sender.lock().unwrap() = Some(sender);
    }
}
impl GfxServerFactory for Desktop {
    fn build_gfx_handler(&self, _: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        Box::new(Handler(self.chosen.clone()))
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

struct Updates(Desktop, DisplayContext, bool);
#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        while !self.2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if self.0.chosen.lock().unwrap().is_none() {
                continue;
            }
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
            let flags = ironrdp_svc::ChannelFlags::SHOW_PROTOCOL;
            let channel = gfx.channel_id().unwrap();
            let messages =
                ironrdp_dvc::encode_dvc_messages(channel, gfx.drain_output(), flags).unwrap();
            let sender = self.0.sender.lock().unwrap().clone().unwrap();
            let _ = sender.send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
                messages,
            }));
            self.2 = true;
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

async fn scenario() -> Result<()> {
    let identity = auth::identity()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let at = listener.local_addr()?;
    let desktop = Desktop::default();
    let mut server = RdpServer::builder()
        .with_addr(at)
        .with_hybrid(identity.tls.clone(), identity.key.clone())
        .with_input_handler(Input)
        .with_display_handler(desktop.clone())
        .with_gfx_factory(Some(Box::new(desktop.clone())))
        .build();
    server.set_credentials(Some(Credentials {
        username: "breeze".into(),
        password: "secret".into(),
        domain: None,
    }));
    server.enable_autodetect();
    let options = client::Options {
        host: "127.0.0.1".into(),
        port: at.port(),
        user: "breeze".into(),
        domain: None,
        pin: Some(identity.pin),
        profile: Profile::Slow,
        password: "secret".into(),
    };
    let serve = async {
        let (tcp, _) = listener.accept().await?;
        Ok::<(), anyhow::Error>(server.run_connection(tcp).await?)
    };
    let view = async {
        let mut session = Box::pin(client::connect(options)).await?;
        let expected = expected();
        while session.image.data() != expected {
            let outputs = session.read().await?;
            session.outputs(outputs).await?;
        }
        session.close().await
    };
    tokio::select! {
        result = Box::pin(serve) => result.context("The server ended first")?,
        result = timeout(Duration::from_secs(20), Box::pin(view)) => {
            result.context("The picture is not right")??;
        }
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
    Box::pin(scenario()).await.unwrap();
}
