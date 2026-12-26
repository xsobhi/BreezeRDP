use crate::{
    Profile, auth,
    capture::{self, Display, Source},
    game::Gate,
    input::Controller,
};
use anyhow::{Result, ensure};
use std::sync::{atomic::AtomicBool, mpsc};
use tokio::sync::Notify;
use zeroize::Zeroizing;

pub enum Status {
    Listening(SocketAddr, String),
    Connected(SocketAddr),
    Traffic(String),
    Waiting,
    Failed(String),
    Stopped,
}

#[derive(Clone, Default)]
pub struct Control {
    events: Option<mpsc::Sender<Status>>,
    stopped: Arc<AtomicBool>,
    wake: Arc<Notify>,
}

impl Control {
    pub fn reporting(events: mpsc::Sender<Status>) -> Self {
        Self {
            events: Some(events),
            ..Self::default()
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    async fn cancelled(&self) {
        if !self.stopped.load(Ordering::Acquire) {
            self.wake.notified().await;
        }
    }

    fn send(&self, status: Status) {
        if let Some(tx) = &self.events {
            let _ = tx.send(status);
        }
    }
}
use ironrdp_server::{Credentials, RdpServer, RdpServerInputHandler};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::sleep,
};

pub fn local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || (v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
        }
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local(),
    }
}

struct Meter(TcpStream, Arc<AtomicU64>);
impl AsyncRead for Meter {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
impl AsyncWrite for Meter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.1.fetch_add(n as u64, Ordering::Relaxed);
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

pub async fn connection(
    stream: TcpStream,
    identity: &auth::Identity,
    password: String,
    input: impl RdpServerInputHandler + 'static,
    // The same for game mode: whether the viewer may do more than watch.
    may_control: bool,
    display: Display,
    control: &Control,
) -> Result<()> {
    let peer = stream.peer_addr()?;
    let addr = stream.local_addr()?;
    stream.set_nodelay(true)?;
    let started = display.started.clone();
    let bytes = display.bytes.clone();
    let metrics = display.metrics.clone();
    let socket = Meter(stream, display.bytes.clone());
    let gate = (display.camera(may_control)).map(|camera| {
        Gate::after(
            addr,
            identity.cert.clone(),
            identity.private.clone(),
            camera,
        )
    });
    let server = RdpServer::builder()
        .with_addr(addr)
        .with_hybrid(identity.tls.clone(), identity.key.clone())
        .with_input_handler(input)
        .with_display_handler(display);
    let mut server = match gate {
        Some(gate) => server.with_dynamic_channel_factory(Box::new(gate)),
        None => server,
    }
    .build();
    server.set_credentials(Some(Credentials {
        username: "breeze".to_string(),
        password,
        domain: None,
    }));
    server.set_connection_local_addr(Some(addr));
    server.enable_autodetect();
    let probes = server.event_sender().clone();
    let mut session = Box::pin(server.run_connection(socket));
    tokio::select! {
        biased;
        _=control.cancelled()=>return Ok(()),
        result=&mut session=>result?,
        _=started.notified()=>{
            control.send(Status::Connected(peer));
            let mut last=std::time::Instant::now();
            let mut count=bytes.load(Ordering::Relaxed);
            loop {
                tokio::select! {
                    biased;
                    _=control.cancelled()=>{
                        use ironrdp_pdu::rdp::server_error_info::{ErrorInfo,ProtocolIndependentCode};
                        let reason=ErrorInfo::ProtocolIndependentCode(ProtocolIndependentCode::RpcInitiatedDisconnectByuser);
                        let _=probes.send(ironrdp_server::ServerEvent::Disconnect(reason));
                        let _=tokio::time::timeout(Duration::from_secs(1),&mut session).await;
                        break;
                    }
                    result=&mut session=>{result?;break;},
                    _=sleep(Duration::from_secs(1))=>{
                        let _=probes.send(ironrdp_server::ServerEvent::AutoDetectRttRequest);
                        let seconds=last.elapsed().as_secs_f64();
                        if seconds>=3. {
                            let total=bytes.load(Ordering::Relaxed);
                            let rtt=metrics.get().map(|m|m.rtt.load(Ordering::Relaxed))
                                .filter(|value|*value!=u32::MAX).map(|v|format!("{v} ms")).unwrap_or_else(||"unknown".into());
                            let traffic=format!("RTT {rtt}    {:.0} kbit/s sent",(total-count) as f64*0.008/seconds);
                            eprintln!("Viewer connected   {traffic}");
                            control.send(Status::Traffic(traffic));
                            last=std::time::Instant::now();
                            count=total;
                        }
                    }
                }
            }
        },
        _=sleep(Duration::from_secs(35))=>anyhow::bail!("Connection timed out before display activation"),
    }
    Ok(())
}

pub async fn serve(
    bind: SocketAddr,
    profile: Profile,
    password: String,
    control: bool,
    max_kbps: Option<u32>,
    lifecycle: Control,
) -> Result<()> {
    ensure!(
        local_address(bind.ip()),
        "Choose a private LAN, VPN or loopback address."
    );
    ensure!(
        password.chars().count() >= 12,
        "Use at least 12 characters."
    );
    let password = Zeroizing::new(password);
    let size = capture::dimensions(profile)?;
    let identity = auth::identity()?;
    let listener = TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    lifecycle.send(Status::Listening(addr, auth::format_pin(&identity.pin)));
    let mode = if control {
        "VIEW AND CONTROL"
    } else {
        "VIEW ONLY"
    };
    println!("BreezeRDP   {mode}   {addr}   user breeze");
    println!(
        "On the viewer, run\nbreezerdp connect {} --port {} --pin {}",
        addr.ip(),
        addr.port(),
        auth::format_pin(&identity.pin)
    );
    println!("Share the password through a private channel. Press Ctrl+C here to stop.");
    let run = async {
        loop {
            let (stream, peer) = tokio::select! {
                biased;
                _=lifecycle.cancelled()=>return Ok(()),
                incoming=listener.accept()=>incoming?,
            };
            eprintln!("Connection request from {peer}");
            let layout = crate::layout::Layout::new(size);
            let input = Controller::new(control, layout.clone())?;
            let display = Display {
                layout,
                max_kbps,
                profile,
                source: Source::Desktop,
                bytes: Arc::default(),
                metrics: Arc::default(),
                started: Arc::default(),
                refresh: Arc::default(),
            };
            // Each connection owns a fresh input device, capture receiver and framebuffer.
            // Dropping the server also releases held keys on an abrupt disconnect.
            if let Err(e) = Box::pin(connection(
                stream,
                &identity,
                password.to_string(),
                input,
                control,
                display,
                &lifecycle,
            ))
            .await
            {
                eprintln!("Connection ended: {e}");
            }
            eprintln!("Disconnected. Waiting for the next viewer.");
            lifecycle.send(Status::Waiting);
            tokio::select! { _=lifecycle.cancelled()=>return Ok(()), _=sleep(Duration::from_secs(1))=>{} }
        }
    };
    let mut run = Box::pin(run);
    if lifecycle.events.is_some() {
        return run.await;
    }
    tokio::select! {
        result=&mut run=>result,
        signal=tokio::signal::ctrl_c()=>{
            signal?;
            lifecycle.stop();
            let result=run.await;
            println!("Sharing stopped.");
            result
        }
    }
}

#[test]
fn bind_limits() {
    for addr in [
        "127.0.0.1",
        "192.168.10.3",
        "10.20.30.1",
        "100.65.1.1",
        "::1",
        "fd00::1",
    ] {
        assert!(local_address(addr.parse().unwrap()));
    }
    for addr in ["0.0.0.0", "::", "8.8.8.8", "100.128.1.1", "::ffff:8.8.8.8"] {
        assert!(!local_address(addr.parse().unwrap()));
    }
}
