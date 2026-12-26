//! Windows only: putting the desktop into the window. Also from the window
//! procedure, for the time when Windows runs a loop of its own because an edge
//! or the title bar is being dragged or a menu is open.
use crate::{damage::Part, native::FULL, scene::Scene};
use std::cell::RefCell;

type Rect = [i32; 4];
/// PAINTSTRUCT: the device context, a flag, the area and what Windows keeps.
#[repr(C)]
struct Paint {
    dc: isize,
    erase: i32,
    area: Rect,
    rest: [u8; 40],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn BeginPaint(window: isize, paint: *mut Paint) -> isize;
    fn EndPaint(window: isize, paint: *const Paint) -> i32;
    fn GetClientRect(window: isize, area: *mut Rect) -> i32;
    fn InvalidateRect(window: isize, area: *const Rect, erase: i32) -> i32;
    fn FillRect(dc: isize, area: *const Rect, brush: isize) -> i32;
    fn GetDC(window: isize) -> isize;
    fn ReleaseDC(window: isize, dc: isize) -> i32;
    fn SetTimer(window: isize, id: usize, ms: u32, call: usize) -> usize;
    fn KillTimer(window: isize, id: usize) -> i32;
    fn MsgWaitForMultipleObjectsEx(
        count: u32,
        handles: *const isize,
        ms: u32,
        kinds: u32,
        flags: u32,
    ) -> u32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn SetDIBitsToDevice(
        dc: isize,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        from_x: i32,
        from_y: i32,
        first: u32,
        lines: u32,
        bits: *const u32,
        info: *const [u32; 11],
        colors: u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(security: usize, manual: i32, set: i32, name: usize) -> isize;
    fn SetEvent(event: isize) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

/// Wakes the window's thread from another one.
pub struct Bell(isize);
impl Default for Bell {
    fn default() -> Self {
        // SAFETY: no conditions. Without an event the window looks every 12 ms.
        Self(unsafe { CreateEventW(0, 0, 0, 0) })
    }
}
impl Drop for Bell {
    fn drop(&mut self) {
        // SAFETY: our own handle, used by nobody any more.
        unsafe { CloseHandle(self.0) };
    }
}
impl Bell {
    pub fn ring(&self) {
        // SAFETY: our own handle.
        unsafe { SetEvent(self.0) };
    }

    /// Until it rings, a message comes for the window, or 12 ms have passed.
    pub fn wait(&self) {
        // SAFETY: one handle of our own. QS_ALLINPUT, MWMO_INPUTAVAILABLE.
        unsafe { MsgWaitForMultipleObjectsEx(1, &self.0, 12, 0x4ff, 4) };
    }
}

thread_local! {
    static SCENE: RefCell<Option<Scene>> = const { RefCell::new(None) };
}
const TIMER: usize = 0xb1;

/// What the window shows from here on. None: nothing, while there is no desktop.
pub fn set(window: isize, scene: Option<Scene>) {
    // SAFETY: a timer and a redraw of our own window.
    unsafe {
        if scene.is_some() {
            SetTimer(window, TIMER, 15, 0);
        } else {
            KillTimer(window, TIMER);
        }
        InvalidateRect(window, std::ptr::null(), 0);
    }
    SCENE.set(scene);
}

/// Lets go of the picture at the end, before the window goes.
pub struct Shown;
impl Drop for Shown {
    fn drop(&mut self) {
        set(crate::native::handle(), None);
    }
}

pub fn scene<T>(act: impl FnOnce(&mut Scene) -> T) -> Option<T> {
    SCENE.with_borrow_mut(|scene| scene.as_mut().map(act))
}

fn blit(dc: isize, scene: &Scene, [left, top, right, bottom]: Part) {
    let (width, height) = scene.canvas;
    let (right, bottom) = (right.min(width), bottom.min(height));
    if left >= right || top >= bottom {
        return;
    }
    let (columns, rows) = (right - left, bottom - top);
    let lines = &scene.pixels[top * width..bottom * width];
    // BITMAPINFOHEADER of just these lines, the first one on top.
    let mut info = [0; 11];
    info[..4].copy_from_slice(&[
        40,
        width as u32,
        (rows as i32).wrapping_neg() as u32,
        32 << 16 | 1,
    ]);
    // SAFETY: `lines` has as many pixels as `info` says.
    unsafe {
        SetDIBitsToDevice(
            dc,
            left as i32,
            top as i32,
            columns as u32,
            rows as u32,
            left as i32,
            0,
            0,
            rows as u32,
            lines.as_ptr(),
            &info,
            0,
        );
    }
}

pub fn show(window: isize, scene: &Scene, parts: &[Part]) {
    if parts.is_empty() {
        return;
    }
    // SAFETY: the device context of our own window, given back.
    unsafe {
        let dc = GetDC(window);
        for part in parts {
            blit(dc, scene, *part);
        }
        ReleaseDC(window, dc);
    }
}

fn paint(window: isize) {
    // SAFETY: zeros are a valid PAINTSTRUCT, and every begin has its end.
    unsafe {
        let mut paint: Paint = std::mem::zeroed();
        let dc = BeginPaint(window, &mut paint);
        let area = paint.area;
        if scene(|scene| blit(dc, scene, area.map(|v| v.max(0) as usize))).is_none() {
            let brush = CreateSolidBrush(0x36_2410);
            FillRect(dc, &area, brush);
            DeleteObject(brush);
        }
        EndPaint(window, &paint);
    }
}

fn draw(window: isize) {
    // In full screen there is a bar on top, and nothing to drag.
    if FULL.get() {
        return;
    }
    let mut area = [0; 4];
    // SAFETY: fills one RECT.
    unsafe { GetClientRect(window, &mut area) };
    let size = (area[2].max(0) as usize, area[3].max(0) as usize);
    if size.0 > 0 && size.1 > 0 {
        scene(|scene| {
            // The viewer's own loop reports a failure.
            if let Ok(parts) = scene.draw(size, None) {
                show(window, scene, &parts);
            }
        });
    }
}

/// The messages that this file answers.
pub fn message(window: isize, message: u32, wparam: usize) -> Option<isize> {
    match message {
        // WM_PAINT
        0x0f => paint(window),
        // WM_ERASEBKGND: every pixel is painted anyway.
        0x14 => return Some(1),
        // WM_TIMER
        0x113 if wparam == TIMER => draw(window),
        // WM_SIZE, which the window library wants to see as well.
        0x05 => {
            draw(window);
            return None;
        }
        _ => return None,
    }
    Some(0)
}
