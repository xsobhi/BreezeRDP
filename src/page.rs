//! The page a client sees after signing in: one card for each display.
use crate::displays::{Found, Picture};
use egui::{
    Align2, Color32 as Color, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2, vec2,
};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use ironrdp_server::{MouseButton, MouseEvent};

const BACK: Color = Color::from_rgb(20, 27, 38);
const CARD: Color = Color::from_rgb(33, 43, 59);
const HOVER: Color = Color::from_rgb(42, 55, 75);
const SCREEN: Color = Color::from_rgb(11, 15, 22);
const TEXT: Color = Color::from_rgb(236, 241, 248);
const DIM: Color = Color::from_rgb(160, 174, 193);
const BLUE: Color = Color::from_rgb(88, 160, 255);
const GAP: f32 = 16.;
/// Of the text below the picture of a card.
const FOOT: f32 = 92.;

pub struct Page {
    ctx: egui::Context,
    renderer: EguiSoftwareRender,
    /// None while nobody has looked yet.
    list: Option<Vec<Found>>,
    pictures: Vec<egui::TextureHandle>,
    /// Displays without a window manager are shown as well.
    all: bool,
    selected: usize,
    /// The one chosen before. It comes first.
    pub last: Option<u32>,
    note: Option<String>,
    /// Asks for a code instead of showing displays.
    asking: Option<Asking>,
    events: Vec<egui::Event>,
    at: Pos2,
    pressed: bool,
    enter: bool,
    steps: Vec<Step>,
    /// Keep the selected card in sight.
    follow: bool,
    dirty: bool,
}

#[derive(Default)]
struct Asking {
    digits: String,
    /// The digits are complete and wait for their answer.
    sent: bool,
    taken: bool,
    wrong: bool,
}

/// Digits in a code.
const DIGITS: usize = 6;
/// Deletes the last digit.
const BACK_KEY: char = '\u{8}';

#[derive(Clone, Copy)]
enum Step {
    Left,
    Right,
    Up,
    Down,
}

impl Page {
    pub fn new(last: Option<u32>) -> Self {
        let (ctx, renderer) = painter();
        Self {
            ctx,
            renderer,
            list: None,
            pictures: Vec::new(),
            all: false,
            selected: 0,
            last,
            note: None,
            asking: None,
            events: Vec::new(),
            at: Pos2::ZERO,
            pressed: false,
            enter: false,
            steps: Vec::new(),
            follow: false,
            dirty: true,
        }
    }

    /// Start afresh, with a line about why it opened.
    pub fn open(&mut self, note: Option<String>) {
        self.asking = None;
        self.list = None;
        self.pictures.clear();
        self.all = false;
        self.selected = 0;
        self.note = note;
        self.events.clear();
        self.steps.clear();
        (self.pressed, self.enter) = (false, false);
        self.dirty = true;
    }

    /// Ask for a code before anything else.
    pub fn ask(&mut self) {
        self.open(None);
        self.asking = Some(Asking::default());
    }

    pub fn wrong_code(&mut self) {
        if let Some(asking) = &mut self.asking {
            *asking = Asking {
                wrong: true,
                ..Asking::default()
            };
        }
        self.dirty = true;
    }

    /// A code that was just completed.
    pub fn code(&mut self) -> Option<String> {
        let asking = self.asking.as_mut().filter(|a| a.sent && !a.taken)?;
        asking.taken = true;
        Some(asking.digits.clone())
    }

    fn digit(&mut self, digit: char) {
        let Some(asking) = self.asking.as_mut().filter(|a| !a.sent) else {
            return;
        };
        if digit == BACK_KEY {
            asking.digits.pop();
        } else if digit.is_ascii_digit() {
            asking.digits.push(digit);
            asking.sent = asking.digits.len() == DIGITS;
        }
        self.dirty = true;
    }

    /// From a keyboard that sends letters.
    pub fn letter(&mut self, letter: u16) {
        // Arabic and Persian digits as well.
        let digit = match u32::from(letter) {
            c @ 0x0660..=0x0669 => char::from_digit(c - 0x0660, 10),
            c @ 0x06f0..=0x06f9 => char::from_digit(c - 0x06f0, 10),
            c => char::from_u32(c),
        };
        if let Some(digit) = digit {
            self.digit(digit);
        }
    }

    pub fn set(&mut self, mut list: Vec<Found>) {
        let last = self.last;
        list.sort_by_key(|f| (!f.managed, Some(f.number) != last, f.number));
        if self.list.as_ref() == Some(&list) {
            return;
        }
        // The choice stays on its display when others come and go.
        let chosen = self.list.as_ref().and_then(|l| l.get(self.selected));
        if let Some(number) = chosen.map(|f| f.number) {
            let same = list.iter().position(|f| f.number == number);
            self.selected = same.unwrap_or(0);
        }
        self.pictures = list
            .iter()
            .map(|f| {
                let Picture {
                    width,
                    height,
                    pixels,
                } = &f.picture;
                let color = |p: &u32| {
                    let [_, r, g, b] = p.to_be_bytes();
                    Color::from_rgb(r, g, b)
                };
                let pixels = pixels.iter().map(color).collect();
                let image = egui::ColorImage::new([*width, *height], pixels);
                let name = f.number.to_string();
                self.ctx.load_texture(name, image, Default::default())
            })
            .collect();
        self.list = Some(list);
        self.dirty = true;
    }

    pub fn own(&self, number: u32) -> bool {
        let list = self.list.iter().flatten();
        list.clone().any(|f| f.number == number && f.own)
    }

    pub fn key(&mut self, code: u8, extended: bool, down: bool) {
        if self.asking.is_some() {
            const PAD: &[u8] = b"789-456+1230";
            let digit = match code {
                0x02..=0x0a => Some(char::from(b'1' + code - 0x02)),
                0x0b => Some('0'),
                0x0e => Some(BACK_KEY),
                0x47..=0x52 if !extended => Some(char::from(PAD[usize::from(code - 0x47)])),
                _ => None,
            };
            if let Some(digit) = digit.filter(|_| down) {
                self.digit(digit);
            }
            return;
        }
        match (code, down) {
            (0x4b, true) => self.steps.push(Step::Left),
            (0x4d, true) => self.steps.push(Step::Right),
            (0x48, true) => self.steps.push(Step::Up),
            (0x50, true) => self.steps.push(Step::Down),
            // On release, or its repeats would arrive at the display.
            (0x1c, true) => self.pressed = true,
            (0x1c, false) => self.enter |= std::mem::take(&mut self.pressed),
            _ => return,
        }
        self.dirty = true;
    }

    /// Positions are in pixels until the page is drawn.
    pub fn mouse(&mut self, event: MouseEvent) {
        let wheel = |y: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., y),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        };
        match event {
            MouseEvent::Move { x, y } => {
                self.at = pos2(x.into(), y.into());
                // Many moves can come between two pictures.
                if let Some(egui::Event::PointerMoved(_)) = self.events.last() {
                    self.events.pop();
                }
                self.events.push(egui::Event::PointerMoved(self.at));
            }
            MouseEvent::Button {
                x,
                y,
                button: MouseButton::Left,
                pressed,
            } => {
                self.at = pos2(x.into(), y.into());
                self.events.push(egui::Event::PointerMoved(self.at));
                self.events.push(egui::Event::PointerButton {
                    pos: self.at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            MouseEvent::VerticalScroll { value } => {
                self.events.push(wheel(f32::from(value) / 120.))
            }
            MouseEvent::Scroll { y, .. } => self.events.push(wheel(y as f32 / 65536. / 120.)),
            _ => return,
        }
        self.dirty = true;
    }

    /// The page as pixels if it looks different now, and the display chosen.
    pub fn draw(
        &mut self,
        width: usize,
        height: usize,
        scale: u32,
        whole: bool,
    ) -> (Option<Vec<u32>>, Option<u32>) {
        let moving = self.ctx.has_requested_repaint();
        if width * height == 0 || !(whole || moving || self.dirty) {
            return (None, None);
        }
        self.dirty = false;
        let ratio = (scale as f32 / 100.).clamp(1., 5.);
        let mut events = std::mem::take(&mut self.events);
        for event in &mut events {
            if let egui::Event::PointerMoved(pos) | egui::Event::PointerButton { pos, .. } = event {
                *pos = (pos.to_vec2() / ratio).to_pos2();
            }
        }
        let ctx = self.ctx.clone();
        let mut chosen = None;
        let out = run(&ctx, (width, height), ratio, events, |ui| {
            if self.asking.is_some() {
                self.keypad(ui);
            } else {
                chosen = self.cards(ui).or(chosen);
            }
        });
        let pixels = pixels(&ctx, &mut self.renderer, (width, height), out);
        let pixels = pixels.into_iter().map(u32::from_le_bytes).collect();
        (Some(pixels), chosen)
    }

    /// Six places and the keys to fill them, for clients without a keyboard.
    fn keypad(&mut self, ui: &mut Ui) {
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0., BACK);
        let Some(asking) = &self.asking else { return };
        let line = match asking {
            Asking { sent: true, .. } => "Checking",
            Asking { wrong: true, .. } => "That code was not right. Wait for the next one.",
            _ => "It is in the app for codes on your phone.",
        };
        let digits: Vec<char> = asking.digits.chars().collect();
        // It all has to fit on a phone held sideways, beside a keyboard.
        let unit = (area.height() / 420.)
            .min(area.width() / 340.)
            .clamp(0.5, 1.);
        let text = |at: Pos2, size: f32, color: Color, text: &str| {
            let font = FontId::proportional(size * unit);
            ui.painter()
                .text(at, Align2::CENTER_CENTER, text, font, color);
        };
        let middle = area.center().x;
        let mut y = area.min.y + (area.height() - 400. * unit) / 2. + 20. * unit;
        text(pos2(middle, y), 28., TEXT, "Enter your code");
        y += 34. * unit;
        text(pos2(middle, y), 15., DIM, line);
        y += 46. * unit;
        for i in 0..DIGITS {
            let x = middle + (i as f32 - 2.5) * 48. * unit;
            let place = Rect::from_center_size(pos2(x, y), vec2(40., 48.) * unit);
            frame(ui, place, i == digits.len(), false);
            if let Some(digit) = digits.get(i) {
                text(place.center(), 26., TEXT, &digit.to_string());
            }
        }
        y += 66. * unit;
        let mut hit = None;
        for (i, key) in "123456789 0<".chars().enumerate() {
            if key == ' ' {
                continue;
            }
            let x = middle + ((i % 3) as f32 - 1.) * 98. * unit;
            let place = pos2(x, y + (i / 3) as f32 * 60. * unit);
            let place = Rect::from_center_size(place, vec2(90., 52.) * unit);
            let button = ui.interact(place, ui.id().with(i), Sense::click());
            frame(ui, place, false, button.hovered());
            let name = if key == '<' {
                "Delete".into()
            } else {
                key.to_string()
            };
            text(
                place.center(),
                if key == '<' { 15. } else { 22. },
                TEXT,
                &name,
            );
            if button.clicked() {
                hit = Some(if key == '<' { BACK_KEY } else { key });
            }
        }
        if let Some(key) = hit {
            self.digit(key);
        }
    }

    fn cards(&mut self, ui: &mut Ui) -> Option<u32> {
        let list = self.list.take();
        let mut chosen = None;
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0., BACK);
        let side = (area.width() * 0.04).clamp(16., 48.);
        let inner = area.shrink2(vec2(side, 0.));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(&mut ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.add_space(side.max(24.));
                ui.label(
                    egui::RichText::new("Choose a display")
                        .size(28.)
                        .color(TEXT),
                );
                ui.add_space(6.);
                let line = match (&self.note, &list) {
                    (Some(note), _) => note.as_str(),
                    (_, None) => "Looking for your displays",
                    (_, Some(list)) if list.is_empty() => "No display is open right now.",
                    _ => "Ctrl+Alt+Shift+D brings you back to this page.",
                };
                ui.label(egui::RichText::new(line).size(15.).color(DIM));
                ui.add_space(22.);
                if let Some(list) = &list {
                    chosen = self.grid(ui, list);
                }
                ui.add_space(24.);
            });
        self.list = list;
        chosen
    }

    fn grid(&mut self, ui: &mut Ui, list: &[Found]) -> Option<u32> {
        let used = list.iter().filter(|f| f.managed).count();
        let bare = list.len() - used;
        // Without any desktop the bare ones are all there is.
        let all = self.all || used == 0;
        let shown = if all { list.len() } else { used };
        let count = shown + usize::from(!all && bare > 0);
        let across = ui.available_width();
        let columns = (((across + GAP) / (300. + GAP)) as usize).clamp(1, 4);
        let width = ((across + GAP) / columns as f32 - GAP).min(440.);
        for step in std::mem::take(&mut self.steps) {
            let to = match step {
                Step::Left => self.selected.checked_sub(1),
                Step::Right => Some(self.selected + 1),
                Step::Up => self.selected.checked_sub(columns),
                Step::Down if self.selected / columns < count.saturating_sub(1) / columns => {
                    Some((self.selected + columns).min(count - 1))
                }
                Step::Down => None,
            };
            self.selected = to.filter(|to| *to < count).unwrap_or(self.selected);
            self.follow = true;
        }
        self.selected = self.selected.min(count.saturating_sub(1));
        let mut hit = std::mem::take(&mut self.enter).then_some(self.selected);
        let follow = std::mem::take(&mut self.follow);
        for row in 0..shown.div_ceil(columns) {
            ui.horizontal(|ui| {
                for i in row * columns..((row + 1) * columns).min(shown) {
                    if i > row * columns {
                        ui.add_space(GAP);
                    }
                    let size = vec2(width, width * 0.6 + FOOT);
                    let (place, card) = ui.allocate_exact_size(size, Sense::click());
                    let chosen = i == self.selected;
                    self.card(
                        ui,
                        &list[i],
                        self.pictures.get(i),
                        place,
                        chosen,
                        card.hovered(),
                    );
                    if card.clicked() {
                        hit = Some(i);
                    }
                    if follow && chosen {
                        card.scroll_to_me(None);
                    }
                }
            });
            ui.add_space(GAP);
        }
        if count > shown {
            let size = vec2(across.min(width), 52.);
            let (place, more) = ui.allocate_exact_size(size, Sense::click());
            frame(ui, place, self.selected == shown, more.hovered());
            let text = format!("Show all ({bare} more)");
            ui.painter().text(
                place.center(),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(16.),
                TEXT,
            );
            if follow && self.selected == shown {
                more.scroll_to_me(None);
            }
            if more.clicked() || hit == Some(shown) {
                self.all = true;
                self.selected = shown;
                self.dirty = true;
                return None;
            }
        }
        list.get(hit?).map(|f| f.number)
    }

    fn card(
        &self,
        ui: &Ui,
        found: &Found,
        picture: Option<&egui::TextureHandle>,
        place: Rect,
        chosen: bool,
        hovered: bool,
    ) {
        frame(ui, place, chosen, hovered);
        let paint = ui.painter().with_clip_rect(place.intersect(ui.clip_rect()));
        let screen = Rect::from_min_max(
            place.min + vec2(10., 10.),
            pos2(place.max.x - 10., place.max.y - FOOT),
        );
        paint.rect_filled(screen, 6., SCREEN);
        if let Some(picture) = picture {
            let size = picture.size_vec2();
            let fit = (screen.width() / size.x.max(1.)).min(screen.height() / size.y.max(1.));
            paint.image(
                picture.id(),
                Rect::from_center_size(screen.center(), size * fit),
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color::WHITE,
            );
        }
        let left = place.min.x + 16.;
        let top = screen.max.y;
        let line = |y: f32, size: f32, color: Color, text: String| {
            let mut job =
                egui::text::LayoutJob::simple_singleline(text, FontId::proportional(size), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(place.width() - 32.);
            let text = paint.layout_job(job);
            let wide = text.size().x;
            paint.galley(pos2(left, top + y), text, color);
            wide
        };
        let wide = line(8., 24., TEXT, format!(":{}", found.number));
        if Some(found.number) == self.last {
            paint.text(
                pos2(left + wide + 12., top + 24.),
                Align2::LEFT_CENTER,
                "last used",
                FontId::proportional(14.),
                BLUE,
            );
        }
        let (w, h) = found.size;
        line(38., 14., DIM, format!("{}, {w} x {h}", found.kind));
        // The fonts at hand have no Arabic, for one. Boxes help nobody.
        let font = FontId::proportional(14.);
        if ui.fonts_mut(|f| f.has_glyphs(&font, &found.title)) {
            line(60., 14., TEXT, found.title.clone());
        }
    }
}

pub fn painter() -> (egui::Context, EguiSoftwareRender) {
    let ctx = egui::Context::default();
    ctx.set_visuals(egui::Visuals::dark());
    (ctx, EguiSoftwareRender::new(ColorFieldOrder::Bgra))
}

fn run(
    ctx: &egui::Context,
    (width, height): (usize, usize),
    ratio: f32,
    events: Vec<egui::Event>,
    show: impl FnMut(&mut Ui),
) -> egui::FullOutput {
    let size = vec2(width as f32, height as f32) / ratio;
    ctx.set_pixels_per_point(ratio);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, show)
}

/// Blue, green, red and nothing.
fn pixels(
    ctx: &egui::Context,
    renderer: &mut EguiSoftwareRender,
    (width, height): (usize, usize),
    out: egui::FullOutput,
) -> Vec<[u8; 4]> {
    let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
    let [r, g, b, _] = BACK.to_array();
    let mut pixels = vec![[b, g, r, 255]; width * height];
    renderer.render(
        &mut BufferMutRef::new(&mut pixels, width, height),
        &primitives,
        &out.textures_delta,
        out.pixels_per_point,
    );
    pixels
}

/// Two lines in the look of the page, for a window of their own.
pub fn paint(
    ctx: &egui::Context,
    renderer: &mut EguiSoftwareRender,
    size: (usize, usize),
    ratio: f32,
    [first, second]: &[String; 2],
) -> Vec<[u8; 4]> {
    let out = run(ctx, size, ratio, Vec::new(), |ui| {
        let area = ui.max_rect();
        let line = Stroke::new(1_f32, BLUE);
        ui.painter().rect_filled(area, 0., CARD);
        ui.painter().rect_stroke(area, 0., line, StrokeKind::Inside);
        for (y, size, color, text) in [(24., 16., TEXT, first), (47., 13., DIM, second)] {
            let (at, font) = (pos2(16., y), FontId::proportional(size));
            ui.painter()
                .text(at, Align2::LEFT_CENTER, text, font, color);
        }
    });
    pixels(ctx, renderer, size, out)
}

fn frame(ui: &Ui, place: Rect, chosen: bool, hovered: bool) {
    let fill = if hovered { HOVER } else { CARD };
    ui.painter()
        .rect_filled(place, CornerRadius::same(10), fill);
    if chosen {
        let line = Stroke::new(3_f32, BLUE);
        ui.painter()
            .rect_stroke(place, CornerRadius::same(10), line, StrokeKind::Inside);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn found(number: u32, managed: bool) -> Found {
        Found {
            number,
            own: number >= 150,
            kind: "xrdp desktop",
            size: (1920, 1080),
            managed,
            title: "Inbox - Mail".into(),
            picture: Picture {
                width: 160,
                height: 90,
                pixels: vec![0x30_50_7a; 160 * 90],
            },
        }
    }

    fn page() -> Page {
        let mut page = Page::new(Some(150));
        page.set(vec![found(10, true), found(150, true), found(98, false)]);
        page
    }

    fn numbers(page: &Page) -> Vec<u32> {
        page.list.iter().flatten().map(|f| f.number).collect()
    }

    #[test]
    fn keys_choose() {
        let mut page = page();
        assert_eq!(numbers(&page), [150, 10, 98], "last one first, bare last");
        let press = |page: &mut Page, code| {
            page.key(code, true, true);
            let early = page.draw(1280, 800, 100, false).1;
            page.key(code, true, false);
            early.or(page.draw(1280, 800, 100, false).1)
        };
        assert_eq!(press(&mut page, 0x1c), Some(150));
        press(&mut page, 0x4d);
        assert_eq!(press(&mut page, 0x1c), Some(10));
        // The next one shows the rest, then the first of them is selected.
        press(&mut page, 0x4d);
        assert_eq!(press(&mut page, 0x1c), None);
        assert_eq!(press(&mut page, 0x1c), Some(98));
        press(&mut page, 0x4d);
        assert_eq!(press(&mut page, 0x1c), Some(98), "nothing behind the end");
        // The choice follows its display.
        page.set(vec![found(98, false), found(7, true)]);
        assert_eq!(numbers(&page), [7, 98]);
        assert_eq!(press(&mut page, 0x1c), Some(98));
        // A release alone, as after the hotkey, chooses nothing.
        page.key(0x1c, false, false);
        assert_eq!(page.draw(1280, 800, 100, false).1, None);
    }

    #[test]
    fn a_code_comes_from_keys_letters_and_fingers() {
        for (width, height, scale) in [(1628, 768, 200), (1080, 2340, 300), (400, 300, 100)] {
            let mut page = page();
            page.ask();
            assert!(page.list.is_none(), "it still knows displays");
            let draw = |page: &mut Page| {
                assert_eq!(page.draw(width, height, scale, false).1, None);
            };
            draw(&mut page);
            // 1 on the row, 2 on the pad, a slip, 3 as an Arabic letter.
            for (code, extended) in [(0x02, false), (0x50, false), (0x0b, false), (0x0e, false)] {
                page.key(code, extended, true);
                page.key(code, extended, false);
            }
            page.key(0x50, true, true);
            page.letter(0x0663);
            page.letter(u16::from(b'x'));
            draw(&mut page);
            assert_eq!(page.asking.as_ref().unwrap().digits, "123");
            // The 5 of the keypad is in the middle of the page.
            let ratio = scale as f32 / 100.;
            let (w, h) = (width as f32 / ratio, height as f32 / ratio);
            let unit = (h / 420.).min(w / 340.).clamp(0.5, 1.);
            let y = ((h - 400. * unit) / 2. + (20. + 34. + 46. + 66. + 60.) * unit) * ratio;
            let press = |page: &mut Page, pressed| {
                page.mouse(MouseEvent::Button {
                    x: (width / 2) as u16,
                    y: y as u16,
                    button: MouseButton::Left,
                    pressed,
                });
                draw(page);
            };
            for done in 0..3 {
                assert_eq!(page.code(), None, "{done}");
                press(&mut page, true);
                press(&mut page, false);
            }
            assert_eq!(page.code().as_deref(), Some("123555"));
            assert_eq!(page.code(), None, "once");
            page.key(0x02, false, true);
            assert_eq!(page.asking.as_ref().unwrap().digits.len(), DIGITS);
            save(&mut page, width, height, scale, "code");
            page.wrong_code();
            assert_eq!(page.asking.as_ref().unwrap().digits, "");
            page.open(None);
            assert!(page.asking.is_none());
        }
    }

    /// For a look at it.
    fn save(page: &mut Page, width: usize, height: usize, scale: u32, name: &str) {
        let Some(dir) = std::env::var_os("BREEZE_TEST_PREVIEWS") else {
            return;
        };
        let pixels = page.draw(width, height, scale, true).0.unwrap();
        let rgb: Vec<u8> = pixels
            .iter()
            .flat_map(|p| p.to_be_bytes()[1..].to_vec())
            .collect();
        let path = std::path::PathBuf::from(dir).join(format!("{name}-{width}.png"));
        let kind = xcap::image::ColorType::Rgb8;
        xcap::image::save_buffer(path, &rgb, width as u32, height as u32, kind).unwrap();
    }

    #[test]
    fn a_finger_chooses_at_any_scale() {
        for (width, height, scale) in [(1280, 800, 100), (1080, 2340, 300), (400, 300, 100)] {
            let mut page = page();
            page.draw(width, height, scale, false);
            let (x, y) = (90 * scale as u16 / 100, 160 * scale as u16 / 100);
            let button = |pressed| MouseEvent::Button {
                x,
                y,
                button: MouseButton::Left,
                pressed,
            };
            page.mouse(button(true));
            assert_eq!(page.draw(width, height, scale, false).1, None);
            page.mouse(button(false));
            assert_eq!(
                page.draw(width, height, scale, false).1,
                Some(150),
                "{width}"
            );
            while page.draw(width, height, scale, false).0.is_some() {}
            save(&mut page, width, height, scale, "displays");
        }
    }
}
