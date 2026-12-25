//! A desktop of its own for one user that stays when the client leaves.
//! `breezerdp session setup` installs two services: `desktop` holds the X
//! server and the programs, `host` lets the user in. The host can crash or be
//! replaced without the desktop noticing.
use crate::{
    Profile, auth,
    capture::{Display, Source},
    host::local_address,
    input::Controller,
    layout::Layout,
    x11,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use ironrdp_connector::sspi::credssp::NStatusCode;
use ironrdp_server::{
    ConnectionHandler, ConnectionInfo, ConnectionPolicy, ConnectionSource, Credentials,
    DesktopSize, IncomingConnection, KeyboardEvent, MouseEvent, PostConnectionAction, RdpServer,
    RdpServerInputHandler, ServerError, TransportTls,
};
use std::{
    ffi::OsString,
    fs,
    io::Write,
    net::SocketAddr,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::{TcpListener, TcpStream};
use zeroize::Zeroizing;

const UNITS: [&str; 2] = ["breezerdp-desktop.service", "breezerdp-host.service"];
/// First X display number tried, above what other servers hand out.
const FIRST_DISPLAY: u32 = 150;
/// Until the first client says what it wants.
const FIRST_SIZE: DesktopSize = DesktopSize {
    width: 1920,
    height: 1080,
};
/// Wrong passwords in a row before sign-in is closed for a while.
const TRIES: u32 = 5;
const SHUT: Duration = Duration::from_secs(60);
const SHUT_LONGEST: Duration = Duration::from_secs(900);

#[derive(Subcommand)]
pub enum Action {
    /// Choose the sign-in and start the desktop as services of this user.
    /// Run it again to change the password or the settings
    Setup {
        /// Listen on loopback or a specific private LAN/VPN address
        #[arg(long, default_value = "127.0.0.1:3390")]
        bind: SocketAddr,
        /// Sign-in name, by default the name of this user
        #[arg(long)]
        user: Option<String>,
        /// Make up a strong password and show it once
        #[arg(long)]
        generate: bool,
        /// Keyboard layouts like "us,ara", by default the client's
        #[arg(long, value_parser = layouts)]
        keyboard: Option<String>,
        /// Only write the files, start nothing
        #[arg(long)]
        no_start: bool,
        /// Command that runs the desktop. By default ~/.xsession, LXQt or Xfce
        #[arg(last = true)]
        desktop: Vec<String>,
    },
    /// The service that keeps the desktop
    #[command(hide = true)]
    Desktop {
        #[arg(last = true)]
        command: Vec<OsString>,
    },
    /// The service that lets the user in
    #[command(hide = true)]
    Host {
        #[arg(long)]
        bind: SocketAddr,
        #[arg(long, value_parser = layouts)]
        keyboard: Option<String>,
    },
}

fn layouts(value: &str) -> Result<String, String> {
    let fine = |c: char| c.is_ascii_alphanumeric() || ",_-()".contains(c);
    if value.is_empty() || !value.chars().all(fine) {
        return Err("Expected layout names like us,ara".into());
    }
    Ok(value.into())
}

pub fn run(action: Action) -> Result<()> {
    // SAFETY: geteuid only reads.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "Run this as the user whose desktop it is, never as root."
    );
    match action {
        Action::Setup {
            bind,
            user,
            generate,
            keyboard,
            no_start,
            desktop,
        } => setup(bind, user, generate, keyboard, no_start, desktop),
        Action::Desktop { command } => desktop(command),
        Action::Host { bind, keyboard } => {
            enter()?;
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?
                .block_on(Box::pin(host(bind, keyboard)))
        }
    }
}

fn home() -> Result<PathBuf> {
    std::env::home_dir().context("No home directory")
}

/// ~/.config, with a private directory of ours when `own` is set.
fn config(own: bool) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map_or_else(|| home().map(|h| h.join(".config")), Ok)?;
    if !own {
        return Ok(base);
    }
    private_dir(base.join("breezerdp"))
}

/// Where the desktop tells the host its display. Gone after a restart.
fn runtime() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").context("No XDG_RUNTIME_DIR")?;
    private_dir(PathBuf::from(base).join("breezerdp"))
}

fn private_dir(path: PathBuf) -> Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    let info = fs::symlink_metadata(&path)?;
    // SAFETY: geteuid only reads.
    let me = unsafe { libc::geteuid() };
    ensure!(
        info.is_dir() && info.uid() == me && info.mode() & 0o022 == 0,
        "{} must be a directory only you can write to",
        path.display()
    );
    Ok(path)
}

/// Replace a file at once, readable by its owner only.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let new = path.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&new, path).with_context(|| format!("Cannot write {}", path.display()))
}

fn read_private(path: &Path) -> Result<Vec<u8>> {
    let info = fs::metadata(path)
        .with_context(|| format!("{} is missing. Run breezerdp session setup", path.display()))?;
    ensure!(
        info.mode() & 0o077 == 0,
        "Others can read {}. Run chmod 600 on it",
        path.display()
    );
    Ok(fs::read(path)?)
}

/// The certificate is made once, so clients can recognise this computer.
fn identity(dir: &Path) -> Result<auth::Identity> {
    let (cert, key) = (dir.join("certificate.der"), dir.join("key.der"));
    if !cert.exists() || !key.exists() {
        let (c, k) = auth::certificate()?;
        write_private(&key, &k)?;
        write_private(&cert, &c)?;
    }
    auth::kept_identity(read_private(&cert)?, read_private(&key)?)
}

fn setup(
    bind: SocketAddr,
    user: Option<String>,
    generate: bool,
    keyboard: Option<String>,
    no_start: bool,
    desktop: Vec<String>,
) -> Result<()> {
    ensure!(
        local_address(bind.ip()),
        "Choose a private LAN, VPN or loopback address."
    );
    let command: Vec<OsString> = desktop.iter().map(Into::into).collect();
    if command.is_empty() {
        default_desktop()?;
    }
    for program in ["Xvfb", "dbus-run-session", "setxkbmap", "xset", "xrdb"] {
        ensure!(on_path(program).is_some(), "Missing command: {program}");
    }
    let user = user
        .or_else(|| std::env::var("USER").ok())
        .context("Give a sign-in name with --user")?;
    ensure!(
        !user.is_empty() && !user.contains(['\n', '\r', '\\', '@']),
        "Unusable sign-in name"
    );
    let password = if generate {
        // 24 of 32 characters without look-alikes: 120 bits.
        const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        let letter = |_| char::from(LETTERS[usize::from(rand::random::<u8>() % 32)]);
        Zeroizing::new((0..24).map(letter).collect::<String>())
    } else {
        let first = Zeroizing::new(rpassword::prompt_password(
            "Password for signing in to this desktop (12+ characters): ",
        )?);
        ensure!(
            first.chars().count() >= 12,
            "Use at least 12 characters, or --generate."
        );
        let again = Zeroizing::new(rpassword::prompt_password("Again: ")?);
        ensure!(*first == *again, "The passwords differ.");
        first
    };
    ensure!(!password.contains(['\n', '\r']), "Unusable password");

    let dir = config(true)?;
    let secret = Zeroizing::new(format!("{user}\n{}\n", *password));
    write_private(&dir.join("sign-in"), secret.as_bytes())?;
    let identity = identity(&dir)?;

    let units = config(false)?.join("systemd/user");
    fs::create_dir_all(&units)?;
    let program = std::env::current_exe()?;
    let program = program.to_str().context("Unusable program path")?;
    let mut host = vec![program, "session", "host", "--bind"];
    let bind_text = bind.to_string();
    host.push(&bind_text);
    if let Some(keyboard) = &keyboard {
        host.extend(["--keyboard", keyboard]);
    }
    let mut inner = vec![program, "session", "desktop"];
    if !desktop.is_empty() {
        inner.push("--");
        inner.extend(desktop.iter().map(String::as_str));
    }
    for (name, text) in UNITS.into_iter().zip(units_text(&inner, &host)?) {
        fs::write(units.join(name), text)?;
    }
    println!("Sign in to {bind} as {user}");
    if generate {
        println!("Password, shown only now: {}", *password);
    }
    println!(
        "Certificate fingerprint: {}",
        auth::format_pin(&identity.pin)
    );
    if no_start {
        return Ok(());
    }
    let systemctl = |args: &[&str]| -> Result<()> {
        let done = Command::new("systemctl")
            .arg("--user")
            .args(args)
            .status()?;
        ensure!(done.success(), "systemctl --user {} failed", args.join(" "));
        Ok(())
    };
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNITS[0], UNITS[1]])?;
    // A running desktop keeps running. Only the sign-in starts again.
    systemctl(&["start", UNITS[0]])?;
    systemctl(&["restart", UNITS[1]])?;
    let lingers =
        Path::new("/var/lib/systemd/linger").join(std::env::var("USER").unwrap_or_default());
    if !lingers.exists() {
        println!("To start it with the computer, run: loginctl enable-linger");
    }
    Ok(())
}

fn units_text(desktop: &[&str], host: &[&str]) -> Result<[String; 2]> {
    let line = |words: &[&str]| -> Result<String> {
        let quoted = words.iter().map(|word| {
            ensure!(!word.contains(['\n', '\r']), "Unusable command");
            let word = word
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('%', "%%")
                .replace('$', "$$");
            Ok(format!("\"{word}\""))
        });
        Ok(quoted.collect::<Result<Vec<_>>>()?.join(" "))
    };
    // One program out of memory must not take the desktop with it.
    let desktop = format!(
        "[Unit]
Description=BreezeRDP desktop
StartLimitIntervalSec=0

[Service]
ExecStart={}
Restart=always
RestartSec=2
OOMPolicy=continue
TimeoutStopSec=20

[Install]
WantedBy=default.target
",
        line(desktop)?
    );
    let host = format!(
        "[Unit]
Description=BreezeRDP sign-in
StartLimitIntervalSec=0

[Service]
ExecStart={}
Restart=always
RestartSec=1
UMask=0077
NoNewPrivileges=yes

[Install]
WantedBy=default.target
",
        line(host)?
    );
    Ok([desktop, host])
}

fn on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
}

fn default_desktop() -> Result<Vec<OsString>> {
    let own = home()?.join(".xsession");
    if own.is_file() {
        return Ok(if own.metadata()?.mode() & 0o100 != 0 {
            vec![own.into()]
        } else {
            vec!["sh".into(), own.into()]
        });
    }
    ["startlxqt", "startxfce4"]
        .into_iter()
        .find(|name| on_path(name).is_some())
        .map(|name| vec![name.into()])
        .context("No desktop found. Install LXQt or Xfce, or name a command after --")
}

/// The X server and the desktop, until either ends.
fn desktop(command: Vec<OsString>) -> Result<()> {
    let command = if command.is_empty() {
        default_desktop()?
    } else {
        command
    };
    let dir = runtime()?;
    let (cookies, place) = (dir.join("Xauthority"), dir.join("display"));
    let _ = fs::remove_file(&place);
    let (number, mut server) = x_server(&cookies)?;
    let shown = format!(":{number}");
    // SAFETY: no other thread runs yet.
    unsafe {
        std::env::set_var("DISPLAY", &shown);
        std::env::set_var("XAUTHORITY", &cookies);
    }
    // The X server starts at its largest size, to be able to grow to it.
    x11::resize(FIRST_SIZE, 100)?;
    // A login shell gives the desktop the same settings as any sign-in. Its
    // own bus keeps it apart from other sessions of this user.
    let mut desktop = Command::new("dbus-run-session")
        .args(["--", "/bin/sh", "-l", "-c", "exec \"$@\"", "sh"])
        .args(command)
        .env("XDG_SESSION_TYPE", "x11")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("SESSION_MANAGER")
        .env_remove("NOTIFY_SOCKET")
        .current_dir(home()?)
        .stdin(Stdio::null())
        .spawn()
        .context("Cannot start the desktop")?;
    write_private(&place, shown.as_bytes())?;
    println!("Desktop on {shown}");
    let reason = loop {
        if let Some(status) = desktop.try_wait()? {
            break format!("The desktop ended ({status})");
        }
        if let Some(status) = server.try_wait()? {
            break format!("The X server ended ({status})");
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    let _ = fs::remove_file(&place);
    // SAFETY: both are our children and not waited for yet, or already gone.
    unsafe {
        libc::kill(desktop.id() as i32, libc::SIGTERM);
        libc::kill(server.id() as i32, libc::SIGTERM);
    }
    let _ = server.wait();
    println!("{reason}");
    Ok(())
}

/// Start Xvfb on a free display that only holders of a new cookie can use.
fn x_server(cookies: &Path) -> Result<(u32, std::process::Child)> {
    let size = format!("{}x{}x24", x11::LARGEST.width, x11::LARGEST.height);
    for number in FIRST_DISPLAY..FIRST_DISPLAY + 100 {
        if Path::new(&format!("/tmp/.X{number}-lock")).exists()
            || Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
        {
            continue;
        }
        let secret: [u8; 16] = rand::random();
        // One Xauthority record: any host name, this display.
        let mut record = vec![0xff, 0xff, 0, 0];
        for part in [
            number.to_string().as_bytes(),
            b"MIT-MAGIC-COOKIE-1",
            &secret,
        ] {
            record.extend((part.len() as u16).to_be_bytes());
            record.extend(part);
        }
        write_private(cookies, &record)?;
        let (ready, write) = std::io::pipe()?;
        let fd = write.as_raw_fd();
        let mut server = Command::new("Xvfb");
        server
            .arg(format!(":{number}"))
            .args(["-screen", "0", &size, "-nolisten", "tcp", "-noreset"])
            .args(["-displayfd", "3", "-auth"])
            .arg(cookies)
            .stdin(Stdio::null());
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            server.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                // dup2 onto itself would keep close-on-exec.
                if fd == 3 {
                    libc::fcntl(3, libc::F_SETFD, 0);
                } else if libc::dup2(fd, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = server.spawn().context("Cannot start Xvfb")?;
        drop(write);
        // It writes the number and a line end when it accepts clients, and
        // gives up if nobody reads all of that.
        let mut answer = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(ready), &mut answer)?;
        if answer.ends_with('\n') {
            return Ok((number, child));
        }
        let _ = child.wait();
    }
    bail!("Xvfb did not start on any display")
}

/// Point this process at the desktop, waiting until there is one.
fn enter() -> Result<()> {
    let dir = runtime()?;
    let place = dir.join("display");
    let mut told = false;
    let shown = loop {
        if let Ok(shown) = fs::read_to_string(&place) {
            break shown;
        }
        if !std::mem::replace(&mut told, true) {
            println!("Waiting for the desktop");
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    // SAFETY: no other thread runs yet.
    unsafe {
        std::env::set_var("DISPLAY", shown);
        std::env::set_var("XAUTHORITY", dir.join("Xauthority"));
        std::env::set_var("XDG_SESSION_TYPE", "x11");
        std::env::remove_var("WAYLAND_DISPLAY");
    }
    Ok(())
}

fn quietly(program: &str, args: &[&str]) {
    let done = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
    if !done.is_ok_and(|status| status.success()) {
        eprintln!("{program} failed");
    }
}

/// Text and windows in the size the client's screen needs. Programs that are
/// already open mostly keep their size until they are started again.
pub fn rescale(layout: &Layout, scale: u32) {
    let Some(scale) = layout.rescale(scale) else {
        return;
    };
    std::thread::spawn(move || {
        let dpi = (96 * scale / 100).to_string();
        let child = Command::new("xrdb")
            .arg("-merge")
            .stdin(Stdio::piped())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut input) = child.stdin.take() {
                let _ = writeln!(input, "Xft.dpi: {dpi}");
            }
            let _ = child.wait();
        }
    });
}

/// xkb names for a Windows keyboard layout. Scripts without Latin letters get
/// a second, Latin group: commands and passwords need it.
fn xkb(windows: u32) -> Option<(&'static str, &'static str)> {
    let latin = match windows {
        0x0002_0409 => return Some(("us", "intl")),
        0x0001_0409 => return Some(("us", "dvorak")),
        _ => match windows & 0xffff {
            0x0409 | 0x1009 => "us",
            0x0809 => "gb",
            0x0407 | 0x0c07 => "de",
            0x0807 => "ch",
            0x100c => return Some(("ch", "fr")),
            0x040c => "fr",
            0x080c => "be",
            0x0c0c => "ca",
            0x040a | 0x0c0a => "es",
            0x080a => "latam",
            0x0410 => "it",
            0x0416 => "br",
            0x0816 => "pt",
            0x0413 => "nl",
            0x0406 => "dk",
            0x0414 => "no",
            0x041d => "se",
            0x040b => "fi",
            0x0415 => "pl",
            0x0405 => "cz",
            0x041b => "sk",
            0x040e => "hu",
            0x0418 => "ro",
            0x041f => "tr",
            0x0411 => "jp",
            0x0412 => "kr",
            other => {
                let both = match other & 0x3ff {
                    0x01 => "ara,us",
                    0x02 => "bg,us",
                    0x08 => "gr,us",
                    0x0d => "il,us",
                    0x19 => "ru,us",
                    0x1e => "th,us",
                    0x22 => "ua,us",
                    0x29 => "ir,us",
                    0x39 => "in,us",
                    _ => return None,
                };
                return Some((both, ""));
            }
        },
    };
    Some((latin, ""))
}

fn keyboard(chosen: Option<&str>, windows: u32, repeats: bool) {
    let known = match chosen {
        Some(names) => Some((names, "")),
        None => xkb(windows),
    };
    if let Some((names, variant)) = known {
        // The empty option first clears what an earlier client set.
        let mut args = vec!["-rules", "evdev", "-model", "pc105", "-layout", names];
        args.extend(["-variant", variant, "-option", ""]);
        if names.contains(',') {
            args.extend(["-option", "grp:alt_shift_toggle"]);
        }
        quietly("setxkbmap", &args);
    }
    // The client repeats held keys. If the X server did as well, a key would
    // go on and on whenever the line stalls before it is let go.
    let delay = if repeats { "10000" } else { "500" };
    quietly("xset", &["r", "rate", delay, "30"]);
}

/// Counts wrong passwords. All clients count together: through a tunnel they
/// have one address, and there is only one account to guess.
struct Tries {
    wrong: u32,
    shut: Option<Instant>,
}

impl Tries {
    fn result(&mut self, right: bool, now: Instant) {
        if right {
            *self = Self {
                wrong: 0,
                shut: None,
            };
            return;
        }
        self.wrong += 1;
        if self.wrong >= TRIES {
            let longer = 1 << (self.wrong - TRIES).min(8);
            self.shut = Some(now + (SHUT * longer).min(SHUT_LONGEST));
        }
    }

    fn closed(&self, now: Instant) -> bool {
        self.shut.is_some_and(|until| now < until)
    }
}

#[derive(Clone)]
struct Input(Arc<Mutex<Controller>>);
impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, event: KeyboardEvent) {
        self.0.lock().unwrap().keyboard(event);
    }
    fn mouse(&mut self, event: MouseEvent) {
        self.0.lock().unwrap().mouse(event);
    }
}

struct Door {
    tries: Tries,
    layout: Layout,
    input: Input,
    keyboard: Option<String>,
}

impl ConnectionHandler for Door {
    fn logon_refusal(&mut self, peer: SocketAddr) -> Option<NStatusCode> {
        self.tries.closed(Instant::now()).then(|| {
            eprintln!("Sign-in from {peer} refused, too many wrong passwords");
            NStatusCode::ACCOUNT_LOCKED_OUT
        })
    }
    fn on_authenticated(&mut self, success: bool, reason: Option<&str>) {
        let now = Instant::now();
        // A refusal is reported here as well and must not lock for longer.
        if !success && self.tries.closed(now) {
            return;
        }
        self.tries.result(success, now);
        if !success {
            eprintln!("Sign-in failed: {}", reason.unwrap_or("unknown reason"));
        }
    }
    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        println!("Signed in: {}", info.client_name.escape_debug());
        self.input.0.lock().unwrap().release();
        if let Some(scale) = info.desktop_scale_factor {
            rescale(&self.layout, scale);
        }
        let (chosen, windows) = (self.keyboard.clone(), info.keyboard_layout);
        // Our viewer up to 0.3 leaves repeating to the host.
        let repeats = info.client_name != "BreezeRDP" || info.client_build != 0;
        std::thread::spawn(move || keyboard(chosen.as_deref(), windows, repeats));
    }
    fn on_disconnected(
        &mut self,
        peer: SocketAddr,
        duration: Duration,
        error: Option<&ServerError>,
    ) -> PostConnectionAction {
        self.input.0.lock().unwrap().release();
        let why = error.map(|e| format!(": {e:#}")).unwrap_or_default();
        eprintln!("{peer} left after {} s{why}", duration.as_secs());
        PostConnectionAction::Continue
    }
}

struct Listener(TcpListener);

#[async_trait::async_trait]
impl ConnectionSource for Listener {
    type Stream = TcpStream;
    async fn accept(&mut self) -> std::io::Result<Option<IncomingConnection<TcpStream>>> {
        let (stream, peer) = match self.0.accept().await {
            Ok(new) => new,
            Err(e) => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                return Err(e);
            }
        };
        stream.set_nodelay(true)?;
        // Notice a line that is gone within a minute, also when idle.
        for (option, value) in [
            (libc::TCP_KEEPIDLE, 20),
            (libc::TCP_KEEPINTVL, 10),
            (libc::TCP_KEEPCNT, 4),
            (libc::TCP_USER_TIMEOUT, 60_000),
        ] {
            set(&stream, libc::IPPROTO_TCP, option, value)?;
        }
        set(&stream, libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)?;
        let local = stream.local_addr()?;
        let connection = IncomingConnection::new(stream, TransportTls::Managed, Some(peer));
        Ok(Some(connection.with_local_addr(local)))
    }
}

fn set(stream: &TcpStream, level: i32, option: i32, value: i32) -> std::io::Result<()> {
    // SAFETY: an open socket and an int that lives through the call.
    let done = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            level,
            option,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

async fn host(bind: SocketAddr, keyboard: Option<String>) -> Result<()> {
    ensure!(
        local_address(bind.ip()),
        "Choose a private LAN, VPN or loopback address."
    );
    let dir = config(true)?;
    let secret = Zeroizing::new(String::from_utf8(read_private(&dir.join("sign-in"))?)?);
    let mut lines = secret.lines();
    let (Some(user), Some(password)) = (lines.next(), lines.next()) else {
        bail!("The sign-in file is damaged. Run breezerdp session setup");
    };
    ensure!(password.chars().count() >= 12, "The password is too short");
    let identity = identity(&dir)?;
    let screen = x11::Screen::open(Arc::default())?;
    let layout = Layout::session(DesktopSize {
        width: screen.width as u16,
        height: screen.height as u16,
    });
    let input = Input(Arc::new(Mutex::new(Controller::new(true, layout.clone())?)));
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("Cannot listen on {bind}"))?;
    let display = Display {
        layout: layout.clone(),
        max_kbps: None,
        profile: Profile::Native,
        source: Source::Desktop,
        bytes: Arc::default(),
        metrics: Arc::default(),
        started: Arc::default(),
        refresh: Arc::default(),
        graphics: Default::default(),
    };
    let graphics = Box::new(display.graphics.clone());
    let door = Door {
        tries: Tries {
            wrong: 0,
            shut: None,
        },
        layout,
        input: input.clone(),
        keyboard,
    };
    let mut server = RdpServer::builder()
        .with_addr(bind)
        .with_hybrid(identity.tls.clone(), identity.key.clone())
        .with_input_handler(input)
        .with_display_handler(display)
        .with_gfx_factory(Some(graphics))
        .with_connection_handler(Some(Box::new(door)))
        .with_connection_policy(ConnectionPolicy::Preempt)
        .with_honor_client_desktop_size(Some(x11::LARGEST))
        .build();
    server.set_credentials(Some(Credentials {
        username: user.to_owned(),
        password: password.to_owned(),
        domain: None,
    }));
    server.enable_autodetect();
    println!(
        "Ready on {}, certificate {}",
        listener.local_addr()?,
        auth::format_pin(&identity.pin)
    );
    let mut source = Listener(listener);
    tokio::select! {
        result = server.serve(&mut source) => Ok(result?),
        // The desktop service starts a new one and systemd starts us again.
        _ = gone(screen) => bail!("The desktop ended"),
    }
}

async fn gone(mut screen: x11::Screen) {
    while screen.changes().is_ok() {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[test]
fn wrong_passwords_close_the_door() {
    let start = Instant::now();
    let mut tries = Tries {
        wrong: 0,
        shut: None,
    };
    for _ in 1..TRIES {
        tries.result(false, start);
        assert!(!tries.closed(start));
    }
    tries.result(false, start);
    assert!(tries.closed(start) && tries.closed(start + SHUT / 2));
    let later = start + SHUT;
    assert!(!tries.closed(later));
    // Still guessing: closed at once, for longer.
    tries.result(false, later);
    assert!(tries.closed(later + SHUT));
    for _ in 0..40 {
        tries.result(false, later);
    }
    assert!(!tries.closed(later + SHUT_LONGEST));
    tries.result(true, later);
    tries.result(false, later);
    assert!(!tries.closed(later));
}

#[test]
fn units_keep_words_apart_and_hold_no_secret() {
    let [desktop, host] = units_text(
        &[
            "/opt/a b/breezerdp",
            "session",
            "desktop",
            "--",
            "say \"50%\" $HOME",
        ],
        &["/usr/bin/breezerdp", "session", "host"],
    )
    .unwrap();
    assert!(desktop.contains(
        r#"ExecStart="/opt/a b/breezerdp" "session" "desktop" "--" "say \"50%%\" $$HOME""#
    ));
    assert!(host.contains(r#"ExecStart="/usr/bin/breezerdp" "session" "host""#));
    assert!(units_text(&["a\nb"], &[]).is_err());
}

#[test]
fn keyboard_layouts() {
    assert_eq!(xkb(0x0409), Some(("us", "")));
    assert_eq!(xkb(0x0401), Some(("ara,us", "")));
    assert_eq!(xkb(0x0c01), Some(("ara,us", "")));
    assert_eq!(xkb(0x0002_0409), Some(("us", "intl")));
    assert_eq!(xkb(0), None);
    assert!(layouts("us,ara").is_ok() && layouts("us;x").is_err());
}
