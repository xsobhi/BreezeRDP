//! Windows only: input for the viewer straight from the window messages, and
//! an explicit handoff to Microsoft's client. No password is passed to that
//! process or stored in an .rdp file.
use anyhow::{Result, ensure};
use std::net::IpAddr;

#[derive(clap::Args)]
pub struct WindowsClient {
    /// DNS name or IP address. Omit to open Microsoft's connection dialog
    pub(crate) host: Option<String>,
    #[arg(long, default_value_t=3389,value_parser=clap::value_parser!(u16).range(1..))]
    pub(crate) port: u16,
    /// Start full-screen
    #[arg(long, conflicts_with = "multimon")]
    pub(crate) fullscreen: bool,
    /// Use the Windows client's multi-monitor mode
    #[arg(long)]
    pub(crate) multimon: bool,
}

#[cfg(all(windows, test))]
pub use window::ALONE;

/// With its whole path: a file of that name beside ours is not what we want.
#[cfg(windows)]
pub fn system_program(name: &str) -> Result<std::path::PathBuf> {
    use anyhow::Context;
    let root = std::env::var_os("SystemRoot").context("Missing Windows system root")?;
    Ok(std::path::PathBuf::from(root).join("System32").join(name))
}

impl WindowsClient {
    fn arguments(&self) -> Result<Vec<String>> {
        let mut args = Vec::new();
        if let Some(host) = &self.host {
            let name = match host.parse::<IpAddr>() {
                Ok(IpAddr::V6(v)) => format!("[{v}]"),
                Ok(IpAddr::V4(v)) => v.to_string(),
                Err(_) => {
                    ensure!(
                        host.len() <= 253
                            && host.split('.').all(|label| !label.is_empty()
                                && label.len() <= 63
                                && !label.starts_with('-')
                                && !label.ends_with('-')
                                && label
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')),
                        "Expected an IP address or DNS name. Pass the port separately."
                    );
                    host.clone()
                }
            };
            args.push(format!("/v:{name}:{}", self.port));
            args.push("/prompt".into());
        } else {
            ensure!(self.port == 3389, "Provide a host with --port");
        }
        if self.fullscreen {
            args.push("/f".into());
        }
        if self.multimon {
            args.push("/multimon".into());
        }
        Ok(args)
    }

    #[cfg(windows)]
    pub fn launch(&self) -> Result<()> {
        use anyhow::Context;
        let path = system_program("mstsc.exe")?;
        ensure!(
            path.is_absolute() && path.is_file(),
            "Microsoft Remote Desktop Connection is unavailable"
        );
        let args = self.arguments()?;
        std::process::Command::new(path)
            .args(args)
            .spawn()
            .context("Opening Microsoft Remote Desktop Connection")?;
        Ok(())
    }
}

// RDP scancode for a key message, or None for keys that stay on this computer.
fn key_code(lparam: isize) -> Option<u16> {
    let scan = (lparam >> 16) as u16 & 0xff;
    let extended = lparam >> 24 & 1 == 1;
    match (scan, extended) {
        (0, _) => None,
        // Windows swaps these two: Pause comes as 45, Num Lock as E0 45.
        (0x45, false) => None,
        (0x45, true) => Some(0x45),
        (0x36, _) => Some(0x36),
        // The Windows key opens the local Start menu in any case.
        (0x5b | 0x5c, true) => None,
        (scan, true) => Some(0xe000 | scan),
        (scan, false) => Some(scan),
    }
}

fn is_modifier(code: u16) -> bool {
    matches!(code & 0xff, 0x1d | 0x2a | 0x36 | 0x38) && code != 0xe02a
}

// Grabbed keys overtake the others in the message queue. Put them back by time,
// but never change the order within one of the two: a key must not come up
// before it goes down.
#[cfg(any(windows, test))]
fn merge<T>(events: Vec<(i32, T)>, grabs: Vec<(i32, T)>) -> Vec<T> {
    let mut all = Vec::with_capacity(events.len() + grabs.len());
    let mut grabs = grabs.into_iter().peekable();
    for (time, event) in events {
        while let Some((_, grab)) = grabs.next_if(|(at, _)| at.wrapping_sub(time) <= 0) {
            all.push(grab);
        }
        all.push(event);
    }
    all.extend(grabs.map(|(_, grab)| grab));
    all
}

#[cfg(windows)]
pub use window::{
    BY_HAND, DISPLAY_CHANGED, FULL, GAME, GRABBED, MOUSE, NUMBERS, STOP_FILES, WANTED, WINDOW, dpi,
    events, focused, handle, hook, locks, work_area,
};

// The window library drops Alt, AltGr and other keys, keeps only the last
// wheel step and misses a tap that starts and ends between two redraws.
#[cfg(windows)]
mod window {
    use super::{is_modifier, key_code, merge};
    use crate::viewer::Event;
    use ironrdp_input::MouseButton;
    use std::{
        cell::{Cell, RefCell},
        sync::atomic::{AtomicIsize, Ordering::Relaxed},
    };

    /// Our own entries in the window's menu.
    const STOP: usize = 0x0b10;
    const PLAY: usize = 0x0b20;
    const COUNT: usize = 0x0b30;
    const HOLD: usize = 0x0b40;

    type Proc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(window: isize, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(window: isize, index: i32) -> isize;
        fn CallWindowProcW(
            previous: isize,
            window: isize,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
        fn GetSystemMenu(window: isize, revert: i32) -> isize;
        fn AppendMenuA(menu: isize, flags: u32, id: usize, text: *const u8) -> i32;
        fn SetCapture(window: isize) -> isize;
        fn ReleaseCapture() -> i32;
        fn GetFocus() -> isize;
        fn GetForegroundWindow() -> isize;
        fn GetMessageTime() -> i32;
        fn GetDC(window: isize) -> isize;
        fn ReleaseDC(window: isize, dc: isize) -> i32;
        fn GetKeyState(key: i32) -> i16;
        fn SystemParametersInfoW(action: u32, param: u32, data: *mut [i32; 4], flags: u32) -> i32;
        fn MapVirtualKeyW(code: u32, kind: u32) -> u32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetDeviceCaps(dc: isize, index: i32) -> i32;
    }

    /// A key that the full-screen keyboard hook kept from Windows. Scancode,
    /// 0x10000 for a press, and the time of the event.
    pub const GRABBED: u32 = 0x8001;
    /// The viewer's window, for the thread of that hook.
    pub static WINDOW: AtomicIsize = AtomicIsize::new(0);

    thread_local! {
        static PREVIOUS: Cell<isize> = const { Cell::new(0) };
        static FOCUSED: Cell<bool> = const { Cell::new(false) };
        static EVENTS: RefCell<Vec<(i32, Event)>> = const { RefCell::new(Vec::new()) };
        static GRABS: RefCell<Vec<(i32, Event)>> = const { RefCell::new(Vec::new()) };
        /// The window covers the screen.
        pub static FULL: Cell<bool> = const { Cell::new(false) };
        /// Someone asked for a maximized window.
        pub static WANTED: Cell<bool> = const { Cell::new(false) };
        /// Chosen in the window's menu.
        pub static STOP_FILES: Cell<bool> = const { Cell::new(false) };
        pub static GAME: Cell<bool> = const { Cell::new(false) };
        /// Game mode never switches itself on.
        pub static BY_HAND: Cell<bool> = const { Cell::new(false) };
        pub static NUMBERS: Cell<bool> = const { Cell::new(false) };
        /// Give the mouse to the game, or take it back.
        pub static MOUSE: Cell<bool> = const { Cell::new(false) };
        pub static DISPLAY_CHANGED: Cell<bool> = const { Cell::new(false) };
    }

    pub fn hook(window: &minifb::Window) {
        const GWLP_WNDPROC: i32 = -4;
        let handle = window.get_window_handle() as isize;
        let ours = procedure as Proc as usize as isize;
        // SAFETY: the window belongs to this thread and lives until the end of
        // the viewer. Every message is passed on to the previous procedure.
        unsafe {
            PREVIOUS.set(SetWindowLongPtrW(handle, GWLP_WNDPROC, ours));
            FOCUSED.set(GetFocus() == handle);
            let menu = GetSystemMenu(handle, 0);
            for (id, text) in [
                (STOP, c"Stop copying files"),
                (PLAY, c"Game mode\tCtrl+Alt+Home"),
                (COUNT, c"Numbers of game mode\tCtrl+Alt+Insert"),
                (HOLD, c"Mouse to the game and back\tCtrl+Alt+Page Up"),
            ] {
                AppendMenuA(menu, 0, id, text.as_ptr().cast());
            }
            // Game mode draws in a window of its own, over a part of this one.
            const GWL_STYLE: i32 = -16;
            const WS_CLIPCHILDREN: isize = 0x0200_0000;
            let style = GetWindowLongPtrW(handle, GWL_STYLE);
            SetWindowLongPtrW(handle, GWL_STYLE, style | WS_CLIPCHILDREN);
        }
        WINDOW.store(handle, Relaxed);
    }

    pub fn handle() -> isize {
        WINDOW.load(Relaxed)
    }

    /// A test where Windows never brings a window to the front.
    #[cfg(test)]
    pub static ALONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn focused() -> bool {
        #[cfg(test)]
        if ALONE.load(Relaxed) {
            return true;
        }
        // Ctrl+Alt+Del and permission prompts take the keyboard away without a
        // message to the window.
        // SAFETY: no conditions.
        FOCUSED.get() && unsafe { GetForegroundWindow() } == WINDOW.load(Relaxed)
    }

    pub fn events() -> Vec<Event> {
        merge(EVENTS.take(), GRABS.take())
    }

    fn button(message: u32, wparam: usize) -> Option<(MouseButton, bool)> {
        // Each button has a down, up and double-click message in this order.
        // The second press of a double click is a press like any other.
        let side = if wparam >> 16 & 0xffff == 1 {
            MouseButton::X1
        } else {
            MouseButton::X2
        };
        let (button, first) = match message {
            0x201..=0x203 => (MouseButton::Left, 0x201),
            0x204..=0x206 => (MouseButton::Right, 0x204),
            0x207..=0x209 => (MouseButton::Middle, 0x207),
            0x20b..=0x20d => (side, 0x20b),
            _ => return None,
        };
        Some((button, message != first + 1))
    }

    unsafe extern "system" fn procedure(
        window: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if let Some(done) = crate::surface::message(window, message, wparam) {
            return done;
        }
        let mut wparam = wparam;
        match message {
            // Maximize, from the button, a double click on the title bar or
            // the keyboard. A minimized full-screen window just comes back.
            0x112 if wparam & 0xfff0 == 0xf030 => {
                if !FULL.get() {
                    WANTED.set(true);
                    return 0;
                }
                wparam = 0xf120;
            }
            0x112 if matches!(wparam & 0xfff0, STOP | PLAY | COUNT | HOLD) => {
                match wparam & 0xfff0 {
                    STOP => STOP_FILES.set(true),
                    PLAY => GAME.set(true),
                    HOLD => MOUSE.set(true),
                    _ => NUMBERS.set(true),
                }
                return 0;
            }
            // Dragged to the top edge.
            0x005 if wparam == 2 => WANTED.set(true),
            // WM_DISPLAYCHANGE, WM_DPICHANGED
            0x07e | 0x2e0 => DISPLAY_CHANGED.set(true),
            // Alt+Space is for the remote computer.
            0x106 if FULL.get() => return 0,
            _ => {}
        }
        // SAFETY: no conditions.
        let time = unsafe { GetMessageTime() };
        let position = || {
            let (x, y) = (lparam as i16, (lparam >> 16) as i16);
            (time, Event::Move(f32::from(x), f32::from(y)))
        };
        EVENTS.with_borrow_mut(|events| match message {
            GRABBED => {
                let event = Event::Key(wparam as u16, wparam >> 16 & 1 == 1);
                GRABS.with_borrow_mut(|grabs| grabs.push((lparam as i32, event)));
            }
            // WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP
            0x100 | 0x101 | 0x104 | 0x105 => {
                let down = message & 1 == 0;
                let mut lparam = lparam;
                if lparam >> 16 & 0xff == 0 {
                    // Some on-screen keyboards send only the virtual key.
                    // SAFETY: plain table lookup. MAPVK_VK_TO_VSC_EX is 4.
                    let code = unsafe { MapVirtualKeyW(wparam as u32, 4) } as isize;
                    lparam |= (code & 0xff) << 16 | (code >> 8 & 1) << 24;
                }
                let repeat = lparam >> 30 & 1 == 1;
                if let Some(code) = key_code(lparam)
                    && !(down && repeat && is_modifier(code))
                {
                    // Print Screen has no press message of its own.
                    if code == 0xe037 && !down {
                        events.push((time, Event::Key(code, true)));
                    }
                    events.push((time, Event::Key(code, down)));
                }
            }
            // WM_SETFOCUS, WM_KILLFOCUS
            0x007 | 0x008 => FOCUSED.set(message == 0x007),
            0x200 => {
                if let Some(last @ (_, Event::Move(..))) = events.last_mut() {
                    *last = position();
                } else {
                    events.push(position());
                }
            }
            // WM_INPUT, only while a game has the mouse.
            0x0ff => {
                if let Some((x, y)) = crate::game::moved(lparam) {
                    if let Some((_, Event::Slide(sum_x, sum_y))) = events.last_mut() {
                        *sum_x += x;
                        *sum_y += y;
                    } else {
                        events.push((time, Event::Slide(x, y)));
                    }
                }
            }
            0x20a | 0x20e => {
                let units = i32::from((wparam >> 16) as i16);
                events.push((time, Event::Wheel(message == 0x20a, units)));
            }
            _ => {
                if let Some((button, down)) = button(message, wparam) {
                    events.push(position());
                    events.push((time, Event::Button(button, down)));
                }
            }
        });
        // Keep a drag alive outside the window, and always see its end.
        // SAFETY: capture calls on our own window. The previous procedure came
        // from SetWindowLongPtrW and gets the unchanged message.
        unsafe {
            if let Some((_, down)) = button(message, wparam) {
                if down {
                    SetCapture(window);
                } else if wparam & 0x73 == 0 {
                    ReleaseCapture();
                }
            }
            CallWindowProcW(PREVIOUS.get(), window, message, wparam, lparam)
        }
    }

    /// Scroll Lock, Num Lock, Caps Lock.
    pub fn locks() -> (bool, bool, bool) {
        // SAFETY: reads this thread's keyboard state.
        let on = |key| unsafe { GetKeyState(key) } & 1 == 1;
        (on(0x91), on(0x90), on(0x14))
    }

    /// Room for a window's contents on the main screen, without the taskbar.
    pub fn work_area() -> Option<(usize, usize)> {
        let mut area = [0; 4];
        // SAFETY: SPI_GETWORKAREA fills one RECT of four 32-bit values.
        let ok = unsafe { SystemParametersInfoW(0x30, 0, &mut area, 0) } != 0;
        let [left, top, right, bottom] = area;
        // Title bar and borders of a normal window, 16 by 39 at 96 DPI.
        let border = |size: i32| (size * dpi() as i32 + 95) / 96;
        let width = usize::try_from(right - left - border(16)).ok()?;
        let height = usize::try_from(bottom - top - border(39)).ok()?;
        ok.then_some((width, height))
    }

    /// Of the main screen, 96 for a scale of 100%.
    pub fn dpi() -> u32 {
        // SAFETY: the context of the screen, given back. 88 is LOGPIXELSX.
        unsafe {
            let dc = GetDC(0);
            let dpi = GetDeviceCaps(dc, 88);
            ReleaseDC(0, dc);
            dpi.max(96) as u32
        }
    }
}

#[test]
fn windows_keys_to_scancodes() {
    let message = |scan: isize, extended: isize| key_code(scan << 16 | extended << 24 | 1);
    for (scan, extended, expected) in [
        (0x1e, 0, Some(0x1e)),   // A
        (0x38, 0, Some(0x38)),   // Alt
        (0x38, 1, Some(0xe038)), // AltGr
        (0x56, 0, Some(0x56)),   // extra key on ISO keyboards
        (0x48, 1, Some(0xe048)), // arrow up
        (0x48, 0, Some(0x48)),   // 8 on the number pad
        (0x45, 1, Some(0x45)),   // Num Lock
        (0x45, 0, None),         // Pause
        (0x36, 1, Some(0x36)),   // right Shift
        (0x5b, 1, None),         // Windows key
        (0, 0, None),
    ] {
        assert_eq!(message(scan, extended), expected, "{scan:x} {extended}");
    }
    assert!(is_modifier(0xe01d) && is_modifier(0x2a) && !is_modifier(0x1e));
}

#[test]
fn grabbed_keys_go_back_between_the_others() {
    let merged = merge(vec![(10, 'a'), (30, 'b')], vec![(20, 'X'), (40, 'Y')]);
    assert_eq!(merged, ['a', 'X', 'b', 'Y']);
    // A clock that jumps back or wraps around does not turn a key over.
    assert_eq!(merge(vec![(10, 'a'), (5, 'A')], vec![]), ['a', 'A']);
    let merged = merge(
        vec![(i32::MAX, 'a'), (i32::MIN + 5, 'b')],
        vec![(i32::MIN, 'X')],
    );
    assert_eq!(merged, ['a', 'X', 'b']);
}

#[test]
fn explicit_windows_handoff() {
    let mut c = WindowsClient {
        host: Some("workstation.local".into()),
        port: 3389,
        fullscreen: true,
        multimon: false,
    };
    assert_eq!(
        c.arguments().unwrap(),
        ["/v:workstation.local:3389", "/prompt", "/f"]
    );
    c.host = Some("fd00::1".into());
    assert_eq!(c.arguments().unwrap()[0], "/v:[fd00::1]:3389");
    for invalid in [
        "server /admin",
        "/restrictedAdmin",
        "host:3389",
        "host\nother",
        "-host",
        "..",
    ] {
        c.host = Some(invalid.into());
        assert!(c.arguments().is_err());
    }
}
