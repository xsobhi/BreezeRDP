use crate::{
    Profile, auth,
    capture::{self, Display, Source},
    input::Controller,
};
use anyhow::{Result, ensure};
use std::sync::mpsc;
use tokio::sync::{Notify, watch as news};
use zeroize::Zeroizing;

pub enum Status {
    /// With the SHA-256 and the SHA-1 of the certificate.
    Listening(SocketAddr, String, String),
    /// Where the router leads here from outside, or why it does not.
    #[cfg(target_os = "macos")]
    Outside(Result<SocketAddr, String>),
    Connected(SocketAddr),
    Traffic(String),
    Waiting,
    Failed(String),
    Stopped,
}

#[derive(Clone, Default)]
pub struct Control {
    events: Option<mpsc::Sender<Status>>,
    stopped: Arc<news::Sender<bool>>,
}

impl Control {
    pub fn reporting(events: mpsc::Sender<Status>) -> Self {
        Self {
            events: Some(events),
            ..Self::default()
        }
    }

    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    async fn cancelled(&self) {
        // It ends only together with its sender, which is here.
        let _ = self.stopped.subscribe().wait_for(|stopped| *stopped).await;
    }

    fn send(&self, status: Status) {
        if let Some(tx) = &self.events {
            let _ = tx.send(status);
        }
    }
}
use ironrdp_server::{
    ConnectionHandler, ConnectionInfo, Credentials, RdpServer, RdpServerInputHandler,
};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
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
    /// With NLA, Remote Desktop asks for the password before it connects.
    pub fn account(nla: bool) -> Result<Self> {
        Ok(Self::Account(Arc::new(crate::mac::user::Guard::new(nla)?)))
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

/// Remembers how large the client's screen is.
struct Greeter(crate::layout::Layout);

impl ConnectionHandler for Greeter {
    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        let size = info.client_desktop_size;
        self.0.greet(size.width, size.height);
    }
}

pub async fn connection(
    stream: TcpStream,
    identity: &auth::Identity,
    sign_in: SignIn,
    input: impl RdpServerInputHandler + 'static,
    display: Display,
    control: &Control,
    #[cfg(target_os = "macos")] udp: bool,
) -> Result<()> {
    let peer = stream.peer_addr()?;
    let addr = stream.local_addr()?;
    // Told when this connection has to make room for another one.
    let cut = Arc::new(Notify::new());
    #[cfg(target_os = "macos")]
    let mut _here = None;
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
    let greeter = Greeter(display.layout.clone());
    let socket = Meter(stream, display.bytes.clone());
    let server = RdpServer::builder().with_addr(addr);
    #[cfg(target_os = "macos")]
    let first = match &sign_in {
        SignIn::Account(guard) => guard
            .offer(peer.ip(), addr.ip())
            .map(|known| (guard.clone(), known)),
        SignIn::Password(_) => None,
    };
    let server = match sign_in {
        #[cfg(target_os = "macos")]
        SignIn::Account(_) if first.is_some() => {
            server.with_hybrid(identity.tls.clone(), identity.key.clone())
        }
        SignIn::Password(_) => server.with_hybrid(identity.tls.clone(), identity.key.clone()),
        #[cfg(target_os = "macos")]
        SignIn::Account(_) => server.with_tls(identity.tls.clone()),
    };
    let server = server
        .with_input_handler(input)
        .with_display_handler(display)
        .with_gfx_factory(Some(graphics))
        .with_connection_handler(Some(Box::new(greeter)));
    // Bound after the sign-in. If that fails, everything stays on TCP.
    #[cfg(target_os = "macos")]
    let server = if udp {
        server.with_udp_transport(addr)
    } else {
        server
    };
    let mut server = server.build();
    match sign_in {
        SignIn::Password(password) => server.set_credentials(Some(Credentials {
            username: "breeze".to_string(),
            password: password.to_string(),
            domain: None,
        })),
        #[cfg(target_os = "macos")]
        SignIn::Account(guard) => {
            let (entry, here) = crate::mac::user::Entry::new(guard, peer.ip(), &cut);
            _here = Some(here);
            server.set_credential_validator(Some(Arc::new(entry)));
        }
    }
    #[cfg(target_os = "macos")]
    let first = first.map(|(guard, known)| {
        server.set_credential_list(known);
        guard
    });
    server.set_connection_local_addr(Some(addr));
    server.enable_autodetect();
    let probes = server.event_sender().clone();
    let mut session = Box::pin(server.run_connection(socket));
    tokio::select! {
        biased;
        _=control.cancelled()=>return Ok(()),
        _=cut.notified()=>anyhow::bail!("Its place was needed"),
        result=&mut session=>{
            #[cfg(target_os = "macos")]
            if let (Err(e), Some(guard)) = (&result, first) && refused(e) {
                guard.refused(peer.ip());
            }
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
            control.send(Status::Connected(peer));
            let _shown = Shown(control);
            let mut last=std::time::Instant::now();
            let mut count=bytes.load(Ordering::Relaxed);
            loop {
                use ironrdp_pdu::rdp::server_error_info::{ErrorInfo,ProtocolIndependentCode as Why};
                let why=tokio::select! {
                    biased;
                    _=control.cancelled()=>Why::RpcInitiatedDisconnectByuser,
                    _=cut.notified()=>Why::DisconnectedByOtherconnection,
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
                        continue;
                    }
                };
                let _=probes.send(ironrdp_server::ServerEvent::Disconnect(ErrorInfo::ProtocolIndependentCode(why)));
                let _=tokio::time::timeout(Duration::from_secs(1),&mut session).await;
                break;
            }
        },
        _=sleep(Duration::from_secs(35))=>anyhow::bail!("Connection timed out before display activation"),
    }
    Ok(())
}

/// Tells when nobody watches any more.
struct Shown<'a>(&'a Control);

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        self.0.send(Status::Waiting);
    }
}

#[cfg(target_os = "macos")]
async fn last_words(line: std::net::TcpStream) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut line = TcpStream::from_std(line)?;
    line.shutdown().await?;
    while line.read(&mut [0; 4096]).await? > 0 {}
    Ok(())
}

/// NLA said no to a name or a password. Somebody who only looked and left, as
/// Remote Desktop does before it asks, is something else.
#[cfg(target_os = "macos")]
fn refused(error: &(dyn std::error::Error + 'static)) -> bool {
    use ironrdp_connector::{
        ConnectorError, ConnectorErrorKind,
        sspi::{Error, ErrorKind},
    };
    let no = |e: &Error| {
        use ErrorKind::{LogonDenied, MessageAltered, NoCredentials};
        matches!(e.error_type, LogonDenied | MessageAltered | NoCredentials)
    };
    std::iter::successors(Some(error), |e| e.source()).any(|e| {
        let connector = e.downcast_ref::<ConnectorError>().map(|e| e.kind());
        matches!(connector, Some(ConnectorErrorKind::Credssp(e)) if no(e))
            || e.downcast_ref::<Error>().is_some_and(no)
    })
}

/// What somebody who signs in gets.
#[derive(Clone, Copy)]
pub struct Offer {
    pub profile: Profile,
    /// Mouse and keyboard as well.
    pub control: bool,
    pub max_kbps: Option<u32>,
    /// The router leads here from this port of its own.
    #[cfg(target_os = "macos")]
    pub outside: Option<u16>,
    /// A screen of our own, larger by this many percent.
    #[cfg(target_os = "macos")]
    pub scale: Option<u16>,
    /// UDP on the same port as well, for lines that lose packets.
    #[cfg(target_os = "macos")]
    pub udp: bool,
}

impl Offer {
    // Each connection owns a fresh input device, capture receiver and framebuffer.
    // Dropping the server also releases held keys on an abrupt disconnect.
    async fn show(
        self,
        stream: TcpStream,
        identity: &auth::Identity,
        sign_in: SignIn,
        source: Source,
        lifecycle: &Control,
    ) -> Result<()> {
        // The screen may have gone to sleep since the last visitor.
        #[cfg(target_os = "macos")]
        let _awake = match &source {
            Source::Desktop => Some(crate::mac::woken(|| capture::dimensions(self.profile)).await?),
            #[cfg(test)]
            Source::Test(..) => None,
        };
        let size = match &source {
            #[cfg(test)]
            Source::Test(_, (width, height)) => ironrdp_server::DesktopSize {
                width: *width,
                height: *height,
            },
            _ => capture::dimensions(self.profile)?,
        };
        let layout = match &source {
            #[cfg(target_os = "macos")]
            Source::Desktop if self.profile == Profile::Balanced => {
                let full = capture::dimensions(Profile::Native)?;
                crate::layout::Layout::growing(size, full)
            }
            _ => crate::layout::Layout::new(size),
        };
        let input = Controller::new(self.control, layout.clone())?;
        let display = Display {
            layout,
            max_kbps: self.max_kbps,
            profile: self.profile,
            source,
            bytes: Arc::default(),
            metrics: Arc::default(),
            started: Arc::default(),
            refresh: Arc::default(),
            graphics: Default::default(),
        };
        Box::pin(connection(
            stream,
            identity,
            sign_in,
            input,
            display,
            lifecycle,
            #[cfg(target_os = "macos")]
            self.udp,
        ))
        .await
    }
}

/// None when sharing stops.
async fn accept(listener: &TcpListener, lifecycle: &Control) -> Option<(TcpStream, SocketAddr)> {
    loop {
        let incoming = tokio::select! {
            biased;
            _ = lifecycle.cancelled() => return None,
            incoming = listener.accept() => incoming,
        };
        match incoming {
            Ok((stream, peer)) => {
                #[cfg(target_os = "macos")]
                if !crate::mac::allow::admitted(peer.ip()) {
                    eprintln!("Hung up on {peer}, which is not in allowed.txt");
                    continue;
                }
                return Some((stream, peer));
            }
            // It was gone before its turn, or there are too many files open.
            Err(e) => {
                eprintln!("A connection failed: {e}");
                sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Everybody signs in on their own, so nobody waits for somebody who does not.
/// Whoever is through takes the place of the one before.
#[cfg(target_os = "macos")]
pub async fn everybody(
    listener: &TcpListener,
    identity: Arc<auth::Identity>,
    guard: Arc<crate::mac::user::Guard>,
    offer: Offer,
    source: Source,
    lifecycle: &Control,
) {
    let door = async {
        let mut visitors = tokio::task::JoinSet::new();
        while let Some((stream, peer)) = accept(listener, lifecycle).await {
            while visitors.try_join_next().is_some() {}
            if guard.closed(peer.ip()) {
                eprintln!("Hung up on {peer}, too many wrong passwords");
                continue;
            }
            let (identity, guard) = (identity.clone(), guard.clone());
            let (source, lifecycle) = (source.clone(), lifecycle.clone());
            visitors.spawn_local(async move {
                let sign_in = SignIn::Account(guard);
                let end = offer
                    .show(stream, &identity, sign_in, source, &lifecycle)
                    .await;
                let why = end.err().map(|e| format!(": {e:#}")).unwrap_or_default();
                eprintln!("{peer} left{why}");
            });
        }
        // They stop by themselves, and whoever is connected is told so.
        let goodbye = async { while visitors.join_next().await.is_some() {} };
        let _ = tokio::time::timeout(Duration::from_secs(3), goodbye).await;
    };
    tokio::task::LocalSet::new().run_until(door).await;
}

/// Sharing ended only to go on with the program that lies in our place now.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub static AGAIN: AtomicBool = AtomicBool::new(false);

pub async fn serve(
    bind: SocketAddr,
    sign_in: SignIn,
    offer: Offer,
    lifecycle: Control,
) -> Result<()> {
    let Offer {
        profile, control, ..
    } = offer;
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
    #[cfg(target_os = "macos")]
    ensure!(
        offer.outside.is_none() || matches!(sign_in, SignIn::Account(_)),
        "The router opens a port only for signing in with the password of this Mac."
    );
    // Before anything asks about screens: without a window, this process would
    // not hear of a new one.
    #[cfg(target_os = "macos")]
    let awake = crate::mac::Awake::new();
    #[cfg(target_os = "macos")]
    let _screen = offer.scale.map(crate::mac::screen::Own::open).transpose()?;
    #[cfg(target_os = "macos")]
    drop((
        crate::mac::woken(|| capture::dimensions(profile)).await?,
        awake,
    ));
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let size = capture::dimensions(profile)?;
    // macOS asks for this permission now, not when somebody is waiting.
    #[cfg(target_os = "macos")]
    if control {
        use anyhow::Context as _;
        Controller::new(true, crate::layout::Layout::new(size)).context(
            "Allow BreezeRDP under System Settings, Privacy & Security, Accessibility (macOS 27: Device Control and Data Access), and start sharing again",
        )?;
    }
    let identity = match &sign_in {
        SignIn::Password(_) => auth::identity()?,
        #[cfg(target_os = "macos")]
        SignIn::Account(_) => kept(&crate::trust::config_file("host")?)?,
    };
    let listener = TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    let (pin, thumb) = (auth::format_pin(&identity.pin), identity.thumb.clone());
    lifecycle.send(Status::Listening(addr, pin, thumb));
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
                "Sign in with that user's password on this Mac. Certificate {} (Windows shows its SHA-1, {})",
                auth::format_pin(&identity.pin),
                identity.thumb
            );
            println!("Press Ctrl+C here to stop.");
        }
    }
    let run = async {
        match sign_in {
            #[cfg(target_os = "macos")]
            SignIn::Account(guard) => {
                let router = async {
                    if let Some(port) = offer.outside {
                        crate::mac::open::keep(port, addr, offer.udp, |how| {
                            match &how {
                                Ok(at) => println!("From outside at {at}"),
                                Err(e) => eprintln!("Not open from outside: {e}"),
                            }
                            lifecycle.send(Status::Outside(how));
                        })
                        .await;
                    }
                    std::future::pending::<()>().await;
                };
                tokio::select! {
                    () = everybody(&listener, Arc::new(identity), guard, offer, Source::Desktop, &lifecycle) => {}
                    () = router => {}
                }
                drop(listener);
                if let Some(port) = offer.outside
                    && let Err(e) = crate::mac::open::close(port, addr, offer.udp).await
                {
                    eprintln!("The router forgets port {port} within the hour: {e:#}");
                }
            }
            sign_in => {
                while let Some((stream, peer)) = accept(&listener, &lifecycle).await {
                    eprintln!("Connection request from {peer}");
                    let end = offer.show(
                        stream,
                        &identity,
                        sign_in.clone(),
                        Source::Desktop,
                        &lifecycle,
                    );
                    if let Err(e) = end.await {
                        eprintln!("Connection ended: {e}");
                    }
                    eprintln!("Disconnected. Waiting for the next viewer.");
                    tokio::select! { _=lifecycle.cancelled()=>break, _=sleep(Duration::from_secs(1))=>{} }
                }
            }
        }
        Ok(())
    };
    let mut run = Box::pin(run);
    if lifecycle.events.is_some() {
        return run.await;
    }
    // For whoever puts an update in our place.
    #[cfg(target_os = "macos")]
    let mut replaced = {
        use tokio::signal::unix::{SignalKind, signal};
        signal(SignalKind::user_defined1())?
    };
    #[cfg(target_os = "macos")]
    let replaced = replaced.recv();
    #[cfg(not(target_os = "macos"))]
    let replaced = std::future::pending::<Option<()>>();
    tokio::select! {
        result=&mut run=>result,
        _=replaced=>{
            lifecycle.stop();
            let result=run.await;
            AGAIN.store(true, Ordering::Release);
            result
        }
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
