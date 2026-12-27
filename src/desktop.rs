//! CPU-rendered connection window. The host lives in this process. A viewer
//! owns its own platform event loop and receives its password via a pipe.
mod book;
mod look;
mod pages;
mod tabs;
#[cfg(test)]
mod tests;
mod window;

use crate::{
    Profile, auth, capture, client,
    host::{self, Control, Status},
    link::{
        dial::State,
        known,
        pair::{self, Link},
    },
    meter, monitors, pictures,
    trust::{self, Question, Store},
    vault,
    viewer::KeysGo,
};
use anyhow::{Context, Result, ensure};
use book::{Choices, Computer, Start, damaged, load, paired};
use egui::{Ui, vec2};
use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use egui_winit as _; // Native copy/paste for the local form.
use std::{
    io::{BufRead, BufReader, Write},
    net::{IpAddr, SocketAddr},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const COMPUTER_PORT: u16 = 3389;
const SILENT: &str = "Some computers only answer over their own VPN or from networks they know. If another VPN is switched on, it can be the reason: try without it.";
const SHARED_PORT: u16 = 3390;
const OUTSIDE_PORT: u16 = 53390;

#[derive(Default)]
struct Target {
    /// A desktop shared with BreezeRDP and an invitation, not a computer with
    /// its own Remote Desktop service.
    shared: bool,
    /// Name or address, with ":port" after it if that is not the usual one.
    host: String,
    user: String,
    pin: String,
    choices: Choices,
}

/// What is saved for the computer and user in the form.
#[derive(Default)]
struct Saved {
    entry: String,
    password: bool,
    pictures: bool,
}

fn port(s: &str) -> Result<u16> {
    let value = s
        .trim()
        .parse::<u16>()
        .ok()
        .context("The port behind the colon must be a number between 1 and 65535.")?;
    ensure!(value != 0, "Port zero is unavailable");
    Ok(value)
}

/// Name or address and port, as typed. An IPv6 address needs brackets for a port.
fn place(typed: &str, usual: u16) -> Result<(String, u16)> {
    let typed = typed.trim();
    let (host, number) = if let Some(rest) = typed.strip_prefix('[') {
        let (host, after) = rest.split_once(']').context("A bracket is missing")?;
        (host, after.strip_prefix(':'))
    } else if typed.matches(':').count() == 1 {
        let (host, number) = typed.split_once(':').unwrap_or_default();
        (host, Some(number))
    } else {
        (typed, None)
    };
    Ok((host.into(), number.map_or(Ok(usual), port)?))
}

/// The other way round.
fn typed(host: &str, port: u16, usual: u16) -> String {
    match (port == usual, host.contains(':')) {
        (true, _) => host.into(),
        (false, true) => format!("[{host}]:{port}"),
        (false, false) => format!("{host}:{port}"),
    }
}

impl Target {
    // The user follows the kind of computer, unless it was edited.
    fn set_shared(&mut self, shared: bool) {
        let (old, new) = if shared {
            ("", "breeze")
        } else {
            ("breeze", "")
        };
        if self.user.trim() == old {
            self.user = new.into();
        }
        if !shared {
            self.pin.clear();
        }
        self.shared = shared;
    }

    fn place(&self) -> Result<(String, u16)> {
        let usual = if self.shared {
            SHARED_PORT
        } else {
            COMPUTER_PORT
        };
        let (name, port) = place(&self.host, usual)?;
        ensure!(
            !name.is_empty()
                && name.len() <= 253
                && !name.starts_with('-')
                && (name.parse::<IpAddr>().is_ok()
                    || name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))),
            "Enter the name or the IP address of a computer."
        );
        Ok((name, port))
    }

    // Parse only the exact, password-free form printed by the host. An
    // invitation is data and never interpreted as executable shell input.
    fn import(&mut self) -> Result<()> {
        let parts: Vec<&str> = self.host.split_whitespace().collect();
        if parts.len() <= 1 {
            return Ok(());
        }
        let [
            "breezerdp",
            "connect",
            address,
            "--port",
            number,
            "--pin",
            pin,
        ] = parts.as_slice()
        else {
            anyhow::bail!("Paste the complete invitation from the sharing computer.");
        };
        let ip: IpAddr = address.parse().context("Invalid invitation address")?;
        ensure!(host::local_address(ip), "Expected a private host address.");
        let number = port(number)?;
        let pin = auth::parse_pin(pin).map_err(anyhow::Error::msg)?;
        self.shared = true;
        self.pin = auth::format_pin(&pin);
        self.user = "breeze".into();
        self.host = typed(address, number, SHARED_PORT);
        Ok(())
    }

    fn entry(&self) -> String {
        let (host, port) = self.place().unwrap_or_default();
        vault::entry(&trust::address(&host, port), self.user.trim())
    }

    fn arguments(&self) -> Result<Vec<String>> {
        let (name, port) = self.place()?;
        let chosen = &self.choices;
        let account = self.user.trim();
        let (domain, user) = account.split_once('\\').unwrap_or(("", account));
        ensure!(!user.is_empty(), "Enter the remote user name.");
        let mut args = vec![
            "connect".into(),
            name,
            format!("--port={port}"),
            format!("--user={user}"),
            format!("--profile={}", chosen.profile.label().to_lowercase()),
            "--password-stdin".into(),
        ];
        if !domain.is_empty() {
            args.push(format!("--domain={domain}"));
        }
        if !self.pin.trim().is_empty() {
            let pin = auth::parse_pin(self.pin.trim()).map_err(anyhow::Error::msg)?;
            args.push(format!("--pin={}", auth::format_pin(&pin)));
        }
        let mut add = |on: bool, word: &str| {
            if on {
                args.push(word.into());
            }
        };
        add(chosen.reconnect, "--reconnect");
        add(chosen.fixed, "--fixed-size");
        add(chosen.apart, "--no-clipboard");
        add(chosen.mute, "--no-sound");
        add(chosen.saver && !self.shared, "--data-saver");
        add(chosen.udp && !self.shared, "--udp");
        // The rest only the viewer on Windows can do.
        if cfg!(windows) {
            let here = monitors::here().len();
            add(
                chosen.all && !self.shared && !chosen.fixed && here > 1,
                "--all-monitors",
            );
            match chosen.start {
                Start::Large => {}
                Start::Full => add(true, "--full-screen"),
                Start::Size(w, h) => add(true, &format!("--size={w}x{h}")),
            }
            if let Some(n) = chosen.monitor.filter(|n| *n <= here) {
                add(true, &format!("--monitor={n}"));
            }
            match chosen.keys {
                KeysGo::FullScreen => {}
                KeysGo::Always => add(true, "--windows-keys=always"),
                KeysGo::Never => add(true, "--windows-keys=never"),
            }
        }
        Ok(args)
    }
}

struct Sharing {
    control: Control,
    events: Receiver<Status>,
    worker: Option<thread::JoinHandle<()>>,
    invitation: String,
    /// The certificate, where a client asks about it.
    pin: String,
    thumb: String,
    /// Where the router leads here from, or why it does not.
    outside: Option<Result<SocketAddr, String>>,
    peer: Option<SocketAddr>,
    traffic: String,
    stopping: bool,
}
impl Drop for Sharing {
    fn drop(&mut self) {
        self.control.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Viewer {
    child: Child,
    output: Receiver<String>,
    /// To save as soon as the computer has accepted it.
    password: Option<(String, Zeroizing<String>)>,
}
impl Drop for Viewer {
    fn drop(&mut self) {
        // Closing its window lets it sign off and put its pictures away.
        #[cfg(windows)]
        if let Ok(None) = self.child.try_wait()
            && crate::shell::close(self.child.id())
        {
            for _ in 0..60 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Page {
    Main,
    Password,
    Saved,
    Share,
    Help,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Tab {
    General,
    Display,
    Local,
    Experience,
    Advanced,
}

/// Where others reach this computer, as a proposal. Asking for the way out
/// sends nothing.
fn own_address() -> String {
    let out = || -> std::io::Result<IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.connect("192.0.2.1:9")?;
        Ok(socket.local_addr()?.ip())
    };
    let found = cfg!(target_os = "macos").then(out).and_then(Result::ok);
    let found = found.filter(|ip| host::local_address(*ip));
    found.map_or_else(|| "127.0.0.1".into(), |ip| ip.to_string())
}

/// The name that goes with the password of this computer's user.
fn own_name() -> String {
    #[cfg(target_os = "macos")]
    return crate::mac::user::name().unwrap_or_default();
    #[cfg(not(target_os = "macos"))]
    String::new()
}

struct Desktop {
    /// A pairing link somebody opened or pasted. Nothing happens before a yes.
    offered: Option<Link>,
    adding: Option<Receiver<Result<(String, String)>>>,
    target: Target,
    address: String,
    bind_port: String,
    budget: String,
    control: bool,
    /// The router leads here, from this port of its own.
    outside: bool,
    outside_port: String,
    /// Percent, on a screen of our own.
    scale: Option<u16>,
    /// Remote Desktop asks for the password before it connects.
    nla: bool,
    /// UDP on the same port as well.
    udp_too: bool,
    /// Whoever signs in here uses the name and password of this Mac's user.
    account: bool,
    /// The quality of the desktop shared here.
    profile: Profile,
    page: Page,
    /// The tabs are in sight.
    options: bool,
    tab: Tab,
    /// "Save as" waits for this name.
    naming: Option<String>,
    /// The first text box gets the keyboard.
    focus: bool,
    /// A text box was left in this drawing, maybe with Enter.
    left: bool,
    icon: Option<egui::TextureHandle>,
    height: f32,
    #[cfg(windows)]
    updates: crate::update::Updates,
    secret: Zeroizing<String>,
    /// The person wants the password they type saved.
    keep: bool,
    saved: Saved,
    computers: Vec<Computer>,
    name: String,
    check: Option<Receiver<Result<Option<Question>>>>,
    check_since: Instant,
    question: Option<Question>,
    sharing: Option<Sharing>,
    viewer: Option<Viewer>,
    /// A thread will ask for the next drawing.
    waiting: Arc<AtomicBool>,
    info: String,
    /// What the running viewer said about it last.
    used: String,
    error: String,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            offered: None,
            adding: None,
            target: Target::default(),
            computers: Vec::new(),
            name: String::new(),
            check: None,
            check_since: Instant::now(),
            question: None,
            address: own_address(),
            bind_port: SHARED_PORT.to_string(),
            budget: String::new(),
            control: cfg!(target_os = "macos"),
            outside: false,
            outside_port: OUTSIDE_PORT.to_string(),
            scale: None,
            nla: false,
            udp_too: false,
            account: cfg!(target_os = "macos"),
            profile: Profile::Balanced,
            page: Page::Main,
            options: false,
            tab: Tab::General,
            naming: None,
            focus: true,
            left: false,
            icon: None,
            height: 0.,
            #[cfg(windows)]
            updates: Default::default(),
            secret: Zeroizing::default(),
            keep: false,
            saved: Default::default(),
            sharing: None,
            viewer: None,
            waiting: Arc::default(),
            info: String::new(),
            used: String::new(),
            error: String::new(),
        }
    }
}

impl Profile {
    const ALL: [Self; 3] = [Self::Slow, Self::Balanced, Self::Native];

    fn label(self) -> &'static str {
        match self {
            Self::Slow => "Slow",
            Self::Balanced => "Balanced",
            Self::Native => "Native",
        }
    }
}

impl Desktop {
    /// True: the text was a pairing link, or was meant as one.
    fn offer(&mut self, text: &str) -> bool {
        if !text.trim().starts_with(pair::START) {
            return false;
        }
        self.target.host.clear();
        self.name.clear();
        self.info.clear();
        self.error.clear();
        match Link::read(text) {
            Ok(link) => self.offered = Some(link),
            Err(e) => self.error = e.to_string(),
        }
        true
    }

    fn add(&mut self, link: Link) {
        let (tx, adding) = mpsc::channel();
        thread::spawn(move || {
            let add = || -> Result<(String, String)> {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()?;
                rt.block_on(known::add(link))
            };
            let _ = tx.send(add());
        });
        self.adding = Some(adding);
        self.info = "Adding the computer…".into();
    }

    fn added(&mut self, host: &str, name: &str) -> Result<()> {
        self.store_computers(|list| paired(list, host, name))?;
        if let Some(computer) = self.computers.iter().find(|c| c.host == host) {
            self.choose(computer.clone());
            self.page = Page::Main;
            self.info = format!(
                "Added {}. Now connect with your user name and password on that computer.",
                self.name
            );
        }
        Ok(())
    }

    /// What people call this computer. A paired one has a key for an address.
    fn called(&self, host: &str) -> String {
        let saved = || self.computers.iter().find(|c| c.host == host);
        let paired = known::is(host).then(saved).flatten();
        paired.map_or(host, |c| &c.name).to_string()
    }

    /// The button "Connect": ask for what is still missing first.
    fn go(&mut self) -> Result<()> {
        self.target.import()?;
        self.target.place()?;
        if self.target.user.trim().is_empty() || self.secret.is_empty() && !self.password_saved() {
            self.page = Page::Password;
            self.focus = true;
            return Ok(());
        }
        self.connect()
    }

    fn connect(&mut self) -> Result<()> {
        self.target.arguments()?;
        if self.password_saved() && self.secret.is_empty() {
            self.secret = vault::load(&self.saved.entry)?;
            // Not typed, so there is nothing new to save.
            self.keep = false;
        } else {
            self.keep |= self.saved.password;
        }
        ensure!(
            !self.secret.is_empty(),
            "Enter the password for this connection."
        );
        self.page = Page::Main;
        if !self.target.pin.trim().is_empty() {
            return self.open_viewer();
        }
        // Look at the certificate first. The password stays in this window
        // until the computer is trusted. The viewer checks everything again.
        let (host, port) = self.target.place()?;
        let (tx, check) = mpsc::channel();
        thread::spawn(move || {
            let look = || -> Result<Option<Question>> {
                let store = Store::open()?;
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let seen = rt.block_on(client::probe(&host, port))?;
                Ok(store.question(&trust::address(&host, port), &seen))
            };
            let _ = tx.send(look());
        });
        self.check = Some(check);
        self.check_since = Instant::now();
        self.info = "Checking the computer…".into();
        Ok(())
    }

    /// Is there a password for the computer and user in the form?
    fn password_saved(&mut self) -> bool {
        if self.target.shared {
            self.keep = false;
            self.saved = Default::default();
        } else {
            let entry = self.target.entry();
            if entry != self.saved.entry {
                self.saved = Saved {
                    password: vault::exists(&entry),
                    pictures: pictures::exist(&entry),
                    entry,
                };
            }
        }
        self.saved.password
    }

    /// Something was forgotten, or not. Look again.
    fn after(&mut self, forgotten: Result<()>) {
        if let Err(e) = forgotten {
            self.error = e.to_string();
        }
        self.saved = Default::default();
    }

    fn keeps_pictures(&self) -> bool {
        let default = self.saved.password || self.keep;
        vault::HERE && !self.target.shared && self.target.choices.pictures.unwrap_or(default)
    }

    fn trust(&mut self, question: &Question) -> Result<()> {
        Store::open()?.accept(question)?;
        self.open_viewer()
    }

    fn save_computer(&mut self) -> Result<()> {
        let (host, port) = self.target.place()?;
        let name = Some(self.name.trim()).filter(|n| !n.is_empty());
        let saved = Computer {
            name: name.unwrap_or(&host).into(),
            port,
            user: self.target.user.trim().into(),
            choices: self.target.choices.clone(),
            host,
        };
        self.name = saved.name.clone();
        self.store_computers(
            |list| match list.iter_mut().find(|c| c.name == saved.name) {
                Some(old) => *old = saved,
                None => list.push(saved),
            },
        )?;
        self.error.clear();
        self.info = format!("Saved as {}.", self.name);
        Ok(())
    }

    fn remove_computer(&mut self, gone: &Computer) -> Result<()> {
        let entry = vault::entry(&trust::address(&gone.host, gone.port), &gone.user);
        let forgotten = vault::forget(&entry).and(pictures::forget(&entry));
        self.saved = Default::default();
        if self.name == gone.name {
            self.name.clear();
        }
        let stored = self.store_computers(|list| list.retain(|c| c.name != gone.name));
        // The same computer may be saved twice.
        let unpaired = if self.computers.iter().all(|c| c.host != gone.host) {
            if self.target.host == gone.host && known::is(&gone.host) {
                self.target.host.clear();
            }
            known::forget(&gone.host)
        } else {
            Ok(())
        };
        stored.and(forgotten).and(unpaired)
    }

    /// The computer used last is the first one, and in the form at the next start.
    fn used_last(&mut self) -> Result<()> {
        let name = self.name.clone();
        match self.computers.iter().position(|c| c.name == name) {
            None | Some(0) => Ok(()),
            Some(_) => self.store_computers(|list| {
                if let Some(at) = list.iter().position(|c| c.name == name) {
                    list[..=at].rotate_right(1);
                }
            }),
        }
    }

    // Read again before writing: another window may have saved something.
    fn store_computers(&mut self, change: impl FnOnce(&mut Vec<Computer>)) -> Result<()> {
        let path = trust::config_file("computers.txt")?;
        let (mut list, aside) = load(&path)?;
        change(&mut list);
        let text: String = list.iter().map(Computer::line).collect();
        trust::write(&path, &text)?;
        self.computers = list;
        aside.map_or(Ok(()), |aside| Err(anyhow::Error::msg(damaged(&aside))))
    }

    fn choose(&mut self, computer: Computer) {
        self.target.shared = false;
        self.target.pin.clear();
        self.target.host = typed(&computer.host, computer.port, COMPUTER_PORT);
        self.target.user = computer.user;
        self.target.choices = computer.choices;
        self.name = computer.name;
        self.keep = false;
        self.secret.zeroize();
        self.error.clear();
        self.info.clear();
    }

    fn open_viewer(&mut self) -> Result<()> {
        let mut args = self.target.arguments()?;
        self.password_saved();
        if self.keeps_pictures() {
            args.push("--keep-pictures".into());
        } else if self.saved.pictures {
            pictures::forget(&self.saved.entry)?;
        }
        let mut cmd = Command::new(std::env::current_exe()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // No second console for the viewer.
        }
        self.used.clear();
        let mut child = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tx, output) = mpsc::channel();
        let reader = BufReader::new(child.stderr.take().context("Missing viewer output")?);
        thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if line == "Desktop ready"
                    || line.starts_with(meter::TOLD)
                    || line.starts_with("Reconnecting ")
                    || line.starts_with("Error:")
                    || State::ALL.iter().any(|s| s.words() == line)
                {
                    let _ = tx.send(line.chars().take(240).collect());
                }
            }
        });
        let password = self
            .keep
            .then(|| (self.target.entry(), self.secret.clone()));
        let mut viewer = Viewer {
            child,
            output,
            password,
        };
        let result = viewer
            .child
            .stdin
            .take()
            .context("Missing viewer pipe")?
            .write_all(self.secret.as_bytes());
        self.secret.zeroize();
        result.context("The viewer closed before connecting")?;
        self.viewer = Some(viewer);
        self.info = "Connecting…".into();
        Ok(())
    }

    fn share(&mut self) -> Result<()> {
        let ip = self
            .address
            .trim()
            .parse::<IpAddr>()
            .context("Enter a private IP address assigned to this computer.")?;
        ensure!(
            host::local_address(ip),
            "Use a specific private LAN, VPN or loopback address."
        );
        let bind = SocketAddr::new(ip, port(&self.bind_port)?);
        let limit = if self.budget.trim().is_empty() {
            None
        } else {
            let value = self
                .budget
                .trim()
                .parse::<u32>()
                .context("Enter the bandwidth in kbit/s.")?;
            ensure!(
                (128..=50000).contains(&value),
                "Use 128 to 50000 kbit/s or leave the limit blank."
            );
            Some(value)
        };
        ensure!(
            self.account || self.secret.chars().count() >= 12,
            "Use a new sharing password of at least 12 characters."
        );
        let profile = self.profile;
        let allow = self.control;
        #[cfg(target_os = "macos")]
        let (outside, scale) = (self.outside()?, self.scale);
        #[cfg(target_os = "macos")]
        trust::write(
            &trust::config_file("scale.txt")?,
            scale.map(|s| s.to_string()).unwrap_or_default(),
        )?;
        #[cfg(target_os = "macos")]
        trust::write(
            &trust::config_file("nla.txt")?,
            if self.nla { "yes" } else { "" },
        )?;
        #[cfg(target_os = "macos")]
        let udp = self.udp_too;
        #[cfg(target_os = "macos")]
        trust::write(
            &trust::config_file("udp.txt")?,
            if udp { "yes" } else { "" },
        )?;
        let secret = std::mem::take(&mut self.secret);
        #[cfg(target_os = "macos")]
        let sign_in = if self.account {
            host::SignIn::account(self.nla)?
        } else {
            host::SignIn::Password(secret)
        };
        #[cfg(not(target_os = "macos"))]
        let sign_in = host::SignIn::Password(secret);
        let (tx, events) = mpsc::channel();
        let control = Control::reporting(tx.clone());
        let lifecycle = control.clone();
        let worker = thread::Builder::new()
            .name("sharing".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    capture::check()?;
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()?;
                    let offer = host::Offer {
                        profile,
                        control: allow,
                        max_kbps: limit,
                        #[cfg(target_os = "macos")]
                        outside,
                        #[cfg(target_os = "macos")]
                        scale,
                        #[cfg(target_os = "macos")]
                        udp,
                    };
                    rt.block_on(Box::pin(host::serve(bind, sign_in, offer, lifecycle)))
                };
                let status = match run() {
                    Ok(()) => Status::Stopped,
                    Err(e) => Status::Failed(format!("{e:#}")),
                };
                let _ = tx.send(status);
            })?;
        self.sharing = Some(Sharing {
            control,
            events,
            worker: Some(worker),
            invitation: String::new(),
            pin: String::new(),
            thumb: String::new(),
            outside: None,
            peer: None,
            traffic: String::new(),
            stopping: false,
        });
        Ok(())
    }

    /// The port for outside, kept for the next start of this window.
    #[cfg(target_os = "macos")]
    fn outside(&self) -> Result<Option<u16>> {
        if !self.account {
            return Ok(None);
        }
        let path = trust::config_file("outside.txt")?;
        if !self.outside {
            trust::write(&path, "")?;
            return Ok(None);
        }
        let port = port(&self.outside_port)?;
        ensure!(port >= 1024, "Choose a port for outside from 1024 up.");
        trust::write(&path, &port.to_string())?;
        Ok(Some(port))
    }

    fn poll(&mut self) {
        if let Some(Ok(end)) = self.adding.as_ref().map(Receiver::try_recv) {
            self.adding = None;
            self.info.clear();
            if let Err(e) = end.and_then(|(host, name)| self.added(&host, &name)) {
                self.error = format!("{e:#}");
            }
        }
        if let Some(check) = &self.check
            && let Some(result) = match check.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(e) => Some(Err(e.into())),
            }
        {
            self.check = None;
            self.info.clear();
            let next = result.and_then(|question| {
                self.question = question;
                if self.question.is_none() {
                    self.open_viewer()?;
                }
                Ok(())
            });
            if let Err(e) = next {
                self.error = e.to_string();
            }
        }
        if let Some(active) = &mut self.sharing {
            let mut closed = false;
            loop {
                match active.events.try_recv() {
                    Ok(Status::Listening(a, pin, thumb)) if self.account => {
                        active.invitation = a.to_string();
                        (active.pin, active.thumb) = (pin, thumb);
                    }
                    #[cfg(target_os = "macos")]
                    Ok(Status::Outside(how)) => active.outside = Some(how),
                    Ok(Status::Listening(a, pin, _)) => {
                        active.invitation = format!(
                            "breezerdp connect {} --port {} --pin {pin}",
                            a.ip(),
                            a.port()
                        )
                    }
                    Ok(Status::Connected(peer)) => active.peer = Some(peer),
                    Ok(Status::Traffic(t)) => active.traffic = t,
                    Ok(Status::Waiting) => {
                        active.peer = None;
                        active.traffic.clear();
                    }
                    Ok(Status::Stopped) => {
                        self.info = if self.account {
                            "Sharing stopped.".into()
                        } else {
                            "Sharing stopped. The invitation has expired.".into()
                        };
                        closed = true;
                        break;
                    }
                    Ok(Status::Failed(e)) => {
                        self.error = e;
                        closed = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.error = "Sharing ended unexpectedly.".into();
                        closed = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if closed {
                self.sharing = None;
                // For the next guest it is asked again. The owner has chosen.
                self.control &= self.account;
            }
        }
        let mut ready = false;
        if let Some(viewer) = &mut self.viewer {
            let exit = viewer.child.try_wait();
            for line in viewer.output.try_iter() {
                if let Some(message) = line.strip_prefix("Error: ") {
                    // A saved password may be out of date.
                    if message.starts_with(client::WRONG) {
                        self.page = Page::Password;
                        self.focus = true;
                    }
                    self.error = message.to_string();
                } else if line.starts_with(meter::TOLD) {
                    self.used = line;
                } else {
                    if line == "Desktop ready"
                        && let Some((entry, password)) = viewer.password.take()
                    {
                        if let Err(e) = vault::save(&entry, &password) {
                            self.error = e.to_string();
                        }
                        self.saved = Default::default();
                        self.keep = false;
                    }
                    ready |= line == "Desktop ready";
                    self.info = line;
                }
            }
            if let Ok(Some(status)) = exit {
                if !status.success() && self.error.is_empty() {
                    self.error = "The viewer ended unexpectedly.".into();
                }
                self.info = if status.success() {
                    format!("Viewer closed. {}", self.used)
                } else {
                    String::new()
                };
                self.viewer = None;
                self.saved = Default::default();
            }
        }
        if ready && let Err(e) = self.used_last() {
            self.error = format!("{e:#}");
        }
    }

    /// Draws again in 150 ms. The window library takes `request_repaint_after`
    /// for "at once", which kept a processor core busy as long as a viewer ran.
    fn look_again(&self, ctx: &egui::Context) {
        if !self.waiting.swap(true, Relaxed) {
            let (waiting, ctx) = (self.waiting.clone(), ctx.clone());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(150));
                waiting.store(false, Relaxed);
                ctx.request_repaint();
            });
        }
    }
}

impl egui_software_backend::App for Desktop {
    fn ui(&mut self, ui: &mut Ui, _backend: &mut SoftwareBackend) {
        self.draw(ui);
    }
    fn on_exit(&mut self, _: &egui::Context) {
        self.sharing = None;
        self.viewer = None;
    }
}

#[cfg(windows)]
fn detach_launcher_console() {
    // Explorer creates a private console for console-subsystem executables.
    // Leave an existing shell or terminal session untouched.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(ids: *mut u32, length: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut pid = 0;
    // SAFETY: provide space for one process ID. A larger count means the
    // console is shared. FreeConsole detaches only the calling process.
    unsafe {
        if GetConsoleProcessList(&mut pid, 1) == 1 && pid == std::process::id() {
            FreeConsole();
        }
    }
}

pub fn run(link: Option<String>) -> Result<()> {
    #[cfg(windows)]
    detach_launcher_console();
    let picture = window::picture(64)?;
    let settings = SoftwareBackendAppConfiguration::new()
        .inner_size(Some(vec2(window::WIDTH, 270.)))
        .resizable(Some(false))
        .icon(Some(Arc::new(egui::IconData {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
        })))
        .title(Some("BreezeRDP - Remote Desktop".into()));
    egui_software_backend::run_app_with_software_backend(settings, |ctx| {
        look::style(&ctx);
        let mut app = Desktop::default();
        #[cfg(target_os = "macos")]
        if let Ok(last) = trust::config_file("outside.txt").and_then(|path| trust::read(&path))
            && let Ok(port) = port(&last)
        {
            (app.outside, app.outside_port) = (true, port.to_string());
        }
        #[cfg(target_os = "macos")]
        if let Ok(last) = trust::config_file("scale.txt").and_then(|path| trust::read(&path)) {
            let last = last.trim().parse().ok();
            app.scale = last.filter(|s| (100..=300).contains(s));
        }
        #[cfg(target_os = "macos")]
        if let Ok(last) = trust::config_file("udp.txt").and_then(|path| trust::read(&path)) {
            app.udp_too = last.trim() == "yes";
        }
        #[cfg(target_os = "macos")]
        if let Ok(last) = trust::config_file("nla.txt").and_then(|path| trust::read(&path)) {
            app.nla = last.trim() == "yes";
        }
        match trust::config_file("computers.txt").and_then(|path| load(&path)) {
            Ok((list, aside)) => {
                if let Some(last) = list.first() {
                    app.choose(last.clone());
                }
                app.computers = list;
                app.error = aside.map_or(String::new(), |aside| damaged(&aside));
            }
            Err(e) => app.error = format!("{e:#}"),
        }
        if let Some(link) = &link
            && !app.offer(link)
        {
            app.error = "BreezeRDP does not know this kind of link.".into();
        }
        app
    })
    .map_err(|e| anyhow::anyhow!("{e:?}"))
}
