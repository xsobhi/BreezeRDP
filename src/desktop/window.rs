//! The start window, laid out like Windows' Remote Desktop Connection: a band
//! with the name, the computer, and a foot with the buttons. "Show options"
//! puts the tabs in the middle.
use super::*;
use egui::{Key, Layout, Rect, RichText as Text, Stroke, pos2};

pub const WIDTH: f32 = 460.;
const SIDE: f32 = 20.;

/// The program's icon with this many pixels on a side.
pub fn picture(size: u32) -> Result<xcap::image::RgbaImage> {
    use xcap::image;
    let all = image::load_from_memory(include_bytes!("../../packaging/icon.png"))?;
    let filter = image::imageops::FilterType::Lanczos3;
    Ok(image::imageops::resize(&all, size, size, filter))
}

pub fn arrow(ui: &Ui, middle: egui::Pos2, up: bool) {
    let y = if up { -2.5 } else { 2.5 };
    let pen = Stroke::new(1.3_f32, ui.visuals().text_color());
    let at = |x: f32, y: f32| middle + vec2(x, y);
    let points = vec![at(-5., -y), at(0., y), at(5., -y)];
    ui.painter().line(points, pen);
}

impl Desktop {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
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
        if ui.input(|i| i.viewport().focused != Some(false) && i.pointer.any_pressed()) {
            look::accent(ui.ctx());
        }
        self.left = false;
        ui.spacing_mut().item_spacing.y = 0.;
        let v = ui.visuals().clone();
        let edge = Stroke::new(1_f32, v.widgets.noninteractive.bg_stroke.color);
        let part = |fill, side: f32, end: i8| {
            let margin = egui::Margin::symmetric(side as i8, end);
            egui::Frame::new().fill(fill).inner_margin(margin)
        };
        // Name and buttons stay in sight on a small screen, the middle scrolls.
        let band = egui::Panel::top("band")
            .frame(part(v.faint_bg_color, SIDE, 14))
            .show_separator_line(false)
            .show_inside(ui, |ui| self.band(ui, busy));
        let foot = egui::Panel::bottom("foot")
            .frame(part(v.faint_bg_color, SIDE, 16))
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                let size = vec2(ui.available_width(), 32.);
                let right = Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, right, |ui| self.foot(ui));
            });
        let middle = egui::CentralPanel::default()
            .frame(part(v.panel_fill, 0., 0))
            .show_inside(ui, |ui| {
                let scroll = egui::ScrollArea::vertical().auto_shrink(false);
                scroll.show(ui, |ui| {
                    part(v.panel_fill, SIDE, SIDE as i8).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.;
                        ui.set_width(WIDTH - 2. * SIDE);
                        #[cfg(windows)]
                        self.updates.show(ui, busy);
                        self.body(ui);
                        self.messages(ui);
                    });
                })
            });
        // After the text boxes, which let go of the keyboard at Enter.
        if !busy && self.enter(ui) {
            match self.page {
                Page::Main => self.act(Self::go),
                Page::Password => self.act(Self::connect),
                Page::Share => self.act(Self::share),
                Page::Saved | Page::Help => self.turn(Page::Main),
            }
        }
        let (band, foot) = (band.response.rect, foot.response.rect);
        ui.painter().hline(band.x_range(), band.bottom(), edge);
        ui.painter().hline(foot.x_range(), foot.top(), edge);
        let middle = middle.inner.content_size.y;
        self.fit(ui, (band.height() + middle + foot.height()).ceil());
    }

    /// The window is as high as what it shows.
    fn fit(&mut self, ui: &Ui, height: f32) {
        let room = monitors::here().first().map(|m| m[3] - m[1]);
        // Title bar and taskbar stay in sight.
        let most = room.map(|r| r as f32 / ui.ctx().pixels_per_point() - 90.);
        let height = most.map_or(height, |most| height.min(most));
        if self.height != height {
            #[cfg(windows)]
            if self.height == 0. {
                crate::shell::icon_here();
            }
            self.height = height;
            let size = egui::ViewportCommand::InnerSize(vec2(WIDTH, height));
            ui.ctx().send_viewport_cmd(size);
        }
    }

    fn band(&mut self, ui: &mut Ui, busy: bool) {
        ui.horizontal(|ui| {
            let size = (40. * ui.ctx().pixels_per_point()).round() as u32;
            let fresh = |icon: &egui::TextureHandle| icon.size()[0] == size as usize;
            if !self.icon.as_ref().is_some_and(fresh)
                && let Ok(p) = picture(size)
            {
                let side = [size as usize; 2];
                let image = egui::ColorImage::from_rgba_unmultiplied(side, p.as_raw());
                self.icon = Some(ui.ctx().load_texture("icon", image, Default::default()));
            }
            let (area, _) = ui.allocate_exact_size(vec2(40., 40.), egui::Sense::hover());
            if let Some(icon) = &self.icon {
                let whole = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
                let white = egui::Color32::WHITE;
                ui.painter().image(icon.id(), area, whole, white);
            }
            ui.add_space(6.);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.label(Text::new("BreezeRDP").font(look::strong(20.)));
                look::note(ui, "Remote desktop");
            });
            let right = Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| self.more(ui, busy));
        });
    }

    fn more(&mut self, ui: &mut Ui, busy: bool) {
        let more = look::quiet(ui, "More      ");
        arrow(ui, more.rect.right_center() - vec2(18., -1.), false);
        egui::Popup::menu(&more).width(190.).show(|ui| {
            look::roomy(ui);
            ui.add_enabled_ui(!busy, |ui| {
                for (page, label) in [
                    (Page::Saved, "Saved computers"),
                    (Page::Share, "Share this computer"),
                    (Page::Help, "Help and version"),
                ] {
                    if ui.button(label).clicked() {
                        self.turn(page);
                    }
                }
            });
            #[cfg(windows)]
            self.updates.button(ui);
        });
    }

    pub(super) fn turn(&mut self, page: Page) {
        self.page = page;
        self.focus = true;
        self.secret.zeroize();
        self.error.clear();
        self.info.clear();
    }

    fn body(&mut self, ui: &mut Ui) {
        if let Some(link) = &self.offered {
            pages::pairing(ui, link);
        } else if self.adding.is_some() {
            ui.label(Text::new(&self.info).font(look::strong(18.)));
        } else if let Some(question) = &self.question {
            // A paired computer has a key for an address.
            let address = &question.address;
            let host = address.rsplit_once(':').map_or("", |a| a.0);
            let place = if known::is(host) {
                self.called(host)
            } else {
                address.clone()
            };
            pages::certificate(ui, question, &place);
        } else if self.sharing.is_some() {
            self.shared_now(ui);
        } else if self.viewer.is_some() || self.check.is_some() {
            self.session(ui);
        } else {
            match self.page {
                Page::Main if self.options => self.tabs(ui),
                Page::Main => self.short(ui),
                Page::Password => self.password(ui),
                Page::Saved => self.list(ui),
                Page::Share => self.share_form(ui),
                Page::Help => pages::help(ui),
            }
        }
    }

    /// Without the options: the computer, and who signs in.
    fn short(&mut self, ui: &mut Ui) {
        look::row(ui, "Computer:", |ui| self.computer(ui));
        let user = self.target.user.trim();
        let user = if user.is_empty() {
            "None specified"
        } else {
            user
        };
        look::row(ui, "User name:", |ui| {
            ui.set_min_height(32.);
            ui.horizontal_centered(|ui| ui.label(user));
        });
        self.credentials(ui);
    }

    pub(super) fn credentials(&mut self, ui: &mut Ui) {
        let saved = self.password_saved();
        let line = if saved {
            "The saved password will be used to connect."
        } else if self.target.shared {
            "You will be asked for the sharing password when you connect."
        } else {
            "You will be asked for your password when you connect."
        };
        look::note(ui, line);
    }

    /// A text box with the saved computers behind its arrow.
    pub(super) fn computer(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let size = vec2(width - 40., 32.);
            let hint = "Name, IP address or link";
            let mut shown = self.called(&self.target.host);
            let edit = ui
                .allocate_ui(size, |ui| {
                    look::edit(ui, "computer", &mut shown, hint, false)
                })
                .inner;
            // Unless the box for the name of "Save as" waits for it.
            if self.naming.is_none() && std::mem::take(&mut self.focus) {
                edit.request_focus();
            }
            self.left |= edit.lost_focus();
            if edit.changed() {
                self.target.host = shown;
                // Another computer: "Save" must not replace the chosen one.
                self.name.clear();
                if self.offer(&self.target.host.clone()) {
                    // The question comes with the next drawing.
                } else if self.target.host.split_whitespace().count() == 7
                    && self.target.import().is_ok()
                {
                    self.error.clear();
                    self.info = "Invitation added. Check the pin with the other person.".into();
                }
            }
            let open = look::button(ui, "", 36.);
            arrow(ui, open.rect.center(), false);
            egui::Popup::menu(&open)
                .align(egui::RectAlign::BOTTOM_END)
                .width(width)
                .show(|ui| {
                    look::roomy(ui);
                    egui::ScrollArea::vertical()
                        .max_height(134.)
                        .show(ui, |ui| {
                            for computer in &self.computers {
                                let words =
                                    format!("{}    {}", computer.name, pages::place(computer));
                                if ui
                                    .selectable_label(computer.name == self.name, words)
                                    .clicked()
                                {
                                    chosen = Some(computer.clone());
                                }
                            }
                            if self.computers.is_empty() {
                                look::note(ui, "No saved computers. Show options, then Save.");
                            }
                        });
                });
        });
        if let Some(computer) = chosen {
            self.choose(computer);
        }
    }

    fn messages(&mut self, ui: &mut Ui) {
        let quiet = self.viewer.is_none() && self.check.is_none() && self.adding.is_none();
        let (text, color) = if !self.error.is_empty() {
            (&self.error, ui.visuals().error_fg_color)
        } else if !self.info.is_empty() && quiet {
            (&self.info, ui.visuals().text_color())
        } else {
            return;
        };
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(1_f32, color.gamma_multiply(0.4)))
            .corner_radius(4)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(Text::new(text).color(color));
            });
    }

    /// Enter, but not on a button, which does its own then.
    fn enter(&self, ui: &Ui) -> bool {
        ui.input(|i| i.key_pressed(Key::Enter))
            && (self.left || ui.memory(|m| m.focused().is_none()))
            && !egui::Popup::is_any_open(ui.ctx())
    }

    /// The buttons, from the right.
    fn foot(&mut self, ui: &mut Ui) {
        const W: f32 = 96.;
        if self.offered.is_some() {
            let cancel = look::button(ui, "Cancel", W).clicked();
            let yes = look::accented(ui, "Add this computer", W).clicked();
            match self.offered.take_if(|_| cancel || yes) {
                Some(link) if yes => self.add(link),
                Some(_) => self.info = "Not added.".into(),
                None => {}
            }
        } else if self.adding.is_some() {
            if look::button(ui, "Cancel", W).clicked() {
                self.adding = None;
                self.info.clear();
            }
        } else if self.question.is_some() {
            let cancel = look::button(ui, "Cancel", W).clicked();
            let trust = look::accented(ui, "Trust this computer", W).clicked();
            match self.question.take_if(|_| cancel || trust) {
                Some(question) if trust => {
                    if let Err(e) = self.trust(&question) {
                        self.error = format!("{e:#}");
                    }
                }
                Some(_) => {
                    self.secret.zeroize();
                    self.info = "Not connected. The password was not sent.".into();
                }
                None => {}
            }
        } else if let Some(active) = &mut self.sharing {
            if !active.stopping && look::accented(ui, "Stop sharing", W).clicked() {
                active.stopping = true;
                active.control.stop();
            }
        } else if self.viewer.is_some() || self.check.is_some() {
            let running = self.info == "Desktop ready" || self.info.starts_with("Connected ");
            let label = if running { "Disconnect" } else { "Cancel" };
            if look::button(ui, label, W).clicked() {
                self.viewer = None;
                self.check = None;
                self.info = format!("Viewer closed. {}", self.used);
            }
        } else {
            match self.page {
                Page::Main => {
                    let help = look::button(ui, "Help", W).clicked();
                    let go = look::accented(ui, "Connect", W).clicked();
                    self.toggle(ui);
                    if help {
                        self.turn(Page::Help);
                    }
                    if go {
                        self.act(Self::go);
                    }
                }
                Page::Password => {
                    let back = look::button(ui, "Cancel", W).clicked();
                    let go = look::accented(ui, "OK", W).clicked();
                    if back {
                        self.keep = false;
                        self.turn(Page::Main);
                    }
                    if go {
                        self.act(Self::connect);
                    }
                }
                Page::Share => {
                    let back = look::button(ui, "Cancel", W).clicked();
                    let go = look::accented(ui, "Start sharing", W).clicked();
                    if back {
                        self.turn(Page::Main);
                    }
                    if go {
                        self.act(Self::share);
                    }
                }
                Page::Saved | Page::Help => {
                    if look::accented(ui, "Back", W).clicked() {
                        self.turn(Page::Main);
                    }
                }
            }
        }
    }

    fn act(&mut self, what: fn(&mut Self) -> Result<()>) {
        self.info.clear();
        self.error.clear();
        if let Err(e) = what(self) {
            self.error = format!("{e:#}");
        }
    }

    fn toggle(&mut self, ui: &mut Ui) {
        let left = Layout::left_to_right(egui::Align::Center);
        ui.with_layout(left, |ui| {
            let label = if self.options {
                "      Hide options"
            } else {
                "      Show options"
            };
            let made = look::quiet(ui, label);
            arrow(ui, made.rect.left_center() + vec2(16., 1.), self.options);
            if made.clicked() {
                self.options = !self.options;
                self.naming = None;
            }
        });
    }
}
