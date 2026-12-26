//! The mouse while it belongs to a game: the pointer is hidden and held in the
//! window, and what counts is how far the mouse itself has moved.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::{Input::*, WindowsAndMessaging::*},
};

pub struct Mouse {
    window: HWND,
    /// Where the pointer was before.
    held: Option<POINT>,
    clipped: Option<Instant>,
}

/// Movements for `window`, or for nobody.
fn listen(window: Option<HWND>) {
    let mouse = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: window.map_or(RIDEV_REMOVE, |_| RAWINPUTDEVICE_FLAGS(0)),
        hwndTarget: window.unwrap_or_default(),
    };
    let _ = unsafe { RegisterRawInputDevices(&[mouse], size_of_val(&mouse) as u32) };
}

impl Mouse {
    pub fn new(window: HWND) -> Self {
        Self {
            window,
            held: None,
            clipped: None,
        }
    }

    /// Call often: Windows forgets the limits now and then.
    pub fn hold(&mut self, on: bool) {
        unsafe {
            if !on {
                if let Some(at) = self.held.take() {
                    let _ = ClipCursor(None);
                    let _ = SetCursorPos(at.x, at.y);
                    ShowCursor(true);
                    listen(None);
                }
                return;
            }
            if self.held.is_none() {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                self.held = Some(at);
                self.clipped = None;
                LAST.set(None);
                ShowCursor(false);
                listen(Some(self.window));
            }
            let since = self.clipped.map(|at| at.elapsed());
            if since.is_none_or(|t| t > Duration::from_millis(100)) {
                self.clipped = Some(Instant::now());
                let mut area = RECT::default();
                let _ = GetClientRect(self.window, &mut area);
                // In the middle, so that clicks reach this window and no edge.
                let mut at = POINT {
                    x: area.right / 2,
                    y: area.bottom / 2,
                };
                let _ = ClientToScreen(self.window, &mut at);
                let _ = ClipCursor(Some(&RECT {
                    left: at.x,
                    top: at.y,
                    right: at.x + 1,
                    bottom: at.y + 1,
                }));
            }
        }
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        self.hold(false);
    }
}

thread_local! {
    static LAST: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

/// How far the mouse moved, from the window's WM_INPUT.
pub fn moved(lparam: isize) -> Option<(i32, i32)> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let handle = HRAWINPUT(lparam as *mut _);
    let mouse = unsafe {
        let head = size_of::<RAWINPUTHEADER>() as u32;
        let to = Some((&raw mut input).cast());
        if GetRawInputData(handle, RID_INPUT, to, &mut size, head) == u32::MAX
            || input.header.dwType != RIM_TYPEMOUSE.0
        {
            return None;
        }
        input.data.mouse
    };
    let (x, y) = (mouse.lLastX, mouse.lLastY);
    let step = if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0 {
        (x, y)
    } else {
        // In a virtual machine or a remote session it says where it is.
        let (width, height) = if mouse.usFlags.0 & MOUSE_VIRTUAL_DESKTOP.0 == 0 {
            (SM_CXSCREEN, SM_CYSCREEN)
        } else {
            (SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN)
        };
        let share =
            |v: i32, side| (i64::from(v) * i64::from(unsafe { GetSystemMetrics(side) })) >> 16;
        let now = (share(x, width) as i32, share(y, height) as i32);
        let last = LAST.replace(Some(now)).unwrap_or(now);
        (now.0 - last.0, now.1 - last.1)
    };
    (step != (0, 0)).then_some(step)
}
