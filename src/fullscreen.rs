//! Full screen as in Windows' own Remote Desktop: no title bar, a connection
//! bar at the top edge, and the system's key combinations for the remote
//! computer. This part decides and draws. `window` below talks to Windows.
use crate::viewer::Event;
use egui::{Align2, Color32 as Color, FontId, Rect, Stroke, pos2, vec2};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use ironrdp_input::MouseButton;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Toggle,
    /// Game mode on or off, and its numbers.
    Game,
    Numbers,
    /// The mouse belongs to the game, or not.
    Mouse,
    Minimize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Pin,
    Name,
    Minimize,
    Restore,
    Close,
}

const HEIGHT: f32 = 30.;
const BUTTON: f32 = 42.;
const WIDTH: f32 = 460.;
const FIRST: Duration = Duration::from_secs(4);
const NOTICE: Duration = Duration::from_secs(8);
/// How long the pointer rests at the edge before the bar comes.
const REST: Duration = Duration::from_millis(250);
/// How long the bar stays after the pointer has left it.
const LINGER: Duration = Duration::from_millis(700);
const SLIDE: f32 = 0.15;

/// The connection bar. Positions are window pixels.
pub struct Bar {
    name: String,
    notice: Option<(String, Instant)>,
    scale: f32,
    /// Left, top and width of the monitor with the bar, in the window. None: all of it.
    room: Option<[usize; 3]>,
    /// Middle of the bar as a part of that width.
    middle: f32,
    pinned: bool,
    /// From 0, out of sight, to 1.
    out: f32,
    stay: Option<Instant>,
    ticked: Option<Instant>,
    edge: Option<Instant>,
    hover: Option<Part>,
    /// The left button went down here, this far from the middle of the bar.
    pressed: Option<(Part, f32)>,
    x: f32,
    /// Mouse buttons that went down on the bar, and on the remote desktop.
    ours: Vec<MouseButton>,
    theirs: Vec<MouseButton>,
    painted: Option<Area>,
    image: Option<(Look, Vec<u32>)>,
    pen: Pen,
}

/// Draws small pictures without a graphics card.
pub type Pen = Option<(egui::Context, EguiSoftwareRender)>;

/// What the picture of the bar depends on.
#[derive(Clone, PartialEq)]
struct Look {
    size: (usize, usize),
    text: String,
    hover: Option<Part>,
    pressed: bool,
    pinned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    /// Rows in sight.
    rows: usize,
}

impl Bar {
    pub fn new(name: String) -> Self {
        Self {
            name,
            notice: None,
            scale: 1.,
            room: None,
            middle: 0.5,
            pinned: false,
            out: 0.,
            stay: None,
            ticked: None,
            edge: None,
            hover: None,
            pressed: None,
            x: 0.,
            ours: Vec::new(),
            theirs: Vec::new(),
            painted: None,
            image: None,
            pen: None,
        }
    }

    /// Full screen starts: show the bar for a moment.
    pub fn enter(&mut self, scale: f32, now: Instant) {
        self.scale = scale;
        self.out = 1.;
        self.stay = Some(now + FIRST);
        self.ticked = None;
        self.painted = None;
        self.forget();
    }

    /// The window lost the focus or changed its kind. Presses that are still
    /// under way end somewhere else.
    pub fn forget(&mut self) {
        self.edge = None;
        self.hover = None;
        self.pressed = None;
        self.ours.clear();
        self.theirs.clear();
    }

    pub fn tell(&mut self, notice: String, now: Instant) {
        self.notice = Some((notice, now + NOTICE));
        self.stay = Some(now + NOTICE);
    }

    /// The window may have become smaller than what `room` was made for.
    fn room(&self, window: usize) -> [usize; 3] {
        self.room
            .filter(|[left, _, width]| left + width <= window)
            .unwrap_or([0, 0, window])
    }

    fn area(&self, window: usize) -> Area {
        let [from, top, room] = self.room(window);
        let width = ((WIDTH * self.scale) as usize).min(room);
        let height = (HEIGHT * self.scale) as usize;
        let left = (self.middle * room as f32) as usize;
        Area {
            left: from + left.saturating_sub(width / 2).min(room - width),
            top,
            width,
            height,
            rows: (height as f32 * self.out).round() as usize,
        }
    }

    fn part(&self, (x, y): (f32, f32), window: usize) -> Option<Part> {
        let area = self.area(window);
        let (x, y) = (x - area.left as f32, y - area.top as f32);
        if y < 0. || y >= area.rows as f32 || x < 0. || x >= area.width as f32 {
            return None;
        }
        let button = BUTTON * self.scale;
        let from_right = ((area.width as f32 - x - 1.) / button) as usize;
        Some(match from_right {
            0 => Part::Close,
            1 => Part::Restore,
            2 => Part::Minimize,
            _ if x < button => Part::Pin,
            _ => Part::Name,
        })
    }

    /// Keep what is meant for the bar. True: the remote computer gets it.
    pub fn event(
        &mut self,
        event: &Event,
        window: usize,
        now: Instant,
        commands: &mut Vec<Command>,
    ) -> bool {
        let [left, top, room] = self.room(window).map(|at| at as f32);
        match *event {
            Event::Key(..) | Event::Slide(..) => true,
            Event::Move(x, y) => {
                self.x = x - left;
                if let Some((Part::Name, grip)) = self.pressed {
                    let side = (WIDTH * self.scale / 2. / room.max(1.)).min(0.5);
                    self.middle = ((self.x - grip) / room.max(1.)).clamp(side, 1. - side);
                }
                if !self.theirs.is_empty() {
                    return true;
                }
                let edge = y < top + 1. && (0. ..room).contains(&self.x);
                self.edge = edge.then(|| self.edge.unwrap_or(now));
                self.hover = self.part((x, y), window);
                if self.hover.is_some() {
                    self.stay = self.stay.max(Some(now + LINGER));
                }
                self.hover.is_none() && self.ours.is_empty()
            }
            Event::Button(button, true) => {
                let Some(part) = self.hover.filter(|_| self.theirs.is_empty()) else {
                    // A press that began on the bar holds the mouse.
                    if !self.ours.is_empty() {
                        self.ours.push(button);
                        return false;
                    }
                    self.theirs.push(button);
                    return true;
                };
                self.ours.push(button);
                if button == MouseButton::Left {
                    self.pressed = Some((part, self.x - self.middle * room));
                }
                false
            }
            Event::Button(button, false) => {
                self.theirs.retain(|b| *b != button);
                if !self.ours.contains(&button) {
                    return true;
                }
                self.ours.retain(|b| *b != button);
                if button == MouseButton::Left
                    && let Some((part, _)) = self.pressed.take()
                    && self.hover == Some(part)
                {
                    match part {
                        Part::Pin => self.pinned = !self.pinned,
                        Part::Name => {}
                        Part::Minimize => commands.push(Command::Minimize),
                        Part::Restore => commands.push(Command::Toggle),
                        Part::Close => commands.push(Command::Close),
                    }
                }
                false
            }
            Event::Wheel(..) => self.hover.is_none() || !self.theirs.is_empty(),
        }
    }

    /// Slide in or out. `inside`: the pointer is over the window.
    pub fn tick(&mut self, inside: bool, now: Instant) {
        if !inside && self.ours.is_empty() {
            self.edge = None;
            self.hover = None;
        }
        if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.notice = None;
        }
        if self.edge.is_some_and(|since| now - since >= REST) {
            self.stay = self.stay.max(Some(now + LINGER));
        }
        let show = self.pinned
            || self.hover.is_some()
            || !self.ours.is_empty()
            || self.stay.is_some_and(|until| now < until);
        let past = self.ticked.map_or(0., |then| (now - then).as_secs_f32());
        self.ticked = Some(now);
        let step = past / SLIDE;
        self.out = (self.out + if show { step } else { -step }).clamp(0., 1.);
    }

    /// Before the desktop is drawn: take the bar away from where it was.
    /// True: that place needs its picture back.
    pub fn lift(&mut self, pixels: &mut [u32], window: (usize, usize)) -> bool {
        let area = self.area(window.0);
        let Some(old) = self.painted.filter(|old| *old != area) else {
            return false;
        };
        self.painted = None;
        let rows = pixels.chunks_exact_mut(window.0);
        for row in rows.skip(old.top).take(old.rows) {
            // The window may have become smaller.
            let end = (old.left + old.width).min(row.len());
            row[old.left.min(end)..end].fill(0);
        }
        old.rows > 0
    }

    /// After the desktop is drawn.
    pub fn paint(&mut self, pixels: &mut [u32], window: (usize, usize)) {
        let area = self.area(window.0);
        self.painted = Some(area);
        if area.rows == 0 {
            return;
        }
        let look = Look {
            size: (area.width, area.height),
            text: self
                .notice
                .as_ref()
                .map_or(&*self.name, |(notice, _)| notice)
                .to_string(),
            hover: self.hover,
            pressed: self.pressed.is_some(),
            pinned: self.pinned,
        };
        if self.image.as_ref().is_none_or(|(old, _)| *old != look) {
            let image = self.draw(&look);
            self.image = Some((look, image));
        }
        let Some((_, image)) = &self.image else {
            return;
        };
        let rows = image.chunks_exact(area.width);
        for (to, from) in pixels
            .chunks_exact_mut(window.0)
            .skip(area.top)
            .zip(rows.skip(area.height - area.rows))
        {
            to[area.left..area.left + area.width].copy_from_slice(from);
        }
    }

    fn draw(&mut self, look: &Look) -> Vec<u32> {
        image(&mut self.pen, look.size, self.scale, |p, full| {
            draw(p, full, look);
        })
    }
}

/// `draw` gets the area in points of `scale` pixels. Returns 0xRRGGBB.
pub fn image(
    pen: &mut Pen,
    (width, height): (usize, usize),
    scale: f32,
    draw: impl Fn(&egui::Painter, Rect),
) -> Vec<u32> {
    let (ctx, renderer) = pen.get_or_insert_with(|| {
        let renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        (egui::Context::default(), renderer)
    });
    let full = Rect::from_min_size(
        pos2(0., 0.),
        vec2(width as f32 / scale, height as f32 / scale),
    );
    let mut input = egui::RawInput {
        screen_rect: Some(full),
        ..Default::default()
    };
    if let Some(view) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
        view.native_pixels_per_point = Some(scale);
    }
    let mut image = vec![[0u8; 4]; width * height];
    let out = ctx.run_ui(input, |ui| draw(ui.painter(), full));
    let shapes = ctx.tessellate(out.shapes, out.pixels_per_point);
    renderer.render(
        &mut BufferMutRef::new(&mut image, width, height),
        &shapes,
        &out.textures_delta,
        out.pixels_per_point,
    );
    image.into_iter().map(u32::from_le_bytes).collect()
}

fn draw(p: &egui::Painter, full: Rect, look: &Look) {
    let blue = Color::from_rgb(28, 85, 211);
    p.rect_filled(full, 0, blue);
    let line = Stroke::new(1_f32, Color::from_rgb(15, 52, 140));
    p.rect_stroke(full, 0, line, egui::StrokeKind::Inside);
    let button = |from: f32| Rect::from_min_size(pos2(from, 0.), vec2(BUTTON, HEIGHT));
    let right = full.right();
    let pen = Stroke::new(1.5_f32, Color::WHITE);
    for (part, area) in [
        (Part::Pin, button(0.)),
        (Part::Minimize, button(right - 3. * BUTTON)),
        (Part::Restore, button(right - 2. * BUTTON)),
        (Part::Close, button(right - BUTTON)),
    ] {
        if look.hover == Some(part) {
            let color = match (part, look.pressed) {
                (Part::Close, false) => Color::from_rgb(196, 43, 28),
                (Part::Close, true) => Color::from_rgb(150, 30, 20),
                (_, false) => Color::from_rgb(66, 118, 232),
                (_, true) => Color::from_rgb(15, 60, 160),
            };
            p.rect_filled(area.shrink(1.), 0, color);
        }
        let at = |x: f32, y: f32| area.center() + vec2(x, y);
        match part {
            Part::Pin if look.pinned => {
                p.rect_filled(Rect::from_min_max(at(-3., -7.), at(3., 0.)), 1, pen.color);
                p.line_segment([at(-6., 0.), at(6., 0.)], pen);
                p.line_segment([at(0., 0.), at(0., 7.)], pen);
            }
            // Lies on its side until it is pressed in.
            Part::Pin => {
                let head = Rect::from_min_max(at(0., -3.), at(7., 3.));
                p.rect_stroke(head, 1, pen, egui::StrokeKind::Inside);
                p.line_segment([at(0., -6.), at(0., 6.)], pen);
                p.line_segment([at(-7., 0.), at(0., 0.)], pen);
            }
            Part::Minimize => {
                p.line_segment([at(-5., 0.5), at(5., 0.5)], pen);
            }
            Part::Restore => {
                let front = Rect::from_min_max(at(-5., -2.), at(2., 5.));
                p.rect_stroke(front, 0, pen, egui::StrokeKind::Inside);
                p.line_segment([at(-2., -5.), at(5., -5.)], pen);
                p.line_segment([at(5., -5.), at(5., 2.)], pen);
            }
            Part::Close => {
                p.line_segment([at(-5., -5.), at(5., 5.)], pen);
                p.line_segment([at(-5., 5.), at(5., -5.)], pen);
            }
            Part::Name => {}
        }
    }
    let room = Rect::from_min_max(
        pos2(BUTTON + 4., 0.),
        pos2(right - 3. * BUTTON - 4., HEIGHT),
    );
    // Long names and notices get smaller before they are cut off.
    let layout = |size| {
        let font = FontId::proportional(size);
        p.layout_no_wrap(look.text.clone(), font, Color::WHITE)
    };
    let text = layout(14.);
    let size = 14. * (room.width() / text.size().x).clamp(0.6, 1.);
    let text = layout(size);
    let at = if text.size().x > room.width() {
        Align2::LEFT_CENTER.anchor_size(room.left_center(), text.size())
    } else {
        Align2::CENTER_CENTER.anchor_size(room.center(), text.size())
    };
    p.with_clip_rect(room).galley(at.min, text, Color::WHITE);
}

/// Key combinations that belong to the viewer, in a window and in full screen.
#[derive(Default)]
pub struct Shortcuts {
    modifiers: Vec<u16>,
    /// Keys whose press was used here, and what the remote computer got.
    used: Vec<(u16, Option<u16>)>,
}

const F11: u16 = 0x57;
const BREAK: u16 = 0xe046;
const END: u16 = 0xe04f;
const DELETE: u16 = 0xe053;
const HOME: u16 = 0xe047;
const INSERT: u16 = 0xe052;
const PAGE_UP: u16 = 0xe049;

impl Shortcuts {
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// The key for the remote computer, if it gets one.
    pub fn key(
        &mut self,
        code: u16,
        down: bool,
        full: bool,
        commands: &mut Vec<Command>,
    ) -> Option<u16> {
        if matches!(code, 0x1d | 0xe01d | 0x38 | 0xe038 | 0x2a | 0x36) {
            self.modifiers.retain(|c| *c != code);
            if down {
                self.modifiers.push(code);
            } else {
                // Break comes up as Pause if Ctrl was let go first.
                self.used.retain(|(c, _)| *c != BREAK);
            }
            return Some(code);
        }
        if let Some(i) = self.used.iter().position(|(c, _)| *c == code) {
            let sent = self.used[i].1;
            if !down {
                self.used.remove(i);
            }
            return sent;
        }
        if !down {
            return Some(code);
        }
        let held = |plain| self.modifiers.iter().any(|c| c & 0xff == plain);
        let sent = match code {
            F11 if !full && self.modifiers.is_empty() => {
                commands.push(Command::Toggle);
                None
            }
            BREAK if held(0x1d) && held(0x38) => {
                commands.push(Command::Toggle);
                None
            }
            HOME if held(0x1d) && held(0x38) => {
                commands.push(Command::Game);
                None
            }
            INSERT if held(0x1d) && held(0x38) => {
                commands.push(Command::Numbers);
                None
            }
            PAGE_UP if held(0x1d) && held(0x38) => {
                commands.push(Command::Mouse);
                None
            }
            END if held(0x1d) && held(0x38) => Some(DELETE),
            _ => return Some(code),
        };
        self.used.push((code, sent));
        sent
    }
}

/// Keys that Windows would act on itself, by virtual key code. In full screen
/// they go to the remote computer. `known`: Windows already saw this key go
/// down, so it must also see it come up.
#[derive(Default)]
pub struct Grab(Vec<u32>);

impl Grab {
    pub fn takes(&mut self, key: u32, down: bool, alt: bool, ctrl: bool, known: bool) -> bool {
        let grabbed = self.release(key);
        if !down {
            return grabbed;
        }
        let system = match key {
            0x5b | 0x5c => true, // Windows keys
            0x09 => alt,         // Tab
            0x1b => alt || ctrl, // Esc
            _ => false,
        };
        let takes = grabbed || system && !known;
        if takes {
            self.0.push(key);
        }
        takes
    }

    /// From here on Windows sees this key again. True if it did not before.
    pub fn release(&mut self, key: u32) -> bool {
        let before = self.0.len();
        self.0.retain(|k| *k != key);
        self.0.len() < before
    }
}

#[cfg(windows)]
pub use window::{Screen, place, prepare, scale};

#[cfg(windows)]
mod window {
    use super::{Area, Bar, Command, Grab, Shortcuts};
    use crate::{
        damage::Part,
        monitors::{self, Place},
        native::{self, WINDOW},
        viewer::Event,
    };
    use minifb::{MouseMode, Window};
    use std::{
        cell::RefCell,
        sync::{
            atomic::{AtomicU64, Ordering::Relaxed},
            mpsc,
        },
        thread::JoinHandle,
        time::Instant,
    };

    type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(window: isize, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(window: isize, index: i32) -> isize;
        fn SetWindowPos(w: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, how: u32) -> i32;
        fn GetWindowPlacement(window: isize, placement: *mut [i32; 11]) -> i32;
        fn SetWindowPlacement(window: isize, placement: *const [i32; 11]) -> i32;
        fn GetWindowRect(window: isize, rect: *mut [i32; 4]) -> i32;
        fn GetClientRect(window: isize, rect: *mut [i32; 4]) -> i32;
        fn MonitorFromWindow(window: isize, otherwise: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut [i32; 10]) -> i32;
        fn ShowWindow(window: isize, how: i32) -> i32;
        fn PostMessageW(window: isize, message: u32, wparam: usize, lparam: isize) -> i32;
        fn SetWindowsHookExW(kind: i32, hook: HookProc, module: isize, thread: u32) -> isize;
        fn UnhookWindowsHookEx(hook: isize) -> i32;
        fn CallNextHookEx(hook: isize, code: i32, wparam: usize, lparam: isize) -> isize;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn GetForegroundWindow() -> isize;
        fn GetMessageW(message: *mut [u64; 6], window: isize, first: u32, last: u32) -> i32;
        fn PeekMessageW(m: *mut [u64; 6], window: isize, first: u32, last: u32, how: u32) -> i32;
        fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
        fn SetProcessDPIAware() -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetTickCount64() -> u64;
        fn GetModuleHandleA(name: *const u8) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> *const ();
    }

    /// When the viewer last looked at its events. Keys go back to Windows if
    /// it stops doing that, for example on a dead connection.
    static BEAT: AtomicU64 = AtomicU64::new(0);

    fn handle(window: &Window) -> isize {
        window.get_window_handle() as isize
    }

    /// Before the first window: pixels here are pixels of the screen. Without
    /// this Windows enlarges a smaller picture on a high-DPI display.
    pub fn prepare() {
        // SAFETY: both functions take plain values. The first exists since
        // Windows 10 1703. DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 is -4.
        unsafe {
            let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast());
            let name = c"SetProcessDpiAwarenessContext";
            let set = GetProcAddress(user32, name.as_ptr().cast());
            if set.is_null()
                || std::mem::transmute::<*const (), unsafe extern "system" fn(isize) -> i32>(set)(
                    -4,
                ) == 0
            {
                SetProcessDPIAware();
            }
        }
    }

    pub fn scale(window: isize) -> f32 {
        // SAFETY: exists since Windows 10 1607, takes a window handle.
        let dpi = unsafe {
            let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast());
            let get = GetProcAddress(user32, c"GetDpiForWindow".as_ptr().cast());
            if get.is_null() {
                native::dpi()
            } else {
                std::mem::transmute::<*const (), unsafe extern "system" fn(isize) -> u32>(get)(
                    window,
                )
            }
        };
        (dpi as f32 / 96.).clamp(1., 5.)
    }

    /// The whole monitor the window is on, and the part without the taskbar.
    fn monitor(window: isize) -> Option<([i32; 4], [i32; 4])> {
        let mut info = [0; 10];
        info[0] = 40;
        // SAFETY: MONITORINFO is ten 32-bit values, the first is its size.
        // MONITOR_DEFAULTTONEAREST is 2.
        let ok = unsafe { GetMonitorInfoW(MonitorFromWindow(window, 2), &mut info) } != 0;
        let [_, a, b, c, d, e, f, g, h, _] = info;
        ok.then_some(([a, b, c, d], [e, f, g, h]))
    }

    /// Give a new window exactly this much room inside, in the middle of the
    /// screen. The window library does not know the borders of high-DPI ones.
    pub fn place(window: &mut Window, (width, height): (usize, usize)) {
        window.update();
        let window = handle(window);
        let (mut outer, mut inner) = ([0; 4], [0; 4]);
        // SAFETY: our own window, and RECTs of four 32-bit values.
        // 0x14 is SWP_NOZORDER | SWP_NOACTIVATE.
        unsafe {
            GetWindowRect(window, &mut outer);
            GetClientRect(window, &mut inner);
            let Some((_, area)) = monitor(window) else {
                return;
            };
            let w = outer[2] - outer[0] - inner[2] + width as i32;
            let h = outer[3] - outer[1] - inner[3] + height as i32;
            let x = area[0] + (area[2] - area[0] - w).max(0) / 2;
            let y = area[1] + (area[3] - area[1] - h).max(0) / 2;
            SetWindowPos(window, 0, x, y, w, h, 0x14);
        }
    }

    pub struct Screen {
        bar: Bar,
        keys: Shortcuts,
        /// Style and place of the window while it covers the screen.
        before: Option<(isize, [i32; 11])>,
        hook: Option<Hook>,
        /// Use all monitors, each with this many pixels on its longer side at most.
        edge: Option<u32>,
        /// How many monitors the server takes.
        allowed: u32,
        /// As the server should have them, while the window covers all.
        monitors: Option<Vec<Place>>,
    }

    impl Screen {
        pub fn new(name: String, edge: Option<u32>) -> Self {
            Self {
                bar: Bar::new(name),
                keys: Shortcuts::default(),
                before: None,
                hook: None,
                edge,
                allowed: 0,
                monitors: None,
            }
        }

        pub fn monitors(&self) -> Option<&[Place]> {
            self.monitors.as_deref()
        }

        pub fn allow(&mut self, monitors: u32) {
            if self.edge.is_some() && self.allowed != monitors {
                self.allowed = monitors;
                // Full screen may be on already.
                native::DISPLAY_CHANGED.set(true);
            }
        }

        pub fn tell(&mut self, notice: String) {
            self.bar.tell(notice, Instant::now());
        }

        /// Take out what is meant for the viewer, and do it. True: release all
        /// keys on the remote computer, the window has changed.
        pub fn step(&mut self, window: &Window, events: &mut Vec<Event>, active: bool) -> bool {
            // SAFETY: no conditions.
            BEAT.store(unsafe { GetTickCount64() }, Relaxed);
            let now = Instant::now();
            let full = self.before.is_some();
            let width = window.get_size().0;
            let mut commands = Vec::new();
            if native::WANTED.take() && !full {
                commands.push(Command::Toggle);
            }
            events.retain_mut(|event| match event {
                Event::Key(code, down) => {
                    let sent = self.keys.key(*code, *down, full, &mut commands);
                    *code = sent.unwrap_or(0);
                    sent.is_some()
                }
                _ if full => self.bar.event(event, width, now, &mut commands),
                _ => true,
            });
            if !active {
                self.keys.forget();
                self.bar.forget();
            }
            if full {
                let inside = window.get_unscaled_mouse_pos(MouseMode::Discard).is_some();
                self.bar.tick(inside, now);
                if native::DISPLAY_CHANGED.take() {
                    self.cover(window);
                }
            }
            let changed = !commands.is_empty();
            for command in commands {
                match command {
                    Command::Toggle => {
                        if !self.leave(window) {
                            self.enter(window);
                        }
                    }
                    Command::Game => native::GAME.set(true),
                    Command::Numbers => native::NUMBERS.set(true),
                    Command::Mouse => native::MOUSE.set(true),
                    // SAFETY: our own window. SW_MINIMIZE is 6.
                    Command::Minimize => unsafe {
                        self.hook = None;
                        ShowWindow(handle(window), 6);
                    },
                    // SAFETY: our own window. This is WM_CLOSE.
                    Command::Close => unsafe {
                        PostMessageW(handle(window), 0x10, 0, 0);
                    },
                }
            }
            if self.before.is_none() || !native::focused() {
                self.hook = None;
            } else if self.hook.is_none() {
                self.hook = Hook::start();
            }
            changed
        }

        /// Without the picture of the bar, the desktop under it must be drawn.
        pub fn lift(&mut self, pixels: &mut [u32], window: (usize, usize)) -> bool {
            self.before.is_some() && self.bar.lift(pixels, window)
        }

        /// Returns the same as `bar`.
        pub fn paint(&mut self, pixels: &mut [u32], window: (usize, usize)) -> Option<Part> {
            // A minimized window has no room for it.
            if self.before.is_none() || window.0 < 200 {
                return None;
            }
            self.bar.paint(pixels, window);
            self.bar(window)
        }

        /// Where the bar is now, if it is in sight.
        pub fn bar(&self, window: (usize, usize)) -> Option<Part> {
            if self.before.is_none() || window.0 < 200 {
                return None;
            }
            let Area {
                left,
                top,
                width,
                rows,
                ..
            } = self.bar.area(window.0);
            let bottom = (top + rows).min(window.1);
            (rows > 0).then_some([left, top, left + width, bottom])
        }

        pub fn enter(&mut self, window: &Window) {
            let handle = handle(window);
            let mut place = [0; 11];
            place[0] = 44;
            // SAFETY: our own window. WINDOWPLACEMENT is eleven 32-bit values,
            // the first is its size, the third how the window is shown.
            unsafe {
                if GetWindowPlacement(handle, &mut place) == 0 {
                    return;
                }
                if place[2] == 2 {
                    ShowWindow(handle, 9);
                }
                place[2] = 1;
                // Without WS_MAXIMIZE, which Windows would restore wrongly.
                let style = GetWindowLongPtrW(handle, -16) & !0x0100_0000;
                self.before = Some((style, place));
                // Out: WS_OVERLAPPEDWINDOW. In: WS_POPUP, and WS_SYSMENU with
                // WS_MINIMIZEBOX for a click on the taskbar button.
                let plain = style & !0x00cf_0000 | 0x800a_0000;
                SetWindowLongPtrW(handle, -16, plain);
            }
            native::FULL.set(true);
            self.cover(window);
            self.bar.enter(scale(handle), Instant::now());
        }

        fn cover(&mut self, window: &Window) {
            let handle = handle(window);
            self.monitors = None;
            self.bar.room = None;
            let mut place = monitor(handle).map(|(whole, _)| whole);
            let here = monitors::here();
            if let Some(edge) = self.edge
                && (2..=self.allowed as usize).contains(&here.len())
                && let Some(there) = monitors::shrunk(&here, edge)
            {
                let all = monitors::around(&here);
                self.monitors = Some(there);
                self.bar.room = Some([-all[0], -all[1], here[0][2]].map(|at| at as usize));
                place = Some(all);
            }
            if let Some([left, top, right, bottom]) = place {
                // SAFETY: our own window. SWP_FRAMECHANGED | SWP_NOOWNERZORDER.
                unsafe { SetWindowPos(handle, 0, left, top, right - left, bottom - top, 0x220) };
            }
            self.bar.scale = scale(handle);
        }

        /// Back to the window as it was. False if there is no full screen.
        pub fn leave(&mut self, window: &Window) -> bool {
            self.hook = None;
            let Some((style, place)) = self.before.take() else {
                return false;
            };
            native::FULL.set(false);
            self.monitors = None;
            let handle = handle(window);
            // SAFETY: our own window, with the values it had. SWP_NOSIZE |
            // SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOOWNERZORDER.
            unsafe {
                SetWindowLongPtrW(handle, -16, style);
                SetWindowPlacement(handle, &place);
                SetWindowPos(handle, 0, 0, 0, 0, 0, 0x227);
            }
            true
        }
    }

    thread_local! {
        static GRAB: RefCell<Grab> = RefCell::default();
    }

    // Has a thread of its own: Windows holds back every key on the computer
    // until this returns, and drops a hook that is too slow.
    unsafe extern "system" fn keyboard(code: i32, wparam: usize, lparam: isize) -> isize {
        if code == 0 {
            // SAFETY: a KBDLLHOOKSTRUCT, alive during this call: virtual key,
            // scancode, flags, time.
            let [key, _, flags, time] = unsafe { *(lparam as *const [u32; 4]) };
            let down = wparam & 1 == 0;
            let alt = flags & 0x20 != 0;
            // SAFETY: no conditions. The state is the one before this event.
            let pressed = |key: u32| unsafe { GetAsyncKeyState(key as i32) } < 0;
            // SAFETY: no conditions.
            let ours = unsafe {
                GetForegroundWindow() == WINDOW.load(Relaxed)
                    && GetTickCount64().saturating_sub(BEAT.load(Relaxed)) < 1000
            };
            let taken = GRAB.with_borrow_mut(|grab| {
                if down && !ours {
                    grab.release(key);
                    return false;
                }
                grab.takes(key, down, alt, pressed(0x11), pressed(key))
            });
            let scancode = match key {
                0x09 => 0x0f,
                0x1b => 0x01,
                key => 0xe000 | key, // Windows keys: the numbers are the same.
            };
            if taken {
                let wparam = scancode as usize | usize::from(down) << 16;
                // SAFETY: only plain values go to our own window.
                unsafe {
                    PostMessageW(WINDOW.load(Relaxed), native::GRABBED, wparam, time as isize);
                }
                return 1;
            }
        }
        // SAFETY: passes on what came in.
        unsafe { CallNextHookEx(0, code, wparam, lparam) }
    }

    /// Exists only while the full-screen window has the focus. It also ends
    /// with the process, however that ends.
    struct Hook {
        thread: u32,
        worker: Option<JoinHandle<()>>,
    }

    impl Hook {
        fn start() -> Option<Self> {
            let (sender, ready) = mpsc::channel();
            let run = move || {
                let mut message = [0; 6];
                // SAFETY: MSG has 48 bytes. The first call creates the queue
                // that `drop` posts to. The hook is removed by its own thread.
                unsafe {
                    PeekMessageW(&mut message, 0, 0, 0, 0);
                    let module = GetModuleHandleA(std::ptr::null());
                    let hook = SetWindowsHookExW(13, keyboard, module, 0);
                    let _ = sender.send(GetCurrentThreadId());
                    while GetMessageW(&mut message, 0, 0, 0) > 0 {}
                    UnhookWindowsHookEx(hook);
                }
            };
            let name = std::thread::Builder::new().name("keyboard".into());
            let worker = name.spawn(run).ok()?;
            Some(Self {
                thread: ready.recv().ok()?,
                worker: Some(worker),
            })
        }
    }

    impl Drop for Hook {
        fn drop(&mut self) {
            // SAFETY: posts WM_QUIT to our own thread.
            let told = unsafe { PostThreadMessageW(self.thread, 0x12, 0, 0) } != 0;
            if told && let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: usize = 1920;

    struct Hand {
        bar: Bar,
        now: Instant,
        commands: Vec<Command>,
    }

    impl Hand {
        fn new() -> Self {
            let mut bar = Bar::new("desk.example".into());
            let now = Instant::now();
            bar.enter(1., now);
            let commands = Vec::new();
            Self { bar, now, commands }
        }

        /// True if the remote computer gets the event.
        fn does(&mut self, event: Event) -> bool {
            self.bar.event(&event, WINDOW, self.now, &mut self.commands)
        }

        fn click(&mut self, x: f32, y: f32) -> [bool; 3] {
            [
                self.does(Event::Move(x, y)),
                self.does(Event::Button(MouseButton::Left, true)),
                self.does(Event::Button(MouseButton::Left, false)),
            ]
        }

        fn wait(&mut self, ms: u64) {
            for _ in 0..ms / 10 {
                self.now += Duration::from_millis(10);
                self.bar.tick(true, self.now);
            }
        }

        fn rows(&self) -> usize {
            self.bar.area(WINDOW).rows
        }
    }

    #[test]
    fn bar_stays_on_the_main_monitor() {
        // The main one is the right half, 100 rows down.
        let mut hand = Hand::new();
        hand.bar.room = Some([960, 100, 960]);
        hand.wait(100);
        let area = hand.bar.area(WINDOW);
        assert_eq!((area.top, area.left + area.width / 2), (100, 1440));
        // Its close button is there, and nothing at the same place on the other one.
        let (x, y) = ((area.left + area.width - 10) as f32, 110.);
        assert_eq!(hand.click(x - 960., y), [true; 3]);
        assert!(hand.commands.is_empty());
        assert_eq!(hand.click(x, y), [false; 3]);
        assert_eq!(hand.commands.len(), 1);
        // The edge counts below the top of the main monitor only.
        hand.does(Event::Move(100., 0.));
        assert!(hand.bar.edge.is_none());
        hand.does(Event::Move(1000., 100.));
        assert!(hand.bar.edge.is_some());
        // Only the bar's own rows are painted, and cleared again.
        let mut pixels = vec![7; WINDOW * 200];
        hand.bar.paint(&mut pixels, (WINDOW, 200));
        assert!(pixels[..WINDOW * 100].iter().all(|p| *p == 7));
        assert_ne!(pixels[WINDOW * 105 + 1440], 7);
        hand.bar.out = 0.;
        assert!(hand.bar.lift(&mut pixels, (WINDOW, 200)));
        assert_eq!(pixels[WINDOW * 105 + 1440], 0);
        // A window that became smaller has the bar in the middle.
        assert_eq!(hand.bar.area(800).left + area.width / 2, 400);
    }

    #[test]
    fn bar_hit_areas_and_commands() {
        let mut hand = Hand::new();
        let (left, right) = (730., 1190.);
        for (x, y, part) in [
            (left - 1., 5., None),
            (left, 0., Some(Part::Pin)),
            (left + 41., 29., Some(Part::Pin)),
            (left + 43., 5., Some(Part::Name)),
            (right - 127., 5., Some(Part::Name)),
            (right - 126., 5., Some(Part::Minimize)),
            (right - 84., 5., Some(Part::Restore)),
            (right - 42., 5., Some(Part::Close)),
            (right - 1., 29., Some(Part::Close)),
            (right, 5., None),
            (960., 30., None),
        ] {
            assert_eq!(hand.bar.part((x, y), WINDOW), part, "{x} {y}");
        }
        for (from_right, command) in [
            (100., Command::Minimize),
            (60., Command::Toggle),
            (20., Command::Close),
        ] {
            assert_eq!(hand.click(right - from_right, 10.), [false; 3]);
            assert_eq!(hand.commands.pop(), Some(command));
        }
        // Beside the bar and under it everything is for the remote computer.
        assert_eq!(hand.click(300., 10.), [true; 3]);
        assert_eq!(hand.click(960., 31.), [true; 3]);
        assert!(hand.does(Event::Wheel(true, 120)));
        assert!(hand.does(Event::Key(0x1e, true)));
        assert!(hand.commands.is_empty());
        // A press that leaves its button does nothing, on either side.
        hand.does(Event::Move(right - 20., 10.));
        assert!(!hand.does(Event::Wheel(true, 120)));
        assert!(!hand.does(Event::Button(MouseButton::Left, true)));
        assert!(!hand.does(Event::Move(960., 500.)));
        assert!(!hand.does(Event::Button(MouseButton::Right, true)));
        assert!(!hand.does(Event::Button(MouseButton::Right, false)));
        assert!(!hand.does(Event::Button(MouseButton::Left, false)));
        assert!(hand.commands.is_empty());
        // A drag on the remote desktop goes on over the bar.
        assert!(hand.does(Event::Move(960., 500.)));
        assert!(hand.does(Event::Button(MouseButton::Left, true)));
        assert!(hand.does(Event::Move(right - 20., 10.)));
        assert!(hand.does(Event::Button(MouseButton::Left, false)));
        assert!(hand.commands.is_empty());
        // Twice the size on a high-DPI screen, never wider than the window.
        hand.bar.scale = 2.;
        assert_eq!(hand.bar.part((1410., 59.), WINDOW), Some(Part::Close));
        assert_eq!(hand.bar.area(700).width, 700);
        assert_eq!(hand.bar.area(1).left, 0);
    }

    #[test]
    fn bar_comes_and_goes() {
        let mut hand = Hand::new();
        hand.wait(3900);
        assert_eq!(hand.rows(), 30);
        hand.wait(400);
        assert_eq!(hand.rows(), 0);
        // Out of sight it takes no clicks.
        assert_eq!(hand.click(960., 5.), [true; 3]);
        // Crossing the edge is not enough, resting there is.
        hand.does(Event::Move(300., 0.));
        hand.wait(100);
        hand.does(Event::Move(300., 40.));
        hand.wait(500);
        assert_eq!(hand.rows(), 0);
        hand.does(Event::Move(960., 0.));
        hand.wait(500);
        assert_eq!(hand.rows(), 30);
        // It stays under the pointer, then goes.
        hand.does(Event::Move(960., 10.));
        hand.wait(5000);
        assert_eq!(hand.rows(), 30);
        hand.does(Event::Move(960., 300.));
        hand.wait(1000);
        assert_eq!(hand.rows(), 0);
        // Pinned it stays. A pointer on another screen does not hold it.
        hand.does(Event::Move(960., 0.));
        hand.wait(500);
        hand.click(740., 10.);
        hand.does(Event::Move(960., 300.));
        hand.wait(5000);
        assert_eq!(hand.rows(), 30);
        hand.click(740., 10.);
        hand.bar.tick(false, hand.now);
        hand.wait(1000);
        assert_eq!(hand.rows(), 0);
        // A drag on the remote desktop does not call it.
        hand.does(Event::Move(960., 300.));
        hand.does(Event::Button(MouseButton::Left, true));
        hand.does(Event::Move(960., 0.));
        hand.wait(1000);
        assert_eq!(hand.rows(), 0);
        // A release that never came, because the focus went, blocks nothing.
        hand.bar.forget();
        hand.does(Event::Move(960., 0.));
        hand.wait(500);
        assert_eq!(hand.rows(), 30);
        // Something to say brings it back too.
        hand.does(Event::Move(960., 300.));
        hand.wait(1000);
        hand.bar.tell("Too large".into(), hand.now);
        hand.wait(300);
        assert_eq!(hand.rows(), 30);
        hand.wait(9000);
        assert_eq!(hand.rows(), 0);
        assert!(hand.commands.is_empty());
    }

    #[test]
    fn bar_moves_sideways_and_leaves_no_trace() {
        let mut hand = Hand::new();
        let size = (WINDOW, 60);
        let desktop = vec![0x123456; size.0 * size.1];
        let mut pixels = desktop.clone();
        hand.bar.paint(&mut pixels, size);
        let changed = |pixels: &[u32]| {
            let row = &pixels[5 * WINDOW..6 * WINDOW];
            let at = |p: &u32| *p != 0x123456;
            (row.iter().position(at), row.iter().rposition(at))
        };
        assert_eq!(changed(&pixels), (Some(730), Some(1189)));
        assert!(!hand.bar.lift(&mut pixels, size));
        hand.does(Event::Move(900., 10.));
        hand.does(Event::Button(MouseButton::Left, true));
        hand.does(Event::Move(1000., 200.));
        assert_eq!(hand.bar.area(WINDOW).left, 830);
        assert!(hand.bar.lift(&mut pixels, size));
        // The viewer draws the desktop again after a lift.
        pixels.copy_from_slice(&desktop);
        hand.bar.paint(&mut pixels, size);
        assert_eq!(changed(&pixels), (Some(830), Some(1289)));
        for (x, left) in [(-500., 0), (5000., WINDOW - 460)] {
            hand.does(Event::Move(x, 10.));
            assert_eq!(hand.bar.area(WINDOW).left, left);
        }
        hand.does(Event::Button(MouseButton::Left, false));
        // A smaller window after that.
        hand.bar.lift(&mut vec![0; 300 * 20], (300, 20));

        if let Some(dir) = std::env::var_os("BREEZE_TEST_PREVIEWS") {
            hand.does(Event::Move(1900., 10.));
            for (name, scale, pinned) in [("bar.png", 1., false), ("bar-150.png", 1.5, true)] {
                hand.bar.scale = scale;
                hand.bar.pinned = pinned;
                let size = (700, 60);
                let mut pixels = vec![0x808080; size.0 * size.1];
                hand.bar.paint(&mut pixels, size);
                let rgb: Vec<u8> = pixels
                    .iter()
                    .flat_map(|p| p.to_be_bytes().into_iter().skip(1))
                    .collect();
                let path = std::path::Path::new(&dir).join(name);
                let kind = xcap::image::ColorType::Rgb8;
                xcap::image::save_buffer(path, &rgb, size.0 as u32, size.1 as u32, kind).unwrap();
            }
        }
    }

    #[test]
    fn shortcuts_and_the_keys_after_them() {
        let mut keys = Shortcuts::default();
        let mut commands = Vec::new();
        let mut key = |code, down, full| {
            let sent = keys.key(code, down, full, &mut commands);
            (sent, commands.pop())
        };
        // F11 goes in. Its repeats and its release go nowhere.
        assert_eq!(key(F11, true, false), (None, Some(Command::Toggle)));
        assert_eq!(key(F11, true, true), (None, None));
        assert_eq!(key(F11, false, true), (None, None));
        // In full screen it is a key like any other, and so it is with Alt.
        assert_eq!(key(F11, true, true), (Some(F11), None));
        assert_eq!(key(F11, false, true), (Some(F11), None));
        assert_eq!(key(0x38, true, false), (Some(0x38), None));
        assert_eq!(key(F11, true, false), (Some(F11), None));
        assert_eq!(key(F11, false, false), (Some(F11), None));
        assert_eq!(key(END, true, false), (Some(END), None));
        assert_eq!(key(END, false, false), (Some(END), None));
        // With Ctrl as well, two more belong to the viewer.
        assert_eq!(key(HOME, true, false), (Some(HOME), None));
        assert_eq!(key(HOME, false, false), (Some(HOME), None));
        key(0xe01d, true, true);
        assert_eq!(key(HOME, true, true), (None, Some(Command::Game)));
        assert_eq!(key(HOME, false, true), (None, None));
        assert_eq!(key(INSERT, true, true), (None, Some(Command::Numbers)));
        assert_eq!(key(INSERT, false, true), (None, None));
        assert_eq!(key(PAGE_UP, true, true), (None, Some(Command::Mouse)));
        assert_eq!(key(PAGE_UP, false, true), (None, None));
        // Ctrl+Alt+End is Ctrl+Alt+Del, also when Ctrl comes up first.
        assert_eq!(key(END, true, true), (Some(DELETE), None));
        key(0xe01d, false, true);
        assert_eq!(key(END, false, true), (Some(DELETE), None));
        assert_eq!(key(BREAK, true, true), (Some(BREAK), None));
        assert_eq!(key(BREAK, false, true), (Some(BREAK), None));
        key(0x1d, true, true);
        for full in [true, false] {
            assert_eq!(key(BREAK, true, full), (None, Some(Command::Toggle)));
            assert_eq!(key(BREAK, false, !full), (None, None));
        }
        for full in [true, false] {
            assert_eq!(key(BREAK, true, full), (None, Some(Command::Toggle)));
            assert_eq!(key(BREAK, true, !full), (None, None));
            key(0x1d, false, !full);
            key(0x1d, true, !full);
        }
    }

    #[test]
    fn windows_sees_every_key_it_saw_before() {
        const WIN: u32 = 0x5b;
        const TAB: u32 = 0x09;
        let mut grab = Grab::default();
        // Held since before full screen, for example from Win+Up.
        assert!(!grab.takes(WIN, true, false, false, true));
        assert!(!grab.takes(WIN, false, false, false, true));
        // Pressed in full screen: press, repeat and release are all taken.
        assert!(grab.takes(WIN, true, false, false, false));
        assert!(grab.takes(WIN, true, false, false, false));
        assert!(grab.takes(WIN, false, false, false, false));
        assert!(!grab.takes(WIN, false, false, false, false));
        // Alt+Tab, also when Alt comes up first. Tab alone is a normal key.
        assert!(grab.takes(TAB, true, true, false, false));
        assert!(grab.takes(TAB, false, false, false, false));
        assert!(!grab.takes(TAB, true, false, false, false));
        assert!(!grab.takes(TAB, false, false, false, true));
        // Ctrl+Esc and Alt+Esc.
        assert!(grab.takes(0x1b, true, false, true, false));
        assert!(grab.release(0x1b));
        assert!(!grab.takes(0x1b, false, false, true, false));
        assert!(!grab.takes(0x1b, true, false, false, false));
        assert!(!grab.takes(0x41, true, true, true, false));
    }
}
