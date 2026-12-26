//! CPU-rendered connection window. The host lives in this process. A viewer
//! owns its own platform event loop and receives its password via a pipe.
use crate::{
    Profile, auth, capture, client,
    host::{self, Control, Status},
    link::{
        dial::State,
        known,
        pair::{self, Link},
    },
    monitors, pictures,
    trust::{self, Doubt, Question, Store},
    vault,
};
use anyhow::{Context, Result, ensure};
use egui::{self, Color32 as Color, RichText as Text, Stroke, Ui, vec2};
use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use egui_winit as _; // Native copy/paste for the local form.
use std::{
    io::{BufRead, BufReader, Write},
    net::{IpAddr, SocketAddr},
    path::Path,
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

const BLUE: Color = Color::from_rgb(28, 85, 211);
const INK: Color = Color::from_rgb(21, 36, 64);
const MUTED: Color = Color::from_rgb(80, 98, 126);
const LINE: Color = Color::from_rgb(205, 215, 230);
const TINT: Color = Color::from_rgb(232, 240, 255);
const GREEN: Color = Color::from_rgb(16, 123, 88);
const RED: Color = Color::from_rgb(179, 42, 52);
const PAPER: Color = Color::from_rgb(246, 249, 253);

const COMPUTER_PORT: &str = "3389";
const SILENT: &str = "Some computers only answer over their own VPN or from networks they know. If another VPN is switched on, it can be the reason: try without it.";
const SHARED_PORT: &str = "3390";

#[derive(Default)]
struct Target {
    /// A desktop shared with BreezeRDP and an invitation, not a computer with
    /// its own Remote Desktop service.
    shared: bool,
    host: String,
    port: String,
    user: String,
    pin: String,
    fixed: bool,
    reconnect: bool,
    /// The clipboard is not shared.
    apart: bool,
    /// Its sound stays off.
    mute: bool,
    /// Full screen covers all monitors.
    all: bool,
    /// Keep pictures between sessions. Not chosen: if its password is saved.
    pictures: Option<bool>,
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
        .context("Enter a port between 1 and 65535")?;
    ensure!(value != 0, "Port zero is unavailable");
    Ok(value)
}

impl Target {
    // Port and user follow the kind of computer, unless they were edited.
    fn set_shared(&mut self, shared: bool) {
        let (old, new) = if shared {
            ((COMPUTER_PORT, ""), (SHARED_PORT, "breeze"))
        } else {
            ((SHARED_PORT, "breeze"), (COMPUTER_PORT, ""))
        };
        if self.port.trim().is_empty() || self.port == old.0 {
            self.port = new.0.into();
        }
        if self.user.trim().is_empty() || self.user == old.1 {
            self.user = new.1.into();
        }
        if !shared {
            self.pin.clear();
        }
        self.shared = shared;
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
        self.port = number.to_string();
        self.pin = auth::format_pin(&pin);
        self.user = "breeze".into();
        self.host = ip.to_string();
        Ok(())
    }

    fn entry(&self) -> String {
        let port = port(&self.port).unwrap_or_default();
        vault::entry(&trust::address(&self.host, port), self.user.trim())
    }

    fn arguments(&self, profile: Profile) -> Result<Vec<String>> {
        let name = self.host.trim();
        ensure!(
            !name.is_empty()
                && name.len() <= 253
                && !name.starts_with('-')
                && (name.parse::<IpAddr>().is_ok()
                    || name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))),
            "Enter a computer name or IP address. Use the separate port field."
        );
        let account = self.user.trim();
        let (domain, user) = account.split_once('\\').unwrap_or(("", account));
        ensure!(!user.is_empty(), "Enter the remote user name.");
        let mut args = vec![
            "connect".into(),
            name.to_string(),
            format!("--port={}", port(&self.port)?),
            format!("--user={user}"),
            format!("--profile={}", profile.label().to_lowercase()),
            "--password-stdin".into(),
        ];
        if !domain.is_empty() {
            args.push(format!("--domain={domain}"));
        }
        if !self.pin.trim().is_empty() {
            let pin = auth::parse_pin(self.pin.trim()).map_err(anyhow::Error::msg)?;
            args.push(format!("--pin={}", auth::format_pin(&pin)));
        }
        if self.reconnect {
            args.push("--reconnect".into());
        }
        if self.fixed {
            args.push("--fixed-size".into());
        }
        if self.apart {
            args.push("--no-clipboard".into());
        }
        if self.mute {
            args.push("--no-sound".into());
        }
        if self.all && !self.shared && !self.fixed && monitors::here().len() > 1 {
            args.push("--all-monitors".into());
        }
        Ok(args)
    }
}

/// One saved computer per line, fields separated by tabs. Never a password.
#[derive(Clone, Debug, PartialEq)]
struct Computer {
    name: String,
    host: String,
    port: u16,
    user: String,
    profile: Profile,
    apart: bool,
    mute: bool,
    pictures: Option<bool>,
    all: bool,
}

const APART: &str = "no clipboard";
const MUTE: &str = "no sound";
const ALL: &str = "all monitors";
const PICTURES: [&str; 2] = ["no pictures", "pictures"];

impl Computer {
    fn parse(line: &str) -> Option<Self> {
        // The fields after these are missing in lines from older versions.
        let fields = line.split('\t').collect::<Vec<_>>();
        let [name, host, port, user, profile, ref rest @ ..] = fields[..] else {
            return None;
        };
        Some(Self {
            name: name.into(),
            host: host.into(),
            port: port.parse().ok()?,
            user: user.into(),
            profile: Profile::ALL.into_iter().find(|p| p.label() == profile)?,
            apart: rest.contains(&APART),
            mute: rest.contains(&MUTE),
            pictures: [false, true]
                .into_iter()
                .find(|on| rest.contains(&PICTURES[usize::from(*on)])),
            all: rest.contains(&ALL),
        })
    }

    fn line(&self) -> String {
        let field = |s: &str| s.replace(char::is_control, " ").trim().to_string();
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            field(&self.name),
            field(&self.host),
            self.port,
            field(&self.user),
            self.profile.label(),
            if self.apart { APART } else { "clipboard" },
            if self.mute { MUTE } else { "sound" },
            self.pictures.map_or("", |on| PICTURES[usize::from(on)]),
            if self.all { ALL } else { "" }
        )
    }
}

/// Puts a newly paired computer in the list. What was saved before stays, also
/// under the same name.
fn paired(list: &mut Vec<Computer>, host: &str, name: &str) {
    if list.iter().any(|c| c.host == host) {
        return;
    }
    let names = std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name} {i}")));
    let free = |n: &String| list.iter().all(|c| c.name != *n);
    let name = names.into_iter().find(free).unwrap_or_default();
    list.push(Computer {
        name,
        host: host.into(),
        port: 3389,
        user: String::new(),
        profile: Profile::Balanced,
        apart: false,
        mute: false,
        pictures: None,
        all: false,
    });
}

fn load_computers(path: &Path) -> Result<Vec<Computer>> {
    let text = trust::read(path)?;
    Ok(text.lines().filter_map(Computer::parse).collect())
}

struct Sharing {
    control: Control,
    events: Receiver<Status>,
    worker: Option<thread::JoinHandle<()>>,
    invitation: String,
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
            && close_window(self.child.id())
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

#[cfg(windows)]
fn close_window(process: u32) -> bool {
    use std::os::windows::process::CommandExt;
    // Without /F this only asks, like the button in the title bar.
    let Ok(program) = crate::native::system_program("taskkill.exe") else {
        return false;
    };
    let mut ask = Command::new(program);
    ask.args(["/PID", &process.to_string()])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ask.status().is_ok_and(|status| status.success())
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Page {
    Connect,
    Share,
    #[cfg(windows)]
    Windows,
}

impl Page {
    const ALL: &'static [(Self, &'static str)] = &[
        (Self::Connect, "Connect"),
        (Self::Share, "Share this desktop"),
        #[cfg(windows)]
        (Self::Windows, "Windows sign-in"),
    ];

    #[cfg(test)]
    fn preview(self) -> &'static str {
        match self {
            Self::Connect => "connect.png",
            Self::Share => "share.png",
            #[cfg(windows)]
            Self::Windows => "windows.png",
        }
    }
}

#[cfg(windows)]
struct Microsoft {
    host: String,
    port: String,
    fullscreen: bool,
    multimon: bool,
}

#[cfg(windows)]
impl Microsoft {
    fn show(&mut self, ui: &mut Ui) -> Option<Result<()>> {
        ui.label(
            Text::new("Remote Desktop Connection")
                .size(19.)
                .strong()
                .color(INK),
        );
        note(
            ui,
            "Connect to a PC that already has Windows Remote Desktop enabled. Windows handles sign-in and reconnects you to your session.",
        );
        ui.add_space(8.);
        let edit = field(
            ui,
            "Windows computer",
            &mut self.host,
            "Name or IP address",
            false,
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        field(ui, "RDP port", &mut self.port, "3389", false);
        ui.add_space(6.);
        if ui
            .checkbox(&mut self.fullscreen, "Start full screen")
            .changed()
            && self.fullscreen
        {
            self.multimon = false;
        }
        if ui
            .checkbox(&mut self.multimon, "Use all monitors")
            .changed()
            && self.multimon
        {
            self.fullscreen = false;
        }
        ui.add_space(6.);
        note(
            ui,
            "Enter your Windows credentials only in Microsoft's prompt. BreezeRDP invitations and sharing passwords are for the Connect tab.",
        );
        if primary(ui, "Open Microsoft Remote Desktop", BLUE) || enter {
            Some(self.launch())
        } else {
            None
        }
    }

    fn launch(&self) -> Result<()> {
        ensure!(
            !self.host.trim().is_empty(),
            "Enter the Windows computer name or IP address."
        );
        crate::native::WindowsClient {
            host: Some(self.host.trim().to_owned()),
            port: port(&self.port)?,
            fullscreen: self.fullscreen,
            multimon: self.multimon,
        }
        .launch()
    }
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
    page: Page,
    #[cfg(windows)]
    microsoft: Microsoft,
    #[cfg(windows)]
    updates: crate::update::Updates,
    profile: Profile,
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
    error: String,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            offered: None,
            adding: None,
            target: Target {
                port: COMPUTER_PORT.into(),
                ..Default::default()
            },
            computers: Vec::new(),
            name: String::new(),
            check: None,
            check_since: Instant::now(),
            question: None,
            address: "127.0.0.1".into(),
            bind_port: SHARED_PORT.into(),
            budget: String::new(),
            control: false,
            page: Page::Connect,
            #[cfg(windows)]
            updates: Default::default(),
            #[cfg(windows)]
            microsoft: Microsoft {
                host: String::new(),
                port: "3389".into(),
                fullscreen: true,
                multimon: false,
            },
            profile: Profile::Balanced,
            secret: Zeroizing::default(),
            keep: false,
            saved: Default::default(),
            sharing: None,
            viewer: None,
            waiting: Arc::default(),
            info: String::new(),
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
            self.page = Page::Connect;
            self.info = format!(
                "Added {}. Now enter your user name and password on that computer.",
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

    fn connect(&mut self) -> Result<()> {
        self.target.import()?;
        self.target.arguments(self.profile)?;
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
        if !self.target.pin.trim().is_empty() {
            return self.open_viewer();
        }
        // Look at the certificate first. The password stays in this window
        // until the computer is trusted. The viewer checks everything again.
        let host = self.target.host.trim().to_string();
        let port = port(&self.target.port)?;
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
        vault::HERE && !self.target.shared && self.target.pictures.unwrap_or(default)
    }

    fn trust(&mut self, question: &Question) -> Result<()> {
        Store::open()?.accept(question)?;
        self.open_viewer()
    }

    fn save_computer(&mut self) -> Result<()> {
        self.target.arguments(self.profile)?;
        let host = self.target.host.trim();
        let name = Some(self.name.trim()).filter(|n| !n.is_empty());
        let saved = Computer {
            name: name.unwrap_or(host).into(),
            host: host.into(),
            port: port(&self.target.port)?,
            user: self.target.user.trim().into(),
            profile: self.profile,
            apart: self.target.apart,
            mute: self.target.mute,
            pictures: self.target.pictures,
            all: self.target.all,
        };
        self.name = saved.name.clone();
        self.store_computers(
            |list| match list.iter_mut().find(|c| c.name == saved.name) {
                Some(old) => *old = saved,
                None => list.push(saved),
            },
        )
    }

    // Read again before writing: another window may have saved something.
    fn store_computers(&mut self, change: impl FnOnce(&mut Vec<Computer>)) -> Result<()> {
        let path = trust::config_file("computers.txt")?;
        let mut list = load_computers(&path)?;
        change(&mut list);
        let text: String = list.iter().map(Computer::line).collect();
        trust::write(&path, &text)?;
        self.computers = list;
        Ok(())
    }

    fn choose(&mut self, computer: Computer) {
        self.target.shared = false;
        self.target.pin.clear();
        self.target.host = computer.host;
        self.target.port = computer.port.to_string();
        self.target.user = computer.user;
        self.target.apart = computer.apart;
        self.target.mute = computer.mute;
        self.target.pictures = computer.pictures;
        self.target.all = computer.all;
        self.profile = computer.profile;
        self.name = computer.name;
        self.keep = false;
        self.secret.zeroize();
        self.error.clear();
        self.info.clear();
    }

    fn open_viewer(&mut self) -> Result<()> {
        let mut args = self.target.arguments(self.profile)?;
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
            self.secret.chars().count() >= 12,
            "Use a new sharing password of at least 12 characters."
        );
        let profile = self.profile;
        let allow = self.control;
        let secret = std::mem::take(&mut self.secret);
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
                    rt.block_on(Box::pin(host::serve(
                        bind,
                        profile,
                        secret.to_string(),
                        allow,
                        limit,
                        lifecycle,
                    )))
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
            peer: None,
            traffic: String::new(),
            stopping: false,
        });
        Ok(())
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
                    Ok(Status::Listening(a, pin)) => {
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
                        self.info = "Sharing stopped. The invitation has expired.".into();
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
                self.control = false;
            }
        }
        if let Some(viewer) = &mut self.viewer {
            let exit = viewer.child.try_wait();
            for line in viewer.output.try_iter() {
                if let Some(message) = line.strip_prefix("Error: ") {
                    self.error = message.to_string();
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
                    self.info = line;
                }
            }
            if let Ok(Some(status)) = exit {
                if !status.success() && self.error.is_empty() {
                    self.error = "The viewer ended unexpectedly.".into();
                }
                self.info = if status.success() {
                    "Viewer closed.".into()
                } else {
                    String::new()
                };
                self.viewer = None;
                self.saved = Default::default();
            }
        }
    }
}
fn button(ui: &mut Ui, label: &str, selected: bool, height: f32) -> bool {
    let (fg, bg, border) = if selected {
        (BLUE, TINT, BLUE)
    } else {
        (MUTED, Color::WHITE, LINE)
    };
    ui.add_sized(
        [ui.available_width(), height],
        egui::Button::new(Text::new(label).size(14.).strong().color(fg))
            .fill(bg)
            .stroke(Stroke::new(1_f32, border))
            .corner_radius(7),
    )
    .clicked()
}

fn primary(ui: &mut Ui, label: &str, color: Color) -> bool {
    ui.add_space(10.);
    ui.add_sized(
        [ui.available_width(), 42.],
        egui::Button::new(Text::new(label).size(16.).strong().color(Color::WHITE))
            .fill(color)
            .stroke(Stroke::NONE)
            .corner_radius(8),
    )
    .clicked()
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, secret: bool) -> egui::Response {
    ui.label(Text::new(label).strong().color(INK));
    ui.add_sized(
        [ui.available_width(), 34.],
        egui::TextEdit::singleline(value)
            .id_salt(label)
            .hint_text(hint)
            .password(secret)
            .char_limit(1024)
            .margin(egui::Margin::symmetric(10, 8)),
    )
}

fn note(ui: &mut Ui, s: &str) {
    ui.label(Text::new(s).size(13.).color(MUTED));
}

impl Desktop {
    fn header(&mut self, ui: &mut Ui, busy: bool) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(42., 42.), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 11, BLUE);
            let xy = |x, y| r.min + vec2(x, y);
            let pen = Stroke::new(2_f32, Color::WHITE);
            p.rect_stroke(
                egui::Rect::from_min_max(xy(8., 10.), xy(34., 28.)),
                3,
                pen,
                egui::StrokeKind::Inside,
            );
            p.line_segment([xy(21., 27.), xy(21., 32.)], pen);
            p.line_segment([xy(15., 32.), xy(27., 32.)], pen);
            p.line_segment([xy(14., 21.), xy(23., 21.)], pen);
            p.line_segment([xy(19., 17.), xy(28., 17.)], pen);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.label(Text::new("BreezeRDP").size(23.).strong().color(INK));
                note(ui, "Remote Desktop");
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                note(ui, concat!("v", env!("CARGO_PKG_VERSION")));
                #[cfg(windows)]
                self.updates.button(ui);
            });
        });
        #[cfg(windows)]
        self.updates.show(ui, busy);
        ui.add_space(14.);
        let old_page = self.page;
        ui.add_enabled_ui(!busy, |ui| {
            ui.columns(Page::ALL.len(), |cols| {
                for (col, &(page, label)) in cols.iter_mut().zip(Page::ALL) {
                    if button(col, label, old_page == page, 37.) {
                        self.page = page;
                    }
                }
            });
        });
        if self.page != old_page {
            self.secret.zeroize();
            self.error.clear();
            self.info.clear();
        }
        ui.add_space(9.);
    }

    fn form(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        if self.page == Page::Windows {
            if let Some(result) = self.microsoft.show(ui) {
                self.info.clear();
                self.error.clear();
                match result {
                    Ok(()) => {
                        self.info =
                            "Microsoft Remote Desktop Connection opened in a separate window."
                                .into()
                    }
                    Err(e) => self.error = e.to_string(),
                }
            }
            return;
        }
        let sharing = self.page == Page::Share;
        let mut submit = false;
        let saved = !sharing && self.password_saved();
        if !sharing {
            self.kinds(ui);
        }
        ui.horizontal_top(|ui| {
            let left = ui.available_width() - 104.;
            ui.allocate_ui_with_layout(
                vec2(left, 0.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if sharing {
                        field(
                            ui,
                            "Listen on",
                            &mut self.address,
                            "Private IPv4 or IPv6 address",
                            false,
                        );
                    } else {
                        let mut shown = self.called(&self.target.host);
                        let edit = field(
                            ui,
                            "Computer",
                            &mut shown,
                            if self.target.shared {
                                "Paste the invitation here"
                            } else {
                                "Name, IP address or link"
                            },
                            false,
                        );
                        if edit.changed() {
                            self.target.host = shown;
                        }
                        if edit.changed() && self.offer(&self.target.host.clone()) {
                            // The question comes with the next drawing.
                        } else if edit.changed()
                            && self.target.host.split_whitespace().count() == 7
                            && self.target.import().is_ok()
                        {
                            self.error.clear();
                            self.info = "Invitation added. Check the pin with the host.".into();
                        }
                    }
                },
            );
            // The far computer alone decides where Link leads.
            let fixed = !sharing && known::is(&self.target.host);
            ui.vertical(|ui| {
                ui.add_enabled_ui(!fixed, |ui| {
                    field(
                        ui,
                        "Port",
                        if sharing {
                            &mut self.bind_port
                        } else {
                            &mut self.target.port
                        },
                        if sharing || self.target.shared {
                            SHARED_PORT
                        } else {
                            COMPUTER_PORT
                        },
                        false,
                    );
                });
            });
        });
        ui.add_space(3.);
        ui.columns(2, |col| {
            if sharing {
                field(
                    &mut col[0],
                    "Bandwidth limit (kbit/s)",
                    &mut self.budget,
                    "Automatic",
                    false,
                );
            } else {
                field(
                    &mut col[0],
                    "User",
                    &mut self.target.user,
                    r"user or DOMAIN\user",
                    false,
                );
            }
            let pw = field(
                &mut col[1],
                if sharing {
                    "New sharing password"
                } else {
                    "Password"
                },
                &mut self.secret,
                if sharing {
                    "At least 12 characters"
                } else if saved {
                    "Saved"
                } else {
                    "Required"
                },
                true,
            );
            submit = pw.lost_focus() && col[1].input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.add_space(3.);
        if sharing {
            note(
                ui,
                "Use a temporary password separate from your computer login.",
            );
            ui.add_space(4.);
            note(
                ui,
                if self
                    .address
                    .trim()
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
                {
                    "This address is for local use or an SSH tunnel. To connect from another device directly, use this computer's private LAN or VPN address."
                } else {
                    "Share your invitation only with a trusted viewer. Your primary display will be visible until you stop sharing."
                },
            );
        } else if self.target.shared {
            field(
                ui,
                "Certificate pin (SHA-256)",
                &mut self.target.pin,
                "Comes with the invitation",
                false,
            );
            note(ui, "Verify the pin with the host before connecting.");
        } else {
            self.saving(ui);
        }
        ui.add_space(5.);
        ui.label(Text::new("Connection profile").strong().color(INK));
        ui.columns(3, |cols| {
            for (ui, p) in cols.iter_mut().zip(Profile::ALL) {
                if button(ui, p.label(), p == self.profile, 33.) {
                    self.profile = p;
                }
            }
        });
        ui.add_space(3.);
        if sharing {
            ui.checkbox(&mut self.control, "Allow mouse and keyboard control");
            note(
                ui,
                if self.control {
                    "The viewer can operate your signed-in desktop."
                } else {
                    "View only. The viewer cannot send input."
                },
            );
        } else {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.target.fixed, "Keep the remote resolution fixed");
                // A desktop shared with BreezeRDP has no clipboard and no sound to offer.
                if !self.target.shared {
                    let mut share = !self.target.apart;
                    ui.checkbox(&mut share, "Share clipboard");
                    self.target.apart = !share;
                    let mut play = !self.target.mute;
                    ui.checkbox(&mut play, "Play sound");
                    self.target.mute = !play;
                }
            });
            ui.horizontal(|ui| {
                // Link always does.
                if !known::is(&self.target.host) {
                    ui.checkbox(
                        &mut self.target.reconnect,
                        "Reconnect after a network interruption",
                    );
                }
                if saved {
                    ui.label("Password saved");
                    if ui.button("Forget").clicked() {
                        let entry = &self.saved.entry;
                        let forgotten = vault::forget(entry).and(pictures::forget(entry));
                        self.after(forgotten);
                    }
                } else if vault::HERE && !self.target.shared {
                    ui.checkbox(&mut self.keep, "Save password");
                }
            });
            if !self.target.shared && monitors::here().len() > 1 {
                ui.add_enabled(
                    !self.target.fixed,
                    egui::Checkbox::new(&mut self.target.all, "Use all monitors in full screen"),
                );
            }
            if vault::HERE && !self.target.shared {
                ui.horizontal(|ui| {
                    let mut keep = self.keeps_pictures();
                    let label = "Keep pictures here for a faster start";
                    let tick = ui.checkbox(&mut keep, label);
                    if tick
                        .on_hover_text("Parts of the desktop, encrypted for your Windows account.")
                        .changed()
                    {
                        self.target.pictures = Some(keep);
                    }
                    if self.saved.pictures && ui.button("Delete").clicked() {
                        self.after(pictures::forget(&self.saved.entry));
                    }
                });
            }
        }
        if primary(ui, if sharing { "Start sharing" } else { "Connect" }, BLUE) || submit {
            self.info.clear();
            self.error.clear();
            if let Err(e) = if sharing {
                self.share()
            } else {
                self.connect()
            } {
                self.error = e.to_string();
            }
        }
    }

    fn kinds(&mut self, ui: &mut Ui) {
        ui.columns(2, |cols| {
            for (ui, (shared, label)) in cols
                .iter_mut()
                .zip([(false, "Computer"), (true, "Shared BreezeRDP desktop")])
            {
                if button(ui, label, self.target.shared == shared, 33.) {
                    self.target.set_shared(shared);
                }
            }
        });
        ui.add_space(3.);
    }

    fn saving(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        let mut result = Ok(());
        ui.label(Text::new("Saved computers").strong().color(INK));
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 34.;
            let known = self.computers.iter().any(|c| c.name == self.name.trim());
            ui.add_enabled_ui(!self.computers.is_empty(), |ui| {
                egui::ComboBox::from_id_salt("saved")
                    .width(150.)
                    .truncate()
                    .selected_text(if known { self.name.trim() } else { "Choose" })
                    .show_ui(ui, |ui| {
                        for computer in &self.computers {
                            let here = computer.name == self.name.trim();
                            if ui.selectable_label(here, &computer.name).clicked() {
                                chosen = Some(computer.clone());
                            }
                        }
                    });
            });
            let edit = egui::TextEdit::singleline(&mut self.name)
                .id_salt("name")
                .hint_text("Name to save this one")
                .char_limit(60)
                .margin(egui::Margin::symmetric(10, 8));
            ui.add_sized([ui.available_width() - 142., 34.], edit);
            if ui
                .add_sized([56., 34.], egui::Button::new("Save"))
                .clicked()
            {
                result = self.save_computer().map(|()| {
                    self.info = "Saved without the password.".into();
                    self.error.clear();
                });
            }
            let remove = egui::Button::new("Remove");
            if ui
                .add_enabled_ui(known, |ui| ui.add_sized([66., 34.], remove))
                .inner
                .clicked()
            {
                let name = std::mem::take(&mut self.name);
                let gone = self.computers.iter().find(|c| c.name == name.trim());
                let entry = gone.map(|c| vault::entry(&trust::address(&c.host, c.port), &c.user));
                let forgotten = entry.map_or(Ok(()), |entry| {
                    vault::forget(&entry).and(pictures::forget(&entry))
                });
                let host = gone.map(|c| c.host.clone()).unwrap_or_default();
                self.saved = Default::default();
                let stored = self.store_computers(|list| list.retain(|c| c.name != name.trim()));
                // The same computer may be saved twice.
                let unpaired = if self.computers.iter().all(|c| c.host != host) {
                    if self.target.host == host && known::is(&host) {
                        self.target.host.clear();
                    }
                    known::forget(&host)
                } else {
                    Ok(())
                };
                result = stored.and(forgotten).and(unpaired);
            }
        });
        if let Some(computer) = chosen {
            self.choose(computer);
        }
        if let Err(e) = result {
            self.error = format!("{e:#}");
        }
    }

    fn ask(&mut self, ui: &mut Ui, question: Question) {
        let color = if question.is_warning() { RED } else { INK };
        let seen = &question.seen.certificate;
        ui.label(Text::new(question.title()).size(20.).strong().color(color));
        let place = question.address.rsplit_once(':').map_or("", |a| a.0);
        let place = if known::is(place) {
            self.called(place)
        } else {
            question.address.clone()
        };
        ui.label(Text::new(place).size(16.).strong());
        ui.add_space(4.);
        for line in question.explain() {
            ui.label(line);
        }
        ui.add_space(6.);
        for (label, value) in [
            ("Name", seen.name.clone()),
            ("Issued by", seen.issuer.clone()),
            ("Valid", format!("{} to {}", seen.from, seen.until)),
        ] {
            ui.label(Text::new(format!("{label}: {value}")).size(13.));
        }
        ui.add_space(4.);
        ui.label(Text::new("Fingerprint (SHA-256)").strong());
        ui.label(Text::new(trust::readable(&seen.pin)).monospace().size(13.));
        if let Doubt::Changed(old) = &question.doubt {
            ui.label(Text::new("Fingerprint you trusted before").strong());
            ui.label(Text::new(trust::readable(old)).monospace().size(13.));
        }
        let trusted = primary(
            ui,
            "Trust this computer",
            if question.is_warning() { RED } else { BLUE },
        );
        ui.add_space(4.);
        if button(ui, "Cancel", false, 36.) {
            self.secret.zeroize();
            self.info = "Not connected. The password was not sent.".into();
        } else if trusted {
            if let Err(e) = self.trust(&question) {
                self.error = format!("{e:#}");
            }
        } else {
            self.question = Some(question);
        }
    }

    fn ask_add(&mut self, ui: &mut Ui, link: Link) {
        ui.label(
            Text::new("Add this computer?")
                .size(20.)
                .strong()
                .color(INK),
        );
        ui.label(Text::new(&link.name).size(16.).strong());
        ui.add_space(4.);
        ui.label("Only go on if you made this link yourself, on that computer. After this you reach it from any network, with your user name and password there.");
        ui.add_space(4.);
        note(ui, &format!("Meeting server: {}", link.server));
        let yes = primary(ui, "Add this computer", BLUE);
        ui.add_space(4.);
        if button(ui, "Cancel", false, 36.) {
            self.info = "Not added.".into();
        } else if yes {
            self.add(link);
        } else {
            self.offered = Some(link);
        }
    }

    fn card(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.available_width());
        if let Some(link) = self.offered.take() {
            self.ask_add(ui, link);
            return;
        }
        if self.adding.is_some() {
            ui.label(Text::new(&self.info).size(20.).strong().color(INK));
            if primary(ui, "Cancel", RED) {
                self.adding = None;
                self.info.clear();
            }
            return;
        }
        if let Some(question) = self.question.take() {
            self.ask(ui, question);
            return;
        }
        if let Some(active) = &mut self.sharing {
            let ready = !active.invitation.is_empty();
            let status = if active.stopping {
                "Stopping sharing"
            } else if !ready {
                "Checking your display"
            } else if active.peer.is_some() {
                "Viewer connected"
            } else {
                "Waiting for a viewer"
            };
            ui.label(Text::new(status).size(20.).strong().color(GREEN));
            ui.label(if self.control {
                "Mouse and keyboard enabled"
            } else {
                "View only"
            });
            if ready {
                ui.add_space(10.);
                ui.label(Text::new("Invitation").strong());
                ui.label(Text::new(&active.invitation).monospace().size(13.));
                if button(ui, "Copy invitation", true, 36.) {
                    ui.ctx().copy_text(active.invitation.clone());
                    self.info = "Invitation copied without the password.".into();
                }
                note(
                    ui,
                    "Paste this into Computer on the other device. Send the password separately.",
                );
                if self
                    .address
                    .trim()
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
                {
                    note(ui, "A remote viewer needs an SSH tunnel for this address.");
                }
            }
            if let Some(peer) = active.peer {
                ui.add_space(10.);
                ui.label(format!("Connected from {}", peer.ip()));
                note(ui, &active.traffic);
            }
            if !active.stopping && primary(ui, "Stop sharing", RED) {
                active.stopping = true;
                active.control.stop();
            }
        } else if self.viewer.is_some() || self.check.is_some() {
            let name = self.called(&self.target.host);
            ui.label(Text::new(name).size(20.).strong().color(INK));
            ui.label(&self.info);
            if self.check.is_some() && self.check_since.elapsed() > Duration::from_secs(4) {
                ui.add_space(6.);
                ui.label(Text::new("No answer yet.").strong());
                note(ui, SILENT);
            }
            if primary(
                ui,
                if self.info == "Desktop ready" || self.info.starts_with("Connected ") {
                    "Disconnect"
                } else {
                    "Cancel"
                },
                RED,
            ) {
                self.viewer = None;
                self.check = None;
                self.info = "Viewer closed.".into();
            }
        } else {
            ui.push_id(self.page, |ui| self.form(ui));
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

    fn draw(&mut self, ui: &mut Ui) {
        self.poll();
        let busy = self.viewer.is_some()
            || self.sharing.is_some()
            || self.check.is_some()
            || self.offered.is_some()
            || self.adding.is_some()
            || self.question.is_some();
        if busy {
            self.look_again(ui.ctx());
        }
        let panel = egui::Frame::new().fill(PAPER).inner_margin(22);
        let card = egui::Frame::new()
            .fill(Color::WHITE)
            .stroke(Stroke::new(1_f32, LINE))
            .inner_margin(19)
            .corner_radius(12);
        egui::CentralPanel::default()
            .frame(panel)
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.header(ui, busy);
                        card.show(ui, |ui| self.card(ui));
                        ui.add_space(5.);
                        if !self.error.is_empty() {
                            ui.label(Text::new(&self.error).color(RED));
                        } else if !self.info.is_empty()
                            && self.viewer.is_none()
                            && self.check.is_none()
                        {
                            ui.label(Text::new(&self.info).color(GREEN));
                        }
                    });
            });
    }
}

fn style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::light());
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(10., 6.);
        s.visuals.override_text_color = Some(INK);
        s.visuals.selection.bg_fill = TINT;
        s.visuals.selection.stroke = Stroke::new(1_f32, BLUE);
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, LINE);
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, BLUE);
        s.visuals.widgets.active.bg_stroke = Stroke::new(1_f32, BLUE);
        s.visuals.extreme_bg_color = PAPER;
        // Blinking would draw without a pause, see `look_again`.
        s.visuals.text_cursor.blink = false;
        s.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        s.text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(14.));
    });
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
    let settings = SoftwareBackendAppConfiguration::new()
        .inner_size(Some(vec2(600., 634.)))
        .min_inner_size(Some(vec2(450., 430.)))
        .title(Some("BreezeRDP - Remote Desktop".into()));
    egui_software_backend::run_app_with_software_backend(settings, |ctx| {
        style(&ctx);
        let mut app = Desktop::default();
        match trust::config_file("computers.txt").and_then(|path| load_computers(&path)) {
            Ok(list) => app.computers = list,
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
#[cfg(test)]
mod tests {
    use super::*;
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
    use iroh_base::SecretKey;

    #[test]
    fn invitation_and_viewer_arguments() {
        let pin = "ab".repeat(32);
        let mut target = Target {
            host: format!("breezerdp connect 127.0.0.1 --port 4488 --pin {pin}"),
            reconnect: true,
            ..Default::default()
        };
        target.import().unwrap();
        assert_eq!(target.pin, pin);
        assert_eq!(target.user, "breeze");
        target.user = r"WORK\alex".into();
        let args = target.arguments(Profile::Slow).unwrap();
        assert_eq!(
            args,
            [
                "connect",
                "127.0.0.1",
                "--port=4488",
                "--user=alex",
                "--profile=slow",
                "--password-stdin",
                "--domain=WORK",
                &format!("--pin={pin}"),
                "--reconnect"
            ]
        );
        target.apart = true;
        let args = target.arguments(Profile::Slow).unwrap();
        assert_eq!(args.last().unwrap(), "--no-clipboard");
        target.mute = true;
        let args = target.arguments(Profile::Slow).unwrap();
        assert_eq!(args.last().unwrap(), "--no-sound");
        target.host.push_str(" --control");
        assert!(target.import().is_err());
        assert!(target.arguments(Profile::Native).is_err());
        for addr in ["0.0.0.0", "203.0.113.1", "--help", "$(test)"] {
            target.host = format!("breezerdp connect {addr} --port 3390 --pin {pin}");
            assert!(target.import().is_err());
        }
    }

    #[test]
    fn port_and_user_follow_the_kind() {
        let mut target = Desktop::default().target;
        assert_eq!((&*target.port, &*target.user), ("3389", ""));
        target.set_shared(true);
        assert_eq!((&*target.port, &*target.user), ("3390", "breeze"));
        target.set_shared(false);
        assert_eq!((&*target.port, &*target.user), ("3389", ""));
        // What a person typed stays.
        target.port = "4000".into();
        target.user = "alex".into();
        target.set_shared(true);
        assert_eq!((&*target.port, &*target.user), ("4000", "alex"));
        let pin = "cd".repeat(32);
        target.shared = false;
        target.host = format!("breezerdp connect 127.0.0.1 --port 3390 --pin {pin}");
        target.import().unwrap();
        assert!(target.shared && target.port == "3390" && target.user == "breeze");
    }

    #[test]
    fn saved_computers_survive_odd_names() {
        let saved = Computer {
            name: "Desk\tat\nwork".into(),
            host: "desk.example".into(),
            port: 3389,
            user: r"WORK\alex".into(),
            profile: Profile::Slow,
            apart: true,
            mute: true,
            pictures: Some(false),
            all: true,
        };
        let line = saved.line();
        assert_eq!(line.lines().count(), 1);
        let back = Computer::parse(line.trim_end_matches('\n')).unwrap();
        assert_eq!(back.name, "Desk at work");
        assert_eq!((back.port, back.profile), (3389, Profile::Slow));
        assert_eq!((back.host, back.user), (saved.host, saved.user));
        assert!(back.apart && back.mute && back.all && back.pictures == Some(false));
        // As version 0.4.0 wrote it: the clipboard is shared.
        let old = Computer::parse("desk\thost\t3389\tuser\tSlow").unwrap();
        assert!(!old.apart && !old.mute && !old.all && old.pictures.is_none());
        assert_eq!(Computer::parse(old.line().trim_end()).unwrap(), old);
        assert!(Computer::parse("desk\thost\tport\tuser\tSlow").is_none());
    }

    #[test]
    fn a_paired_computer_replaces_nothing() {
        let mut list = vec![Computer::parse("Desk\tdesk.example\t3389\tuser\tSlow").unwrap()];
        for (host, name) in [("a.link", "Desk"), ("b.link", "Desk"), ("a.link", "Other")] {
            paired(&mut list, host, name);
        }
        let list: Vec<_> = list.iter().map(|c| (&*c.name, &*c.host)).collect();
        let wanted = [
            ("Desk", "desk.example"),
            ("Desk 2", "a.link"),
            ("Desk 3", "b.link"),
        ];
        assert_eq!(list, wanted);
    }

    #[test]
    fn a_pairing_link_is_only_a_question() {
        let mut app = Desktop::default();
        assert!(!app.offer("desk.example"));
        assert!(app.offer("breezerdp://link/AAAA"));
        assert!(app.offered.is_none() && !app.error.is_empty());
        assert!(app.offer(&crate::link::tests::link("Studio").text()));
        assert!(app.offered.is_some() && app.adding.is_none() && app.error.is_empty());
    }

    #[test]
    fn render_forms_without_gpu() {
        let question = |doubt| Question {
            address: "desk.example:3389".into(),
            seen: trust::Seen {
                certificate: auth::Certificate {
                    pin: [0xa7; 32],
                    name: "CN=desk.example".into(),
                    issuer: "CN=desk.example".into(),
                    from: "2026-01-01".into(),
                    until: "2036-01-01".into(),
                },
                system: false,
                nla: false,
            },
            downgrade: doubt != Doubt::First,
            damaged: false,
            doubt,
        };
        let page = |page| Desktop {
            page,
            ..Default::default()
        };
        let mut views: Vec<(&str, Desktop)> = Page::ALL
            .iter()
            .map(|&(p, _)| (p.preview(), page(p)))
            .collect();
        let mut shared = page(Page::Connect);
        shared.target.set_shared(true);
        views.push(("shared.png", shared));
        for (name, doubt) in [
            ("first.png", Doubt::First),
            ("changed.png", Doubt::Changed([0x3c; 32])),
        ] {
            let mut app = page(Page::Connect);
            app.question = Some(question(doubt));
            views.push((name, app));
        }
        let mut add = page(Page::Connect);
        add.offered = Some(crate::link::tests::link("Studio"));
        views.push(("add.png", add));
        let mut far = page(Page::Connect);
        let host = SecretKey::from_bytes(&[1; 32]).public().to_z32() + ".link";
        paired(&mut far.computers, &host, "Studio");
        far.choose(far.computers[0].clone());
        views.push(("far.png", far));
        let mut waiting = page(Page::Connect);
        waiting.target.host = "desk.example".into();
        waiting.info = "Checking the computer…".into();
        let (_answer, check) = mpsc::channel();
        waiting.check = Some(check);
        waiting.check_since = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        views.push(("waiting.png", waiting));
        for (name, mut app) in views {
            let ctx = egui::Context::default();
            style(&ctx);
            let warning = app.question.as_ref().is_some_and(Question::is_warning);
            let action = if warning || app.check.is_some() {
                RED
            } else {
                BLUE
            };
            let mut pixels = vec![[0u8; 4]; 600 * 634];
            let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Rgba);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(600., 634.),
                    )),
                    ..Default::default()
                };
                let out = ctx.run_ui(input, |ui| app.draw(ui));
                let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
                renderer.render(
                    &mut BufferMutRef::new(&mut pixels, 600, 634),
                    &primitives,
                    &out.textures_delta,
                    out.pixels_per_point,
                );
            }
            // The whole primary action should be on screen at the default size.
            assert!(
                pixels.iter().filter(|p| **p == action.to_array()).count() > 17000,
                "{name}"
            );
            if let Some(dir) = std::env::var_os("BREEZE_TEST_PREVIEWS") {
                let path = std::path::PathBuf::from(dir).join(name);
                xcap::image::save_buffer(
                    path,
                    pixels.as_flattened(),
                    600,
                    634,
                    xcap::image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
    }
}
