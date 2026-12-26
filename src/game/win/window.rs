//! Bare windows that only a graphics card draws into.
use anyhow::Result;
use std::sync::Once;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("BreezeRDP picture");

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The mouse belongs to the window underneath, which has all the input code.
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// `area`: left, top, width and height, within `parent` if there is one.
/// Belongs to the thread that makes it, which has to call `pump` or have a loop
/// of its own.
pub fn make(parent: Option<HWND>, area: [i32; 4]) -> Result<HWND> {
    static ONCE: Once = Once::new();
    unsafe {
        let module = GetModuleHandleW(None)?;
        ONCE.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
        });
        let (style, extra) = match parent {
            Some(_) => (WS_CHILD, WS_EX_NOPARENTNOTIFY),
            None => (WS_POPUP, WS_EX_TOPMOST | WS_EX_NOACTIVATE),
        };
        let [left, top, width, height] = area;
        Ok(CreateWindowExW(
            extra,
            CLASS,
            w!("BreezeRDP"),
            style,
            left,
            top,
            width,
            height,
            parent,
            None,
            Some(module.into()),
            None,
        )?)
    }
}

pub fn size(window: HWND) -> (u32, u32) {
    let mut area = RECT::default();
    let read = unsafe { GetClientRect(window, &mut area) };
    let side = |v: i32| if read.is_ok() { v.max(0) as u32 } else { 0 };
    (side(area.right), side(area.bottom))
}

/// Answers what Windows has asked the windows of this thread.
pub fn pump() {
    let mut message = MSG::default();
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
}
