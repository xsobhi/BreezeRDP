use crate::{Profile, auth};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_connector::{self as conn, ClientConnector, Credentials};
use ironrdp_input::{Database, Operation};
use ironrdp_pdu::{
    gcc::{ConnectionType, KeyboardType, RdpVersion},
    rdp::{
        capability_sets::{MajorPlatformType, RailSupportLevel, client_codecs_capabilities},
        client_info::{CompressionType, PerformanceFlags, TimezoneInfo},
    },
};
use ironrdp_server::PixelFormat;
use ironrdp_session::{
    ActiveStage, ActiveStageBuilder, ActiveStageOutput, DrawingOrdersConfig, image::DecodedImage,
};
use ironrdp_tokio::{self as rdp, FramedWrite, TokioFramed, reqwest::ReqwestNetworkClient};
use std::time::Duration;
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
    pub password: String,
}

#[allow(deprecated)]
fn config(opts: Options) -> Result<conn::Config> {
    let width = opts.profile.width().min(1920) as u16;
    let flags = PerformanceFlags::DISABLE_FULLWINDOWDRAG
        | PerformanceFlags::DISABLE_MENUANIMATIONS
        | PerformanceFlags::DISABLE_WALLPAPER
        | PerformanceFlags::DISABLE_CURSOR_SHADOW;
    let codecs = client_codecs_capabilities(&[]).map_err(anyhow::Error::msg)?;
    Ok(conn::Config {
        desktop_size: conn::DesktopSize {
            width,
            height: width * 9 / 16,
        },
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls: false,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: opts.user,
            password: opts.password,
        },
        domain: opts.domain,
        client_build: 0,
        client_name: "BreezeRDP".into(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type: ConnectionType::Autodetect,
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
        autologon: false,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        performance_flags: flags,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: Some(CompressionType::Rdp61),
        enable_server_pointer: false,
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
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
pub struct SocketOpen;
impl std::fmt::Display for SocketOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not reach the computer. Check the address and port.")
    }
}

pub struct Session {
    activation: conn::connection_activation::ConnectionActivationFactory,
    refresh: bool,
    suppress: bool,
    socket: TokioFramed<TlsStream<TcpStream>>,
    stage: ActiveStage,
    input: Database,
    pub image: DecodedImage,
}

pub async fn connect(options: Options) -> Result<Session> {
    timeout(Duration::from_secs(30), Box::pin(handshake(options)))
        .await
        .context("RDP handshake timed out")?
}

async fn handshake(options: Options) -> Result<Session> {
    let name = options.host.clone();
    let tls = auth::connector(options.pin)?;
    let tcp = TcpStream::connect((name.as_str(), options.port))
        .await
        .context(SocketOpen)?;
    tcp.set_nodelay(true)?;
    let display = ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new()));
    let channels = ironrdp_dvc::DrdynvcClient::new().with_dynamic_channel(display);
    let mut machine =
        ClientConnector::new(config(options)?, tcp.local_addr()?).with_static_channel(channels);
    let mut socket = TokioFramed::new(tcp);
    let start = rdp::connect_begin(&mut socket, &mut machine)
        .await
        .context("RDP negotiation")?;
    let (tcp, tail) = socket.into_inner();
    ensure!(tail.is_empty(), "Unexpected bytes at TLS upgrade");
    let tls = tls
        .connect(ServerName::try_from(name.clone())?, tcp)
        .await
        .context("TLS verification")?;
    let cert = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|cs| cs.first())
        .context("Missing server certificate")?;
    let key = auth::public_key(cert)?;
    let mut socket = TokioFramed::new(tls);
    let upgraded = rdp::mark_as_upgraded(start, &mut machine);
    let result = rdp::connect_finalize(
        upgraded,
        machine,
        &mut socket,
        &mut ReqwestNetworkClient::new(),
        name.into(),
        key,
        None,
    )
    .await
    .and_then(conn::ConnectionOutcome::into_connected)
    .context("RDP logon")?;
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
    Ok(Session {
        activation: result.activation_factory,
        refresh: result.refresh_rect_support,
        suppress: result.suppress_output_support,
        socket,
        stage,
        image,
        input: Database::new(),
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
                    self.image = framebuffer(desktop_size)?;
                    self.refresh = refresh_rect_support;
                    self.suppress = suppress_output_support;
                    return Ok(());
                }
                ConnectionActivationState::Redirected { .. } => {
                    bail!("Automatic server redirection is disabled")
                }
                _ => {
                    rdp::single_sequence_step(&mut self.socket, &mut sequence, &mut scratch).await?
                }
            }
        }
    }

    // Only the framed read may be cancelled by the viewer's event loop.
    pub async fn read(&mut self) -> Result<Vec<ActiveStageOutput>> {
        let (kind, payload) = self.socket.read_pdu().await?;
        Ok(self
            .stage
            .process(&mut self.image, kind, &payload, self.socket.last_read_at())?)
    }

    pub async fn outputs(&mut self, outputs: Vec<ActiveStageOutput>) -> Result<bool> {
        let mut changed = false;
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(data) => self.socket.write_all(&data).await?,
                ActiveStageOutput::GraphicsUpdate(_) => changed = true,
                ActiveStageOutput::Terminate(reason) => {
                    bail!("Server closed the session ({reason:?})")
                }
                ActiveStageOutput::DeactivateAll => {
                    timeout(Duration::from_secs(30), self.reactivate())
                        .await
                        .context("Desktop reactivation timed out")??;
                    changed = true;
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
        let outputs = self
            .stage
            .process_fastpath_input(&mut self.image, &events)?;
        self.outputs(outputs).await?;
        Ok(())
    }

    pub async fn resize(&mut self, width: u32, height: u32) -> Result<bool> {
        let Some(packet) = self.stage.encode_resize(width, height, None, None) else {
            return Ok(false);
        };
        self.socket.write_all(&packet?).await?;
        Ok(true)
    }

    pub async fn close(&mut self) -> Result<()> {
        self.send(None).await?;
        let outputs = self.stage.graceful_shutdown()?;
        self.outputs(outputs).await?;
        Ok(())
    }
}
