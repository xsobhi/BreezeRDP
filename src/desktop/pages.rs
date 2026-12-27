//! What the window shows instead of the computer: the password, the list of
//! computers, a question, a running session, sharing, help.
use super::*;
use crate::trust::Doubt;
use egui::{RichText as Text, Stroke};

/// "user at computer"
pub fn place(c: &Computer) -> String {
    if known::is(&c.host) {
        // Its address is a key of 52 letters.
        return format!("{} on a paired computer", c.user);
    }
    format!("{} at {}", c.user, typed(&c.host, c.port, COMPUTER_PORT))
}

fn head(ui: &mut Ui, text: &str) {
    ui.label(Text::new(text).font(look::strong(18.)));
}

pub fn pairing(ui: &mut Ui, link: &Link) {
    head(ui, "Add this computer?");
    look::title(ui, &link.name);
    ui.label("Only go on if you made this link yourself, on that computer. After this you reach it from any network, with your user name and password there.");
    look::note(ui, format!("Meeting server: {}", link.server));
}

pub fn certificate(ui: &mut Ui, question: &Question, place: &str) {
    let color = if question.is_warning() {
        ui.visuals().error_fg_color
    } else {
        ui.visuals().text_color()
    };
    let title = Text::new(question.title()).font(look::strong(18.));
    ui.label(title.color(color));
    look::title(ui, place);
    for line in question.explain() {
        ui.label(line);
    }
    let seen = &question.seen.certificate;
    look::note(ui, format!("Name: {}", seen.name));
    look::note(ui, format!("Issued by: {}", seen.issuer));
    look::note(ui, format!("Valid: {} to {}", seen.from, seen.until));
    let print = |ui: &mut Ui, name: &str, pin| {
        look::title(ui, name);
        ui.label(Text::new(trust::readable(pin)).monospace().size(12.));
    };
    print(ui, "Fingerprint (SHA-256)", &seen.pin);
    if let Doubt::Changed(old) = &question.doubt {
        print(ui, "Fingerprint you trusted before", old);
    }
}

pub fn help(ui: &mut Ui) {
    head(ui, "Help");
    for (keys, what) in [
        ("Ctrl+Alt+Break", "Full screen on and off. F11 turns it on."),
        ("Ctrl+Alt+End", "Ctrl+Alt+Del on the other computer"),
        (
            "Top edge, middle",
            "The bar with Minimize and Close in full screen",
        ),
    ] {
        look::title(ui, keys);
        look::note(ui, what);
    }
    ui.add_space(4.);
    ui.label(concat!("BreezeRDP ", env!("CARGO_PKG_VERSION")));
    look::note(
        ui,
        "Free software under the MIT License. github.com/xsobhi/BreezeRDP",
    );
}

impl Desktop {
    /// Asked for after "Connect", as Windows does it.
    pub(super) fn password(&mut self, ui: &mut Ui) {
        head(ui, "Enter your password");
        let host = self.called(self.target.host.trim());
        look::note(ui, format!("It will be used to connect to {host}."));
        let first = std::mem::take(&mut self.focus);
        let user = &mut self.target.user;
        let empty = user.is_empty();
        let name = look::row(ui, "User name:", |ui| {
            look::edit(ui, "user", user, r"user or DOMAIN\user", false)
        });
        let secret = &mut self.secret;
        let password = look::row(ui, "Password:", |ui| {
            look::edit(ui, "password", secret, "", true)
        });
        if first {
            if empty { &name } else { &password }.request_focus();
        }
        self.left |= password.lost_focus() || name.lost_focus();
        self.keeping(ui);
    }

    pub(super) fn list(&mut self, ui: &mut Ui) {
        head(ui, "Saved computers");
        if self.computers.is_empty() {
            look::note(ui, "None yet. Show options, choose, then Save.");
        }
        let (mut open, mut gone) = (None, None);
        let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
        for computer in &self.computers {
            let card = egui::Frame::new()
                .stroke(Stroke::new(1_f32, line))
                .corner_radius(4)
                .inner_margin(10);
            card.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let size = vec2(ui.available_width() - 180., 40.);
                    ui.allocate_ui(size, |ui| {
                        ui.set_min_width(size.x);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.;
                            let name = Text::new(&computer.name).font(look::strong(14.));
                            ui.add(egui::Label::new(name).truncate());
                            let color = ui.visuals().weak_text_color();
                            let place = Text::new(place(computer)).size(look::SMALL).color(color);
                            ui.add(egui::Label::new(place).truncate());
                        });
                    });
                    if look::button(ui, "Open", 76.).clicked() {
                        open = Some(computer.clone());
                    }
                    if look::button(ui, "Remove", 76.).clicked() {
                        gone = Some(computer.clone());
                    }
                });
            });
        }
        if let Some(computer) = open {
            self.choose(computer);
            self.page = Page::Main;
        }
        if let Some(computer) = gone {
            self.error.clear();
            if let Err(e) = self.remove_computer(&computer) {
                self.error = format!("{e:#}");
            }
        }
    }

    /// While the viewer starts and runs.
    pub(super) fn session(&mut self, ui: &mut Ui) {
        head(ui, &self.called(self.target.host.trim()));
        ui.label(&self.info);
        if self.viewer.is_some() {
            look::note(ui, &self.used);
        }
        if self.check.is_some() && self.check_since.elapsed() > Duration::from_secs(4) {
            look::title(ui, "No answer yet.");
            look::note(ui, SILENT);
        }
    }

    pub(super) fn shared_now(&mut self, ui: &mut Ui) {
        let Some(active) = &self.sharing else { return };
        let ready = !active.invitation.is_empty();
        head(
            ui,
            if active.stopping {
                "Stopping sharing"
            } else if !ready {
                "Checking your display"
            } else if active.peer.is_some() {
                "Viewer connected"
            } else {
                "Waiting for a viewer"
            },
        );
        ui.label(if self.control {
            "Mouse and keyboard enabled"
        } else {
            "View only"
        });
        if ready && self.account {
            look::title(ui, "Computer");
            ui.label(Text::new(&active.invitation).monospace());
            match &active.outside {
                Some(Ok(at)) => {
                    look::title(ui, "Computer, from outside");
                    ui.label(Text::new(at.to_string()).monospace());
                }
                Some(Err(e)) => {
                    let color = ui.visuals().error_fg_color;
                    ui.label(Text::new(format!("Not open from outside. {e}")).color(color));
                }
                None if self.outside => look::note(ui, "Asking the router to open the port…"),
                None => {}
            }
            look::title(ui, "User name");
            ui.label(Text::new(own_name()).monospace());
            look::title(ui, "Password");
            ui.label("The one of that user on this Mac");
            look::title(ui, "Fingerprint of the certificate (SHA-256)");
            if let Ok(pin) = crate::auth::parse_pin(&active.pin) {
                ui.label(Text::new(trust::readable(&pin)).monospace().size(12.));
            }
            look::title(ui, "The same for Windows (thumbprint, SHA-1)");
            ui.label(Text::new(&active.thumb).monospace().size(12.));
            look::note(ui, "The other device asks about it the first time.");
        } else if ready {
            look::title(ui, "Invitation");
            ui.label(Text::new(&active.invitation).monospace().size(12.));
            if look::button(ui, "Copy invitation", 0.).clicked() {
                ui.ctx().copy_text(active.invitation.clone());
                self.info = "Invitation copied without the password.".into();
            }
            look::note(
                ui,
                "Paste this as the computer on the other device. Send the password separately.",
            );
            if self.local_only() {
                look::note(ui, "A remote viewer needs an SSH tunnel for this address.");
            }
        }
        if let Some(peer) = active.peer {
            ui.label(format!("Connected from {}", peer.ip()));
            look::note(ui, &active.traffic);
        }
    }

    fn local_only(&self) -> bool {
        let address = self.address.trim().parse::<IpAddr>();
        address.is_ok_and(|ip| ip.is_loopback())
    }

    pub(super) fn share_form(&mut self, ui: &mut Ui) {
        head(ui, "Share this computer");
        look::note(
            ui,
            if self.local_only() {
                "This address is for local use or an SSH tunnel. To connect from another device directly, use this computer's private LAN or VPN address."
            } else if self.account {
                "Whoever knows your password on this Mac can sign in from your network, and from outside only at an address in allowed.txt. Your primary display will be visible until you stop sharing."
            } else {
                "Share your invitation only with a trusted viewer. Your primary display will be visible until you stop sharing."
            },
        );
        let first = std::mem::take(&mut self.focus);
        if cfg!(target_os = "macos") {
            let text = format!("Sign in as {} with this Mac's password", own_name());
            if look::check(ui, &mut self.account, &text).changed() && !self.account {
                // A guest gets that only on purpose.
                self.control = false;
            }
        }
        let account = self.account;
        for (n, (label, value, hint, secret)) in [
            (
                "Address:",
                &mut self.address,
                "Private IPv4 or IPv6 address",
                false,
            ),
            ("Port:", &mut self.bind_port, "3390", false),
            (
                "Password:",
                &mut *self.secret,
                "New, at least 12 characters",
                true,
            ),
            ("Limit:", &mut self.budget, "Automatic, or kbit/s", false),
        ]
        .into_iter()
        .filter(|row| !(row.3 && account))
        .enumerate()
        {
            let edit = look::row(ui, label, |ui| look::edit(ui, label, value, hint, secret));
            if first && n == 0 {
                edit.request_focus();
            }
            self.left |= edit.lost_focus();
        }
        if cfg!(target_os = "macos") && account {
            look::check(
                ui,
                &mut self.nla,
                "Let Remote Desktop ask for the password first",
            );
            if self.nla {
                look::note(
                    ui,
                    "From the second sign-in on. Until you switch it off, a hash of your password stays in the keychain of this Mac.",
                );
            }
            look::check(
                ui,
                &mut self.outside,
                "Open a port at the router, for outside",
            );
            if self.outside {
                let port = &mut self.outside_port;
                let edit = look::row(ui, "Outside:", |ui| {
                    look::edit(ui, "outside", port, "53390", false)
                });
                self.left |= edit.lost_focus();
                #[cfg(target_os = "macos")]
                let short = crate::mac::user::short_too();
                #[cfg(not(target_os = "macos"))]
                let short = false;
                look::note(
                    ui,
                    if short {
                        "The router needs UPnP. The port closes when sharing stops. Careful: short passwords work from outside too, because of the file short-password-outside.txt."
                    } else {
                        "The router needs UPnP. The port closes when sharing stops. From outside your password needs 8 characters or more."
                    },
                );
            }
        }
        let names = Profile::ALL.map(|p| (p, p.label().to_string()));
        look::row(ui, "Picture:", |ui| {
            look::choose(ui, "quality", &mut self.profile, &names);
        });
        if cfg!(target_os = "macos") {
            let mut sizes = vec![(None, "As it is".to_string())];
            sizes.extend([100, 125, 150, 175, 200].map(|s| (Some(s), format!("{s} %"))));
            if self
                .scale
                .is_some_and(|s| !sizes.iter().any(|(n, _)| *n == Some(s)))
            {
                sizes.extend(self.scale.map(|s| (Some(s), format!("{s} %"))));
            }
            look::row(ui, "Scale:", |ui| {
                look::choose(ui, "scale", &mut self.scale, &sizes);
            });
            if self.scale.is_some() {
                look::note(
                    ui,
                    "A sharp screen of its own while you share. For a Mac without a monitor.",
                );
            }
        }
        if cfg!(target_os = "macos") {
            look::check(
                ui,
                &mut self.udp_too,
                "Offer UDP too, for lines that lose packets",
            );
        }
        look::check(ui, &mut self.control, "Allow mouse and keyboard control");
        look::note(
            ui,
            if self.control {
                "The viewer can operate your signed-in desktop."
            } else {
                "View only. The viewer cannot send input."
            },
        );
    }
}
