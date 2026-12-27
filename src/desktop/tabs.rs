//! What "Show options" shows, in the order of Windows' own client.
use super::*;
use egui::{RichText as Text, Stroke};

const TABS: [(Tab, &str); 5] = [
    (Tab::General, "General"),
    (Tab::Display, "Display"),
    (Tab::Local, "Local resources"),
    (Tab::Experience, "Experience"),
    (Tab::Advanced, "Advanced"),
];

/// So that the window keeps its size from tab to tab.
const HEIGHT: f32 = 336.;

const SIZES: [(usize, usize); 11] = [
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

/// From small to full screen, as far as the monitor goes.
pub fn sizes(monitor: (usize, usize)) -> Vec<Start> {
    let fits = |(w, h): &(usize, usize)| *w < monitor.0 && *h < monitor.1;
    let steps = SIZES.into_iter().filter(fits);
    steps
        .map(|(w, h)| Start::Size(w, h))
        .chain([Start::Large, Start::Full])
        .collect()
}

/// Where a saved size is on this monitor. One that is too large counts as the largest.
pub fn step(all: &[Start], now: Start) -> usize {
    all.iter()
        .position(|s| *s == now)
        .unwrap_or_else(|| match now {
            Start::Size(w, _) => all
                .iter()
                .rposition(|s| matches!(s, Start::Size(x, _) if *x <= w))
                .unwrap_or(0),
            _ => 0,
        })
}

impl Desktop {
    pub(super) fn tabs(&mut self, ui: &mut Ui) {
        let line = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.;
            for (tab, label) in TABS {
                let here = self.tab == tab;
                let text = if here {
                    Text::new(label).font(look::strong(14.))
                } else {
                    Text::new(label).color(ui.visuals().weak_text_color())
                };
                let made = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
                made.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, here, label)
                });
                if made.clicked() {
                    self.tab = tab;
                }
                if here || made.has_focus() {
                    let r = made.rect;
                    let pen = Stroke::new(3_f32, ui.visuals().selection.bg_fill);
                    ui.painter().hline(r.x_range(), r.bottom() + 7., pen);
                }
            }
        });
        let r = line.response.rect;
        let pen = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter()
            .hline(ui.max_rect().x_range(), r.bottom() + 8., pen);
        ui.add_space(12.);
        ui.vertical(|ui| {
            ui.set_min_height(HEIGHT);
            ui.push_id(self.tab as u8, |ui| match self.tab {
                Tab::General => self.general(ui),
                Tab::Display => self.display(ui),
                Tab::Local => self.local(ui),
                Tab::Experience => self.experience(ui),
                Tab::Advanced => self.advanced(ui),
            });
        });
    }

    fn general(&mut self, ui: &mut Ui) {
        look::group(ui, "Sign-in", |ui| {
            look::row(ui, "Computer:", |ui| self.computer(ui));
            let user = &mut self.target.user;
            let edit = look::row(ui, "User name:", |ui| {
                look::edit(ui, "user", user, r"user or DOMAIN\user", false)
            });
            self.left |= edit.lost_focus();
            self.credentials(ui);
            self.keeping(ui);
        });
        look::group(ui, "Connection settings", |ui| {
            let known = self.computers.iter().any(|c| c.name == self.name);
            look::note(
                ui,
                if known {
                    format!(
                        "Saved as {}. All tabs are saved, never the password.",
                        self.name
                    )
                } else {
                    "Save the choices on all tabs for this computer, without the password.".into()
                },
            );
            self.saving(ui);
        });
    }

    /// The password of the computer in the form: save it or forget it.
    pub(super) fn keeping(&mut self, ui: &mut Ui) {
        if !vault::HERE || self.target.shared {
            return;
        }
        if self.password_saved() {
            ui.horizontal(|ui| {
                ui.label("The password is saved in Windows.");
                if look::button(ui, "Forget", 0.).clicked() {
                    let entry = &self.saved.entry;
                    let forgotten = vault::forget(entry).and(pictures::forget(entry));
                    self.after(forgotten);
                }
            });
        } else {
            look::check(ui, &mut self.keep, "Save the password");
        }
    }

    fn saving(&mut self, ui: &mut Ui) {
        let mut result = Ok(());
        if let Some(mut name) = self.naming.take() {
            let mut done = false;
            ui.horizontal(|ui| {
                let size = vec2(ui.available_width() - 190., 32.);
                let edit = ui
                    .allocate_ui(size, |ui| look::edit(ui, "name", &mut name, "Name", false))
                    .inner;
                if std::mem::take(&mut self.focus) {
                    edit.request_focus();
                }
                // Enter belongs to this box here, not to "Connect".
                let enter = edit.lost_focus()
                    && ui.input_mut(|i| i.consume_key(Default::default(), egui::Key::Enter));
                let there = self.computers.iter().any(|c| c.name == name.trim());
                let label = if there { "Replace" } else { "Save" };
                if look::button(ui, label, 86.).clicked() || enter {
                    self.name = name.trim().into();
                    result = self.save_computer();
                    done = true;
                }
                done |= look::button(ui, "Cancel", 86.).clicked();
            });
            if !done {
                self.naming = Some(name);
            }
        } else {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.target.shared, |ui| {
                    if look::button(ui, "Save", 96.).clicked() {
                        result = self.save_computer();
                    }
                    if look::button(ui, "Save as…", 96.).clicked() {
                        self.naming = Some(String::new());
                        self.focus = true;
                    }
                });
                if look::button(ui, "Open…", 96.).clicked() {
                    self.turn(Page::Saved);
                }
            });
        }
        if let Err(e) = result {
            self.error = format!("{e:#}");
        }
    }

    fn display(&mut self, ui: &mut Ui) {
        let here = monitors::here();
        let size = |m: &monitors::Place| ((m[2] - m[0]) as usize, (m[3] - m[1]) as usize);
        let chosen = &mut self.target.choices;
        let monitor = chosen.monitor.map_or(0, |n| n.saturating_sub(1));
        let monitor = here.get(monitor).or(here.first());
        let all = sizes(monitor.map_or((1920, 1080), size));
        look::group(ui, "Size of the window", |ui| {
            look::note(
                ui,
                "Move the slider all the way to the right for full screen.",
            );
            let mut at = step(&all, chosen.start);
            ui.horizontal(|ui| {
                ui.label("Small");
                ui.spacing_mut().slider_width = ui.available_width() - 60.;
                let slider = egui::Slider::new(&mut at, 0..=all.len() - 1).show_value(false);
                if ui.add(slider).changed() {
                    chosen.start = all[at];
                }
                ui.label("Large");
            });
            let words = match all[at] {
                Start::Size(w, h) => format!("{w} by {h} pixels"),
                Start::Large => "As large as the screen allows".into(),
                Start::Full => "Full screen".into(),
            };
            ui.vertical_centered(|ui| ui.label(Text::new(words).font(look::strong(14.))));
        });
        look::group(ui, "Monitors", |ui| {
            if here.len() > 1 {
                let mut names = vec![(None, "The main monitor".to_string())];
                for (n, m) in here.iter().enumerate().skip(1) {
                    let (w, h) = size(m);
                    names.push((Some(n + 1), format!("Monitor {} ({w} by {h})", n + 1)));
                }
                look::row(ui, "Start on:", |ui| {
                    look::choose(ui, "monitor", &mut chosen.monitor, &names);
                });
            }
            let can = here.len() > 1 && !chosen.fixed && !self.target.shared;
            ui.add_enabled_ui(can, |ui| {
                look::check(ui, &mut chosen.all, "Use all my monitors in full screen");
            });
        });
        look::group(ui, "Resolution", |ui| {
            let label = "Keep it when the size of the window changes";
            look::check(ui, &mut chosen.fixed, label);
            look::note(ui, "Otherwise the other computer follows the window.");
        });
    }

    fn local(&mut self, ui: &mut Ui) {
        let chosen = &mut self.target.choices;
        if self.target.shared {
            look::note(
                ui,
                "A desktop shared with BreezeRDP has no sound and no clipboard.",
            );
        }
        ui.add_enabled_ui(!self.target.shared, |ui| {
            look::group(ui, "Sound of the other computer", |ui| {
                let names = [(false, "Play on this computer"), (true, "Do not play")];
                let names = names.map(|(v, n)| (v, n.to_string()));
                look::choose(ui, "sound", &mut chosen.mute, &names);
            });
        });
        look::group(ui, "Keyboard", |ui| {
            look::note(ui, "Alt+Tab, the Windows key and the like work:");
            let names = [
                (KeysGo::FullScreen, "On the other computer in full screen"),
                (KeysGo::Always, "Always on the other computer"),
                (KeysGo::Never, "On this computer"),
            ];
            let names = names.map(|(v, n)| (v, n.to_string()));
            look::choose(ui, "keys", &mut chosen.keys, &names);
        });
        ui.add_enabled_ui(!self.target.shared, |ui| {
            look::group(ui, "Devices and files", |ui| {
                let mut share = !chosen.apart;
                look::check(ui, &mut share, "Clipboard");
                chosen.apart = !share;
                look::note(
                    ui,
                    "Text, pictures and files go both ways with copy and paste. Drives, printers and the microphone are not passed on.",
                );
            });
        });
    }

    fn experience(&mut self, ui: &mut Ui) {
        let shared = self.target.shared;
        look::group(ui, "Speed of the connection", |ui| {
            let chosen = &mut self.target.choices;
            let mut speed = (chosen.profile, chosen.saver);
            let names = [
                ((Profile::Slow, true), "Mobile or metered: least data"),
                ((Profile::Slow, false), "Slow line"),
                ((Profile::Balanced, false), "Broadband"),
                ((Profile::Native, false), "Local network"),
            ];
            let names = names.map(|(v, n)| (v, n.to_string()));
            look::choose(ui, "speed", &mut speed, &names);
            if speed != (chosen.profile, chosen.saver) {
                chosen.profile = speed.0;
                if chosen.saver != speed.1 {
                    chosen.saver = speed.1;
                    chosen.mute = speed.1;
                }
            }
            look::note(ui, "This sets the picture and the data saver below.");
        });
        look::group(ui, "Picture and data", |ui| {
            let chosen = &mut self.target.choices;
            let names = Profile::ALL.map(|p| {
                let width = match p {
                    Profile::Native => "every pixel".into(),
                    _ => format!("up to {} pixels wide", p.width()),
                };
                (p, format!("{}: {width}", p.label()))
            });
            look::row(ui, "Picture:", |ui| {
                look::choose(ui, "picture", &mut chosen.profile, &names);
            });
            ui.add_enabled_ui(!shared, |ui| {
                let saver = look::check(ui, &mut chosen.saver, "Data saver");
                let about = "At most 10 pictures a second, no wallpaper, animations or sound.";
                if saver.on_hover_text(about).changed() {
                    chosen.mute = chosen.saver;
                }
            });
            // Link always does.
            if !known::is(&self.target.host) {
                let label = "Reconnect if the connection is dropped";
                look::check(ui, &mut chosen.reconnect, label);
            }
            if vault::HERE && !shared {
                self.password_saved();
                ui.horizontal(|ui| {
                    let mut keep = self.keeps_pictures();
                    let label = "Keep pictures here for a faster start";
                    let tick = look::check(ui, &mut keep, label);
                    let about = "Parts of the desktop, encrypted for your Windows account.";
                    if tick.on_hover_text(about).changed() {
                        self.target.choices.pictures = Some(keep);
                    }
                    if self.saved.pictures && look::button(ui, "Delete", 0.).clicked() {
                        self.after(pictures::forget(&self.saved.entry));
                    }
                });
            }
        });
    }

    fn advanced(&mut self, ui: &mut Ui) {
        look::group(ui, "Is it the right computer?", |ui| {
            look::note(
                ui,
                "BreezeRDP asks once if Windows does not trust the certificate of a computer, and warns when it changes. The password is sent only after that.",
            );
        });
        look::group(ui, "Shared with BreezeRDP", |ui| {
            let mut shared = self.target.shared;
            let label = "The other computer shares its desktop with BreezeRDP";
            if look::check(ui, &mut shared, label).changed() {
                self.target.set_shared(shared);
            }
            if shared {
                let pin = &mut self.target.pin;
                let edit = look::row(ui, "Pin:", |ui| {
                    look::edit(ui, "pin", pin, "Comes with the invitation", false)
                });
                self.left |= edit.lost_focus();
                look::note(
                    ui,
                    "Compare the pin with the other person before you connect.",
                );
            } else {
                look::note(ui, "Or paste the whole invitation as the computer.");
            }
        });
        look::group(ui, "Test", |ui| {
            ui.add_enabled_ui(!self.target.shared, |ui| {
                let label = "Take the picture over UDP";
                look::check(ui, &mut self.target.choices.udp, label);
            });
            look::note(ui, "Can stop within seconds with Windows 11. Off is safe.");
        });
        #[cfg(windows)]
        look::group(ui, "Windows' own program", |ui| {
            // It cannot find a paired computer.
            let can = !known::is(&self.target.host);
            let button = |ui: &mut Ui| look::button(ui, "Open in Remote Desktop Connection", 0.);
            if ui.add_enabled_ui(can, button).inner.clicked() {
                self.error.clear();
                self.info = "Remote Desktop Connection opened. It asks for the password.".into();
                if let Err(e) = self.microsoft() {
                    self.error = e.to_string();
                }
            }
        });
    }

    #[cfg(windows)]
    fn microsoft(&self) -> Result<()> {
        let (host, port) = self.target.place()?;
        let chosen = &self.target.choices;
        crate::native::WindowsClient {
            host: Some(host),
            port,
            fullscreen: chosen.start == Start::Full && !chosen.all,
            multimon: chosen.all,
        }
        .launch()
    }
}
