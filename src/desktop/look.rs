//! Colours, letters and controls as in Windows 11, light and dark, with the
//! accent colour and the letters that Windows has.
use egui::{
    Color32 as Color, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Response,
    RichText as Text, Stroke, TextStyle, Theme, Ui, vec2,
};
use std::sync::Arc;

pub const SMALL: f32 = 12.;
pub const RED: [Color; 2] = [Color::from_rgb(196, 43, 28), Color::from_rgb(255, 153, 164)];

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

/// Segoe UI from this Windows, otherwise the letters that come with the program.
fn letters() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut found = Vec::new();
    let root = std::env::var_os("SystemRoot").unwrap_or_default();
    for file in ["seguisb.ttf", "segoeui.ttf"] {
        let path = std::path::Path::new(&root).join("Fonts").join(file);
        if let Ok(data) = std::fs::read(path) {
            fonts
                .font_data
                .insert(file.into(), Arc::new(FontData::from_owned(data)));
            found.push(file.to_string());
        }
    }
    let plain = fonts.families.entry(FontFamily::Proportional).or_default();
    let others = plain.clone();
    if let Some(file) = found.iter().find(|f| *f == "segoeui.ttf") {
        plain.insert(0, file.clone());
    }
    found.extend(others);
    fonts
        .families
        .insert(FontFamily::Name("strong".into()), found);
    fonts
}

pub fn style(ctx: &egui::Context) {
    ctx.set_fonts(letters());
    ctx.options_mut(|o| {
        // Windows takes a click however long the button was down, also when the
        // computer hangs between the two.
        o.input_options.max_click_duration = f64::INFINITY;
        o.fallback_theme = Theme::Light;
    });
    accent(ctx);
}

/// The person may change the colour while the program runs.
pub fn accent(ctx: &egui::Context) {
    #[cfg(windows)]
    let chosen = crate::shell::accent();
    #[cfg(not(windows))]
    let chosen = None;
    let [light, dark] = chosen
        .unwrap_or([[0, 95, 184], [96, 205, 255]])
        .map(|[r, g, b]| Color::from_rgb(r, g, b));
    ctx.style_mut_of(Theme::Light, |s| paint(s, false, light));
    ctx.style_mut_of(Theme::Dark, |s| paint(s, true, dark));
}

/// Black or white letters, whichever can be read better on this colour.
pub fn on(fill: Color) -> Color {
    let c = egui::Rgba::from(fill);
    // Black and white are equally far from this brightness.
    if 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() > 0.179 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

fn paint(s: &mut egui::Style, dark: bool, accent: Color) {
    let pick = |light: u8, night: u8| Color::from_gray(if dark { night } else { light });
    let (ink, line) = (pick(27, 255), pick(204, 70));
    let on_accent = on(accent);
    let v = &mut s.visuals;
    v.panel_fill = pick(255, 43);
    v.window_fill = pick(252, 44);
    v.window_stroke = Stroke::new(1_f32, pick(214, 65));
    v.faint_bg_color = pick(243, 32);
    v.extreme_bg_color = pick(255, 36);
    v.weak_text_color = Some(pick(96, 200));
    v.error_fg_color = RED[usize::from(dark)];
    v.selection.bg_fill = accent;
    v.selection.stroke = Stroke::new(1_f32, on_accent);
    v.hyperlink_color = accent;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.menu_corner_radius = CornerRadius::same(7);
    v.window_corner_radius = CornerRadius::same(7);
    // Blinking would draw without a pause, see `look_again`.
    v.text_cursor.blink = false;
    v.text_cursor.stroke = Stroke::new(1_f32, ink);
    let w = &mut v.widgets;
    for (state, fill) in [
        (&mut w.noninteractive, v.panel_fill),
        (&mut w.inactive, pick(251, 55)),
        (&mut w.hovered, pick(246, 60)),
        (&mut w.active, pick(245, 50)),
        (&mut w.open, pick(246, 60)),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1_f32, line);
        state.fg_stroke = Stroke::new(1.2_f32, ink);
        state.corner_radius = CornerRadius::same(4);
        state.expansion = 0.;
    }
    w.noninteractive.bg_stroke.color = pick(229, 60);
    // Rail and frame of controls that are not text on a button.
    w.inactive.bg_fill = pick(222, 90);
    s.spacing.item_spacing = vec2(8., 8.);
    s.spacing.button_padding = vec2(12., 6.);
    s.spacing.interact_size.y = 32.;
    s.spacing.icon_width = 18.;
    s.spacing.icon_spacing = 8.;
    s.spacing.combo_height = 260.;
    s.interaction.selectable_labels = false;
    s.text_styles
        .insert(TextStyle::Body, FontId::proportional(14.));
    s.text_styles
        .insert(TextStyle::Button, FontId::proportional(14.));
}

/// The marks that Windows draws around the control the keyboard is on.
fn focus(ui: &Ui, response: &Response) {
    if response.has_focus() {
        let pen = Stroke::new(2_f32, ui.visuals().text_color());
        let area = response.rect.expand(2.);
        let kind = egui::StrokeKind::Outside;
        ui.painter().rect_stroke(area, 5, pen, kind);
    }
}

pub fn button(ui: &mut Ui, label: &str, width: f32) -> Response {
    let made = ui.add(egui::Button::new(label).min_size(vec2(width, 32.)));
    focus(ui, &made);
    made
}

/// The one that Enter stands for.
pub fn accented(ui: &mut Ui, label: &str, width: f32) -> Response {
    let v = ui.visuals().clone();
    let fill = v.selection.bg_fill;
    let made = ui
        .scope(|ui| {
            let ink = v.selection.stroke.color;
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.weak_bg_fill = fill;
            w.hovered.weak_bg_fill = fill.gamma_multiply(0.9);
            w.active.weak_bg_fill = fill.gamma_multiply(0.8);
            ui.add(
                egui::Button::new(Text::new(label).color(ink))
                    .stroke(Stroke::NONE)
                    .min_size(vec2(width, 32.)),
            )
        })
        .inner;
    focus(ui, &made);
    made
}

/// Words that act, without a frame.
pub fn quiet(ui: &mut Ui, label: impl Into<egui::WidgetText>) -> Response {
    let made = ui.add(egui::Button::new(label.into()).frame_when_inactive(false));
    focus(ui, &made);
    made
}

pub fn check(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let made = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 26.;
            let v = ui.visuals_mut();
            v.override_text_color = Some(v.text_color());
            let (accent, tick) = (v.selection.bg_fill, v.selection.stroke.color);
            let frame = Stroke::new(1_f32, v.weak_text_color());
            let empty = v.extreme_bg_color;
            let w = &mut v.widgets;
            for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
                state.bg_fill = if *on { accent } else { empty };
                state.bg_stroke = if *on { Stroke::NONE } else { frame };
                state.fg_stroke = Stroke::new(1.6_f32, tick);
            }
            ui.checkbox(on, label)
        })
        .inner;
    focus(ui, &made);
    made
}

pub fn edit(ui: &mut Ui, id: &str, value: &mut String, hint: &str, secret: bool) -> Response {
    let made = ui.add(
        egui::TextEdit::singleline(value)
            .id_salt(id)
            .hint_text(hint)
            .password(secret)
            .char_limit(1024)
            .min_size(vec2(0., 32.))
            .vertical_align(egui::Align::Center)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(10, 6)),
    );
    // The thicker lower edge of a Windows 11 text box.
    let v = ui.visuals();
    let (width, color) = if made.has_focus() {
        (2_f32, v.selection.bg_fill)
    } else {
        (1_f32, v.weak_text_color())
    };
    let r = made.rect;
    ui.painter().hline(
        r.left() + 2.0..=r.right() - 2.,
        r.bottom() - width / 2.,
        Stroke::new(width, color),
    );
    made
}

/// A drop-down with one of a few values.
pub fn choose<T: Copy + PartialEq>(ui: &mut Ui, id: &str, value: &mut T, all: &[(T, String)]) {
    let now = all.iter().find(|(v, _)| v == value);
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width())
        .selected_text(now.map_or("Own choice", |(_, name)| name))
        .icon(|ui, area, _, _| super::window::arrow(ui, area.center(), false))
        .show_ui(ui, |ui| {
            roomy(ui);
            for (one, name) in all {
                ui.selectable_value(value, *one, name);
            }
        });
}

/// Rows of a menu, with room on both sides.
pub fn roomy(ui: &mut Ui) {
    ui.spacing_mut().button_padding = vec2(10., 6.);
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(Text::new(text).font(strong(14.)));
}

pub fn note(ui: &mut Ui, text: impl Into<String>) {
    let color = ui.visuals().weak_text_color();
    ui.label(Text::new(text).size(SMALL).color(color));
}

/// A part of a tab: its title, then its controls.
pub fn group(ui: &mut Ui, name: &str, inside: impl FnOnce(&mut Ui)) {
    title(ui, name);
    inside(ui);
    ui.add_space(8.);
}

/// A label on the left and its control on the right.
pub fn row<R>(ui: &mut Ui, label: &str, inside: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(92., 32.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(92.);
                ui.label(label);
            },
        );
        ui.vertical(inside).inner
    })
    .inner
}
