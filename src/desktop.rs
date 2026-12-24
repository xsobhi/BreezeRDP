//! CPU-rendered connection window. The host lives in this process. A viewer
//! owns its own platform event loop and receives its password via a pipe.
use crate::{
    Profile, auth, capture,
    host::{self, Control, Status},
};
use anyhow::{Context, Result, ensure};
use egui::{self, Color32 as Color, RichText as Text, Stroke, Ui, vec2};
use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use egui_winit as _; // Native copy/paste for the local form.
use std::{
    io::{BufRead, BufReader, Write},
    net::{IpAddr, SocketAddr},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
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

#[derive(Default)]
struct Target {
    host: String,
    port: String,
    user: String,
    pin: String,
    fixed: bool,
    reconnect: bool,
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
        self.port = number.to_string();
        self.pin = auth::format_pin(&pin);
        self.user = "breeze".into();
        self.host = ip.to_string();
        Ok(())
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
            if self.reconnect {
                args.push("--reconnect".into());
            }
        }
        if self.fixed {
            args.push("--fixed-size".into());
        }
        Ok(args)
    }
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
}
impl Drop for Viewer {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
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
    target: Target,
    address: String,
    bind_port: String,
    budget: String,
    control: bool,
    page: Page,
    #[cfg(windows)]
    microsoft: Microsoft,
    profile: Profile,
    secret: Zeroizing<String>,
    sharing: Option<Sharing>,
    viewer: Option<Viewer>,
    info: String,
    error: String,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            target: Target {
                port: "3390".into(),
                user: "breeze".into(),
                ..Default::default()
            },
            address: "127.0.0.1".into(),
            bind_port: "3390".into(),
            budget: String::new(),
            control: false,
            page: Page::Connect,
            #[cfg(windows)]
            microsoft: Microsoft {
                host: String::new(),
                port: "3389".into(),
                fullscreen: true,
                multimon: false,
            },
            profile: Profile::Balanced,
            secret: Zeroizing::default(),
            sharing: None,
            viewer: None,
            info: String::new(),
            error: String::new(),
        }
    }
}

impl Profile {
    fn label(self) -> &'static str {
        match self {
            Self::Slow => "Slow",
            Self::Balanced => "Balanced",
            Self::Native => "Native",
        }
    }
}

impl Desktop {
    fn connect(&mut self) -> Result<()> {
        self.target.import()?;
        let args = self.target.arguments(self.profile)?;
        ensure!(
            !self.secret.is_empty(),
            "Enter the password for this connection."
        );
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
                {
                    let _ = tx.send(line.chars().take(240).collect());
                }
            }
        });
        let mut viewer = Viewer { child, output };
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
                    self.info = line;
                }
            }
            if let Ok(Some(status)) = exit {
                if !status.success() && self.error.is_empty() {
                    self.error = "Connection failed. Check the host, user and certificate.".into();
                }
                self.info = if status.success() {
                    "Viewer closed.".into()
                } else {
                    String::new()
                };
                self.viewer = None;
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
            });
        });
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
                        let edit = field(
                            ui,
                            "Computer",
                            &mut self.target.host,
                            "Name, IP address or invitation",
                            false,
                        );
                        if edit.changed()
                            && self.target.host.split_whitespace().count() == 7
                            && self.target.import().is_ok()
                        {
                            self.error.clear();
                            self.info = "Invitation added. Check the pin with the host.".into();
                        }
                    }
                },
            );
            ui.vertical(|ui| {
                field(
                    ui,
                    "Port",
                    if sharing {
                        &mut self.bind_port
                    } else {
                        &mut self.target.port
                    },
                    "3390",
                    false,
                );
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
                    r"DOMAIN\user",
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
        } else {
            field(
                ui,
                "Certificate pin (SHA-256)",
                &mut self.target.pin,
                "Leave empty to use system trust",
                false,
            );
            note(ui, "Verify the pin with the host before connecting.");
        }
        ui.add_space(5.);
        ui.label(Text::new("Connection profile").strong().color(INK));
        ui.columns(3, |cols| {
            for (ui, p) in cols
                .iter_mut()
                .zip([Profile::Slow, Profile::Balanced, Profile::Native])
            {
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
            ui.checkbox(&mut self.target.fixed, "Keep the remote resolution fixed");
            let has_pin = !self.target.pin.trim().is_empty();
            if !has_pin {
                self.target.reconnect = false;
            }
            ui.add_enabled(
                has_pin,
                egui::Checkbox::new(
                    &mut self.target.reconnect,
                    "Reconnect after a network interruption (requires a pin)",
                ),
            );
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

    fn card(&mut self, ui: &mut Ui) {
        ui.set_min_width(ui.available_width());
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
        } else if self.viewer.is_some() {
            ui.label(Text::new(&self.target.host).size(20.).strong().color(INK));
            ui.label(&self.info);
            if primary(
                ui,
                if self.info == "Desktop ready" {
                    "Disconnect"
                } else {
                    "Cancel"
                },
                RED,
            ) {
                self.viewer = None;
                self.info = "Viewer closed.".into();
            }
        } else {
            ui.push_id(self.page, |ui| self.form(ui));
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.poll();
        let busy = self.viewer.is_some() || self.sharing.is_some();
        if busy {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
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
                        } else if !self.info.is_empty() && self.viewer.is_none() {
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

pub fn run() -> Result<()> {
    #[cfg(windows)]
    detach_launcher_console();
    let settings = SoftwareBackendAppConfiguration::new()
        .inner_size(Some(vec2(600., 634.)))
        .min_inner_size(Some(vec2(450., 430.)))
        .title(Some("BreezeRDP - Remote Desktop".into()));
    egui_software_backend::run_app_with_software_backend(settings, |ctx| {
        style(&ctx);
        Desktop::default()
    })
    .map_err(|e| anyhow::anyhow!("{e:?}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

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
        target.host.push_str(" --control");
        assert!(target.import().is_err());
        assert!(target.arguments(Profile::Native).is_err());
        for addr in ["0.0.0.0", "203.0.113.1", "--help", "$(test)"] {
            target.host = format!("breezerdp connect {addr} --port 3390 --pin {pin}");
            assert!(target.import().is_err());
        }
    }

    #[test]
    fn render_forms_without_gpu() {
        for &(page, _) in Page::ALL {
            let ctx = egui::Context::default();
            style(&ctx);
            let mut app = Desktop {
                page,
                ..Default::default()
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
            assert!(pixels.iter().filter(|p| **p == BLUE.to_array()).count() > 17000);
            if let Some(dir) = std::env::var_os("BREEZE_TEST_PREVIEWS") {
                let path = std::path::PathBuf::from(dir).join(page.preview());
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
