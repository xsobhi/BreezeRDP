//! What changed on an X11 screen, its pixels, its pointer shape and its size.
//! XDamage reports nothing while the desktop is idle, so nothing runs then.
use crate::{delta::Rect, displays::Picture, gfx::Wake};
use anyhow::{Context, Result, ensure};
use ironrdp_server::{DesktopSize, DisplayUpdate, RGBAPointer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    errors::ReplyError,
    protocol::{
        ErrorKind, Event,
        damage::{self, ConnectionExt as _},
        randr::{self, ConnectionExt as _},
        shm::{self, ConnectionExt as _},
        xfixes::{self, ConnectionExt as _},
        xproto::{self, ConnectionExt as _},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

/// Largest screen `breezerdp session` starts its X server with. Xvfb can
/// shrink and grow within this size but never beyond it.
pub const LARGEST: DesktopSize = DesktopSize {
    width: 5120,
    height: 2880,
};

struct Shared {
    ptr: *mut u32,
    seg: shm::Seg,
    pixels: usize,
}

#[derive(Default)]
struct Events {
    damage: AtomicBool,
    cursor: AtomicBool,
    closed: AtomicBool,
}

#[derive(PartialEq)]
pub struct Cursor {
    width: u16,
    height: u16,
    hot: (u16, u16),
    /// Premultiplied ARGB, top row first.
    pixels: Vec<u32>,
}

/// Pointer shapes the client has. It draws the pointer itself, so moving it
/// costs nothing and never waits for a picture.
pub struct Pointers {
    known: Vec<Cursor>,
    next: usize,
    slots: usize,
    largest: u16,
}

impl Pointers {
    pub fn new(slots: u16, largest: u16) -> Self {
        Self {
            known: Vec::new(),
            next: 0,
            slots: usize::from(slots).min(32),
            largest,
        }
    }

    pub fn show(&mut self, cursor: Cursor) -> DisplayUpdate {
        if cursor.pixels.iter().all(|p| p >> 24 == 0) {
            return DisplayUpdate::HidePointer;
        }
        if self.slots == 0 || cursor.width.max(cursor.height) > self.largest {
            return DisplayUpdate::DefaultPointer;
        }
        if let Some(index) = self.known.iter().position(|c| *c == cursor) {
            return DisplayUpdate::CachedPointer(index as u16);
        }
        let straight = |p: &u32| {
            let [b, g, r, a] = p.to_le_bytes();
            let full = |c: u8| (u32::from(c) * 255 / u32::from(a).max(1)).min(255) as u8;
            [full(b), full(g), full(r), a]
        };
        let rows = cursor.pixels.rchunks_exact(cursor.width.into());
        let pointer = RGBAPointer {
            cache_index: self.next as u16,
            width: cursor.width,
            height: cursor.height,
            hot_x: cursor.hot.0.min(cursor.width - 1),
            hot_y: cursor.hot.1.min(cursor.height - 1),
            data: rows.flatten().flat_map(straight).collect(),
        };
        if self.next < self.known.len() {
            self.known[self.next] = cursor;
        } else {
            self.known.push(cursor);
        }
        self.next = (self.next + 1) % self.slots;
        DisplayUpdate::RGBAPointer(pointer)
    }
}

pub struct Screen {
    conn: Arc<RustConnection>,
    root: xproto::Window,
    /// Receives the message that ends the event thread.
    quit: xproto::Window,
    damage: damage::Damage,
    region: xfixes::Region,
    memory: Shared,
    events: Arc<Events>,
    /// Report the whole screen next time.
    pub whole: bool,
    pub width: usize,
    pub height: usize,
}

// The shared memory belongs to this value alone and is only read through it.
unsafe impl Send for Screen {}

fn attach(conn: &RustConnection, pixels: usize) -> Result<Shared> {
    // SAFETY: a new private segment, checked before use and marked for removal
    // as soon as both sides are attached so that a crash cannot leak it.
    unsafe {
        let id = libc::shmget(libc::IPC_PRIVATE, pixels * 4, libc::IPC_CREAT | 0o600);
        ensure!(
            id >= 0,
            "Shared memory: {}",
            std::io::Error::last_os_error()
        );
        let ptr = libc::shmat(id, std::ptr::null(), 0);
        let seg = conn.generate_id()?;
        let attached = conn.shm_attach(seg, id as u32, false)?.check();
        libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
        ensure!(ptr as isize != -1, "Shared memory could not be attached");
        attached.context("The X server cannot use shared memory")?;
        Ok(Shared {
            ptr: ptr.cast(),
            seg,
            pixels,
        })
    }
}

fn detach(conn: &RustConnection, memory: &Shared) {
    let _ = conn.shm_detach(memory.seg);
    // SAFETY: attached in `attach`, detached once.
    unsafe { libc::shmdt(memory.ptr.cast()) };
}

impl Screen {
    /// `display` like ":1", or the one of this process.
    pub fn open(display: Option<&str>, wake: Arc<Wake>) -> Result<Self> {
        let (conn, number) =
            RustConnection::connect(display).context("Cannot open the X display")?;
        let screen = &conn.setup().roots[number];
        let (root, depth) = (screen.root, screen.root_depth);
        let size = (screen.width_in_pixels, screen.height_in_pixels);
        ensure!(
            (depth == 24 || depth == 32)
                && conn.setup().image_byte_order == xproto::ImageOrder::LSB_FIRST,
            "The X screen needs 24-bit colour"
        );
        conn.damage_query_version(1, 1)?.reply()?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.shm_query_version()?.reply()?;
        let (damage, region, quit) = (
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
        );
        conn.xfixes_create_region(region, &[])?;
        conn.damage_create(damage, root, damage::ReportLevel::NON_EMPTY)?;
        conn.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)?;
        conn.create_window(
            0,
            quit,
            root,
            0,
            0,
            1,
            1,
            0,
            xproto::WindowClass::INPUT_ONLY,
            0,
            &Default::default(),
        )?
        .check()?;
        let pixels = usize::from(size.0) * usize::from(size.1);
        let memory = attach(&conn, pixels)?;
        let conn = Arc::new(conn);
        let events = Arc::new(Events::default());
        events.damage.store(true, Ordering::Release);
        events.cursor.store(true, Ordering::Release);
        let (events2, conn2) = (events.clone(), conn.clone());
        std::thread::Builder::new()
            .name("x11 events".into())
            .spawn(move || {
                loop {
                    match conn2.wait_for_event() {
                        Ok(Event::DamageNotify(_)) => events2.damage.store(true, Ordering::Release),
                        Ok(Event::XfixesCursorNotify(_)) => {
                            events2.cursor.store(true, Ordering::Release)
                        }
                        Ok(Event::ClientMessage(e)) if e.window == quit => return,
                        Ok(_) => continue,
                        Err(_) => {
                            events2.closed.store(true, Ordering::Release);
                            wake.set();
                            return;
                        }
                    }
                    wake.set();
                }
            })?;
        Ok(Self {
            conn,
            root,
            quit,
            damage,
            region,
            memory,
            events,
            whole: true,
            width: size.0.into(),
            height: size.1.into(),
        })
    }

    /// Changed rectangles since the last call. None if the screen has another
    /// size now: everything has to be read again.
    pub fn changes(&mut self) -> Result<Option<Vec<Rect>>> {
        ensure!(
            !self.events.closed.load(Ordering::Acquire),
            "The X display closed"
        );
        if !self.events.damage.swap(false, Ordering::AcqRel) && !self.whole {
            return Ok(Some(Vec::new()));
        }
        self.conn.damage_subtract(self.damage, NONE, self.region)?;
        let region = self.conn.xfixes_fetch_region(self.region)?;
        let size = self.conn.get_geometry(self.root)?;
        let (region, size) = (region.reply()?, size.reply()?);
        let (w, h) = (usize::from(size.width), usize::from(size.height));
        if (w, h) != (self.width, self.height) {
            if self.memory.pixels < w * h {
                let memory = attach(&self.conn, w * h)?;
                detach(&self.conn, &std::mem::replace(&mut self.memory, memory));
            }
            (self.width, self.height) = (w, h);
            self.whole = true;
            return Ok(None);
        }
        if std::mem::take(&mut self.whole) {
            return Ok(Some(vec![Rect { x: 0, y: 0, w, h }]));
        }
        // Many small pieces cost a round trip each. Their bounds cost one.
        let all = if region.rectangles.len() > 24 {
            vec![region.extents]
        } else {
            region.rectangles
        };
        Ok(Some(
            all.into_iter()
                .filter_map(|r| {
                    let clip = |at: i16, len: u16, max: usize| {
                        let end = (i64::from(at) + i64::from(len)).clamp(0, max as i64) as usize;
                        let start = usize::try_from(at).unwrap_or(0).min(end);
                        (start, end - start)
                    };
                    let ((x, w), (y, h)) = (clip(r.x, r.width, w), clip(r.y, r.height, h));
                    (w > 0 && h > 0).then_some(Rect { x, y, w, h })
                })
                .collect(),
        ))
    }

    /// Pixels of one rectangle, row after row. The top byte is undefined.
    /// None if the screen just became smaller than that.
    pub fn read(&mut self, r: Rect) -> Result<Option<&[u32]>> {
        ensure!(r.w * r.h <= self.memory.pixels, "Rectangle too large");
        let answer = self
            .conn
            .shm_get_image(
                self.root,
                r.x as i16,
                r.y as i16,
                r.w as u16,
                r.h as u16,
                !0,
                xproto::ImageFormat::Z_PIXMAP.into(),
                self.memory.seg,
                0,
            )?
            .reply();
        match answer {
            Err(ReplyError::X11Error(e)) if e.error_kind == ErrorKind::Match => {
                self.whole = true;
                return Ok(None);
            }
            answer => answer.context("Cannot read the X screen")?,
        };
        // SAFETY: the server finished writing before its reply, the next
        // request needs &mut self, and the length is inside the segment.
        Ok(Some(unsafe {
            std::slice::from_raw_parts(self.memory.ptr, r.w * r.h)
        }))
    }

    /// The pointer shape, if it changed.
    pub fn cursor(&self) -> Result<Option<Cursor>> {
        if !self.events.cursor.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let c = self.conn.xfixes_get_cursor_image()?.reply()?;
        Ok(Some(Cursor {
            width: c.width,
            height: c.height,
            hot: (c.xhot, c.yhot),
            pixels: c.cursor_image,
        }))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        detach(&self.conn, &self.memory);
        let stop = xproto::ClientMessageEvent::new(32, self.quit, self.root, [0u32; 5]);
        let _ = self
            .conn
            .send_event(false, self.quit, xproto::EventMask::NO_EVENT, stop);
        let _ = self.conn.flush();
    }
}

/// Give the virtual X screen another size and return the size it has now.
pub fn resize(display: &str, size: DesktopSize, scale: u32) -> Result<DesktopSize> {
    let (conn, number) = RustConnection::connect(Some(display))?;
    let root = conn.setup().roots[number].root;
    let range = conn.randr_get_screen_size_range(root)?.reply()?;
    let (w, h) = (
        size.width.clamp(range.min_width.max(200), range.max_width),
        size.height
            .clamp(range.min_height.max(200), range.max_height),
    );
    let res = conn.randr_get_screen_resources_current(root)?.reply()?;
    let output = *res.outputs.first().context("The X screen has no output")?;
    let crtc = *res.crtcs.first().context("The X screen has no CRTC")?;
    let now = conn
        .randr_get_crtc_info(crtc, res.config_timestamp)?
        .reply()?;
    let name = format!("breeze-{w}x{h}");
    let mut names = res.names.as_slice();
    let mut old = Vec::new();
    let mut mode = None;
    for info in &res.modes {
        let (this, rest) = names.split_at(usize::from(info.name_len).min(names.len()));
        names = rest;
        if this == name.as_bytes() {
            mode = Some(info.id);
        } else if this.starts_with(b"breeze-") {
            old.push(info.id);
        }
    }
    let mode = match mode {
        Some(mode) => mode,
        None => {
            let info = randr::ModeInfo {
                width: w,
                height: h,
                dot_clock: u32::from(w) * u32::from(h) * 60,
                hsync_start: w,
                hsync_end: w,
                htotal: w,
                vsync_start: h,
                vsync_end: h,
                vtotal: h,
                name_len: name.len() as u16,
                ..Default::default()
            };
            let id = conn
                .randr_create_mode(root, info, name.as_bytes())?
                .reply()?
                .mode;
            conn.randr_add_output_mode(output, id)?.check()?;
            id
        }
    };
    // A screen at 100% has 96 dots per inch.
    let mm = |pixels: u16| u32::from(pixels) * 2540 / (96 * scale.clamp(100, 500));
    // The desktop must never see a moment without a monitor: grow the screen,
    // switch the monitor, then shrink the screen.
    conn.grab_server()?;
    conn.randr_set_screen_size(root, w.max(now.width), h.max(now.height), mm(w), mm(h))?;
    let set = conn
        .randr_set_crtc_config(
            crtc,
            CURRENT_TIME,
            res.config_timestamp,
            0,
            0,
            mode,
            randr::Rotation::ROTATE0,
            &[output],
        )?
        .reply();
    conn.randr_set_screen_size(root, w, h, mm(w), mm(h))?;
    conn.ungrab_server()?;
    if mode != now.mode {
        for id in old {
            conn.randr_delete_output_mode(output, id)?;
            conn.randr_destroy_mode(id)?;
        }
    }
    let got = conn.get_geometry(root)?.reply()?;
    set?;
    Ok(DesktopSize {
        width: got.width,
        height: got.height,
    })
}

/// Move the pointer by nothing, which counts as use of the computer.
pub fn poke(display: &str) -> Result<()> {
    const RELATIVE: u8 = 1;
    let (conn, _) = RustConnection::connect(Some(display))?;
    conn.xtest_fake_input(xproto::MOTION_NOTIFY_EVENT, RELATIVE, 0, NONE, 0, 0, 0)?
        .check()?;
    Ok(())
}

/// Whether Caps Lock and Num Lock are on.
pub fn locks(display: &str) -> Result<(bool, bool)> {
    let (conn, number) = RustConnection::connect(Some(display))?;
    let root = conn.setup().roots[number].root;
    let mask = conn.query_pointer(root)?.reply()?.mask;
    let on = |modifier| mask.contains(modifier);
    Ok((on(xproto::KeyButMask::LOCK), on(xproto::KeyButMask::MOD2)))
}

/// Keys that have another number in the maps of older X servers.
const MOVED: [(u8, &[&[u8; 4]]); 19] = [
    (104, &[b"KPEN"]),
    (105, &[b"RCTL"]),
    (106, &[b"KPDV"]),
    (107, &[b"PRSC"]),
    (108, &[b"RALT", b"ALGR"]),
    (110, &[b"HOME"]),
    (111, &[b"UP\0\0"]),
    (112, &[b"PGUP"]),
    (113, &[b"LEFT"]),
    (114, &[b"RGHT"]),
    (115, &[b"END\0"]),
    (116, &[b"DOWN"]),
    (117, &[b"PGDN"]),
    (118, &[b"INS\0"]),
    (119, &[b"DELE"]),
    (127, &[b"PAUS"]),
    (133, &[b"LWIN"]),
    (134, &[b"RWIN"]),
    (135, &[b"COMP", b"MENU"]),
];

/// How a display that is not ours takes keys.
pub struct Keys {
    /// Our key number and that of the display, where they differ.
    pub moved: Vec<(u16, u16)>,
    /// It repeats held keys itself.
    pub repeats: bool,
}

pub fn keys(display: &str) -> Result<Keys> {
    use x11rb::protocol::xkb::{self, ConnectionExt as _};
    let (conn, _) = RustConnection::connect(Some(display))?;
    let repeats =
        conn.get_keyboard_control()?.reply()?.global_auto_repeat == xproto::AutoRepeatMode::ON;
    conn.xkb_use_extension(1, 0)?.reply()?;
    let names = conn
        .xkb_get_names(xkb::ID::USE_CORE_KBD.into(), xkb::NameDetail::KEY_NAMES)?
        .reply()?;
    let first = u16::from(names.first_key);
    let known = names.value_list.key_names.unwrap_or_default();
    let place = |wanted: &[&[u8; 4]]| {
        let at = known.iter().position(|k| wanted.contains(&&k.name))?;
        Some(first + at as u16)
    };
    let moved = MOVED
        .iter()
        .filter_map(|(ours, names)| Some((u16::from(*ours), place(names)?)))
        .filter(|(ours, theirs)| ours != theirs)
        .collect();
    Ok(Keys { moved, repeats })
}

/// Whether a window manager runs, and the title of the active window.
pub fn describe(conn: &RustConnection, number: usize) -> Result<(bool, String)> {
    let root = conn.setup().roots[number].root;
    let atom =
        |name: &str| -> Result<u32> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let window = |of: u32, name: &str| -> Result<Option<u32>> {
        let answer = conn
            .get_property(false, of, atom(name)?, xproto::AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        Ok(answer
            .value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w != 0))
    };
    // The property stays behind when a window manager crashes.
    let check = "_NET_SUPPORTING_WM_CHECK";
    let managed = match window(root, check)? {
        Some(proof) => window(proof, check).is_ok_and(|w| w == Some(proof)),
        None => false,
    };
    let title = |active: u32| -> Result<String> {
        for (name, kind) in [
            (atom("_NET_WM_NAME")?, atom("UTF8_STRING")?),
            (
                xproto::AtomEnum::WM_NAME.into(),
                xproto::AtomEnum::ANY.into(),
            ),
        ] {
            let text = conn
                .get_property(false, active, name, kind, 0, 100)?
                .reply()?
                .value;
            if !text.is_empty() {
                return Ok(String::from_utf8_lossy(&text).into_owned());
            }
        }
        Ok(String::new())
    };
    let active = window(root, "_NET_ACTIVE_WINDOW")?;
    Ok((
        managed,
        active.and_then(|w| title(w).ok()).unwrap_or_default(),
    ))
}

/// The size of a screen and a small picture of it.
pub fn thumbnail(conn: &RustConnection, number: usize) -> Result<((usize, usize), Picture)> {
    let root = conn.setup().roots[number].root;
    let g = conn.get_geometry(root)?.reply()?;
    let (w, h) = (usize::from(g.width), usize::from(g.height));
    let step = w.div_ceil(480).max(h.div_ceil(300));
    let mut picture = Picture {
        width: w / step,
        height: h / step,
        pixels: Vec::new(),
    };
    if g.depth < 24 {
        return Ok(((w, h), Picture::default()));
    }
    conn.shm_query_version()?.reply()?;
    let memory = attach(conn, w * h)?;
    let (all, format) = (!0, xproto::ImageFormat::Z_PIXMAP.into());
    let read = conn
        .shm_get_image(root, 0, 0, g.width, g.height, all, format, memory.seg, 0)
        .map(|cookie| cookie.reply());
    if let Ok(Ok(_)) = read {
        // SAFETY: the segment holds w * h pixels and the server is done.
        let pixels = unsafe { std::slice::from_raw_parts(memory.ptr, w * h) };
        picture.pixels.reserve(picture.width * picture.height);
        for y in 0..picture.height {
            for x in 0..picture.width {
                let mut sum = [0u32; 3];
                for row in 0..step {
                    let from = (y * step + row) * w + x * step;
                    for pixel in &pixels[from..from + step] {
                        let [_, r, g, b] = pixel.to_be_bytes();
                        for (sum, part) in sum.iter_mut().zip([r, g, b]) {
                            *sum += u32::from(part);
                        }
                    }
                }
                let [r, g, b] = sum.map(|s| s / (step * step) as u32);
                picture.pixels.push(r << 16 | g << 8 | b);
            }
        }
    } else {
        picture = Picture::default();
    }
    detach(conn, &memory);
    Ok(((w, h), picture))
}
