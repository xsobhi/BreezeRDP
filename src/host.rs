use crate::{
    Profile, auth,
    capture::{self, Display, Source},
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

/// Who may come in.
#[derive(Clone)]
pub enum SignIn {
    /// "breeze" with a password for this time only.
    Password(Zeroizing<String>),
    /// The user of this Mac.
    #[cfg(target_os = "macos")]
    Account(Arc<crate::mac::user::Guard>),
}

impl From<String> for SignIn {
    fn from(password: String) -> Self {
        Self::Password(password.into())
    }
}

#[cfg(target_os = "macos")]
impl SignIn {
    pub fn account() -> Result<Self> {
        Ok(Self::Account(Arc::new(crate::mac::user::Guard::new()?)))
    }
}

/// Clients accept the certificate once, so it has to stay the same.
#[cfg(target_os = "macos")]
fn kept(folder: &std::path::Path) -> Result<auth::Identity> {
    use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
    let (cert, key) = (folder.join("certificate.der"), folder.join("key.der"));
    if !cert.exists() || !key.exists() {
        let (c, k) = auth::certificate()?;
        fs::create_dir_all(folder)?;
        for (path, bytes) in [(&key, k), (&cert, c)] {
            let _ = fs::remove_file(path);
            let mut new = fs::OpenOptions::new();
            let mut file = new.write(true).create_new(true).mode(0o600).open(path)?;
            file.write_all(&bytes)?;
        }
    }
    auth::kept_identity(fs::read(cert)?, fs::read(key)?)
}

/// Notice a line that is gone within a minute, also when idle. Until then
/// nobody else gets in.
#[cfg(unix)]
fn watch(stream: &TcpStream) -> io::Result<()> {
    let often = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(20))
        .with_interval(Duration::from_secs(10))
        .with_retries(4);
    socket2::SockRef::from(stream).set_tcp_keepalive(&often)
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
    sign_in: SignIn,
    input: impl RdpServerInputHandler + 'static,
    display: Display,
    control: &Control,
) -> Result<()> {
    let peer = stream.peer_addr()?;
    let addr = stream.local_addr()?;
    stream.set_nodelay(true)?;
    #[cfg(unix)]
    watch(&stream)?;
    #[cfg(target_os = "macos")]
    let line = {
        use std::os::fd::AsFd;
        let account = matches!(sign_in, SignIn::Account(_));
        account.then(|| stream.as_fd().try_clone_to_owned())
    };
    let started = display.started.clone();
    let bytes = display.bytes.clone();
    let metrics = display.metrics.clone();
    let graphics = Box::new(display.graphics.clone());
    let socket = Meter(stream, display.bytes.clone());
    let server = RdpServer::builder().with_addr(addr);
    let server = match sign_in {
        SignIn::Password(_) => server.with_hybrid(identity.tls.clone(), identity.key.clone()),
        #[cfg(target_os = "macos")]
        SignIn::Account(_) => server.with_tls(identity.tls.clone()),
    };
    let mut server = server
        .with_input_handler(input)
        .with_display_handler(display)
        .with_gfx_factory(Some(graphics))
        .build();
    match sign_in {
        SignIn::Password(password) => server.set_credentials(Some(Credentials {
            username: "breeze".to_string(),
            password: password.to_string(),
            domain: None,
        })),
        #[cfg(target_os = "macos")]
        SignIn::Account(guard) => {
            let entry = crate::mac::user::Entry::new(guard, peer.ip());
            server.set_credential_validator(Some(Arc::new(entry)));
        }
    }
    server.set_connection_local_addr(Some(addr));
    server.enable_autodetect();
    let probes = server.event_sender().clone();
    let mut session = Box::pin(server.run_connection(socket));
    tokio::select! {
        biased;
        _=control.cancelled()=>return Ok(()),
        result=&mut session=>{
            // Closing with something unread would throw away the refusal before
            // the client sees it.
            #[cfg(target_os = "macos")]
            if result.is_err() && let Some(Ok(line)) = line {
                drop(session);
                let _ = tokio::time::timeout(Duration::from_millis(750), last_words(line.into())).await;
            }
            result?
        }
        _=started.notified()=>{
            #[cfg(target_os = "macos")]
            let _awake = crate::mac::Awake::new();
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

#[cfg(target_os = "macos")]
async fn last_words(line: std::net::TcpStream) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut line = TcpStream::from_std(line)?;
    line.shutdown().await?;
    while line.read(&mut [0; 4096]).await? > 0 {}
    Ok(())
}

pub async fn serve(
    bind: SocketAddr,
    profile: Profile,
    sign_in: SignIn,
    control: bool,
    max_kbps: Option<u32>,
    lifecycle: Control,
) -> Result<()> {
    ensure!(
        local_address(bind.ip()),
        "Choose a private LAN, VPN or loopback address."
    );
    match &sign_in {
        SignIn::Password(password) => ensure!(
            password.chars().count() >= 12,
            "Use at least 12 characters."
        ),
        #[cfg(target_os = "macos")]
        SignIn::Account(_) => {}
    }
    let size = capture::dimensions(profile)?;
    // macOS asks for this permission now, not when somebody is waiting.
    #[cfg(target_os = "macos")]
    if control {
        use anyhow::Context as _;
        Controller::new(true, crate::layout::Layout::new(size)).context(
            "Allow BreezeRDP under System Settings, Privacy & Security, Accessibility, and start sharing again",
        )?;
    }
    let identity = match &sign_in {
        SignIn::Password(_) => auth::identity()?,
        #[cfg(target_os = "macos")]
        SignIn::Account(_) => kept(&crate::trust::config_file("host")?)?,
    };
    let listener = TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    lifecycle.send(Status::Listening(addr, auth::format_pin(&identity.pin)));
    let mode = if control {
        "VIEW AND CONTROL"
    } else {
        "VIEW ONLY"
    };
    match &sign_in {
        SignIn::Password(_) => {
            println!("BreezeRDP   {mode}   {addr}   user breeze");
            println!(
                "On the viewer, run\nbreezerdp connect {} --port {} --pin {}",
                addr.ip(),
                addr.port(),
                auth::format_pin(&identity.pin)
            );
            println!("Share the password through a private channel. Press Ctrl+C here to stop.");
        }
        #[cfg(target_os = "macos")]
        SignIn::Account(guard) => {
            println!("BreezeRDP   {mode}   {addr}   user {}", guard.user);
            println!(
                "Sign in with that user's password on this Mac. Certificate {}",
                auth::format_pin(&identity.pin)
            );
            println!("Press Ctrl+C here to stop.");
        }
    }
    let run = async {
        loop {
            let (stream, peer) = tokio::select! {
                biased;
                _=lifecycle.cancelled()=>return Ok(()),
                incoming=listener.accept()=>match incoming {
                    Ok(visitor)=>visitor,
                    // Someone who hung up while waiting must not end the sharing.
                    Err(e)=>{
                        eprintln!("A visitor was lost: {e}");
                        sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                },
            };
            #[cfg(target_os = "macos")]
            if !crate::mac::allow::admitted(peer.ip()) {
                eprintln!("Hung up on {peer}, which is not in allowed.txt");
                continue;
            }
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
                graphics: Default::default(),
            };
            // Each connection owns a fresh input device, capture receiver and framebuffer.
            // Dropping the server also releases held keys on an abrupt disconnect.
            if let Err(e) = Box::pin(connection(
                stream,
                &identity,
                sign_in.clone(),
                input,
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
