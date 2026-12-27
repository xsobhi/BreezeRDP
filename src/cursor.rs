//! The computer's pointer as a cursor of this Windows, over the picture only: the
//! bar in full screen and the black edges keep the arrow.
use ironrdp_graphics::pointer::DecodedPointer;

/// BGRA, and one bit for each pixel where nothing shows, in rows of full 16 bits.
fn bits(shape: &DecodedPointer) -> (Vec<u8>, Vec<u8>) {
    let (width, height) = (usize::from(shape.width), usize::from(shape.height));
    let row = width.div_ceil(16) * 2;
    let mut mask = vec![0; row * height];
    let pixels = shape.bitmap_data.as_chunks::<4>().0;
    for (at, _) in pixels.iter().enumerate().filter(|(_, p)| p[3] == 0) {
        mask[at / width * row + at % width / 8] |= 0x80 >> (at % width % 8);
    }
    let color = pixels.iter().flat_map(|&[r, g, b, a]| [b, g, r, a]);
    (color.collect(), mask)
}

#[cfg(windows)]
pub use window::{inside, message, show};

#[cfg(windows)]
mod window {
    use crate::{client::Cursor, native::handle};
    use ironrdp_graphics::pointer::DecodedPointer;
    use std::{cell::Cell, ffi::c_void, ptr::null};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }
    /// ICONINFO
    #[repr(C)]
    struct Info {
        icon: i32,
        x: u32,
        y: u32,
        mask: isize,
        color: isize,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateIconIndirect(info: *const Info) -> isize;
        fn DestroyIcon(icon: isize) -> i32;
        fn GetCursor() -> isize;
        fn SetCursor(cursor: isize) -> isize;
        fn LoadCursorW(module: isize, name: usize) -> isize;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn WindowFromPoint(point: Point) -> isize;
        fn SendMessageW(window: isize, message: u32, wparam: usize, lparam: isize) -> isize;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateBitmap(w: i32, h: i32, planes: u32, bits: u32, data: *const c_void) -> isize;
        fn DeleteObject(object: isize) -> i32;
    }

    thread_local! {
        /// None: this side's arrow. 0: hidden.
        static LOOK: Cell<Option<isize>> = const { Cell::new(None) };
        static INSIDE: Cell<bool> = const { Cell::new(false) };
    }

    fn wanted() -> Option<isize> {
        LOOK.get().filter(|_| INSIDE.get())
    }

    /// None where Windows refuses it: then the arrow stays.
    fn create(shape: &DecodedPointer) -> Option<isize> {
        let (color, mask) = super::bits(shape);
        let (w, h) = (i32::from(shape.width), i32::from(shape.height));
        if w == 0 || h == 0 || color.len() != w as usize * h as usize * 4 {
            return None;
        }
        // SAFETY: both arrays hold h rows of w pixels in the depth given. Windows
        // copies the bitmaps into the cursor.
        unsafe {
            let info = Info {
                icon: 0,
                x: shape.hotspot_x.into(),
                y: shape.hotspot_y.into(),
                mask: CreateBitmap(w, h, 1, 1, mask.as_ptr().cast()),
                color: CreateBitmap(w, h, 1, 32, color.as_ptr().cast()),
            };
            let cursor = CreateIconIndirect(&info);
            DeleteObject(info.mask);
            DeleteObject(info.color);
            (cursor != 0).then_some(cursor)
        }
    }

    /// Show it now, not only when the mouse moves next. `before` is given up.
    fn apply(before: Option<isize>) {
        // SAFETY: plain calls about our own window. IDC_ARROW is 32512,
        // WM_NCHITTEST 0x84 and HTCLIENT 1.
        unsafe {
            let mut at = Point::default();
            let over = GetCursorPos(&mut at) != 0
                && WindowFromPoint(at) == handle()
                && SendMessageW(handle(), 0x84, 0, (at.y << 16 | at.x & 0xffff) as isize) == 1;
            if over || before.is_some_and(|b| b == GetCursor()) {
                SetCursor(wanted().unwrap_or_else(|| LoadCursorW(0, 32512)));
            }
            if let Some(before) = before.filter(|b| *b != 0) {
                DestroyIcon(before);
            }
        }
    }

    pub fn show(look: &Cursor) {
        let look = match look {
            Cursor::Arrow => None,
            Cursor::Hidden => Some(0),
            Cursor::Shape(shape) => create(shape),
        };
        apply(LOOK.replace(look));
    }

    /// Whether the mouse is over the picture.
    pub fn inside(yes: bool) {
        if INSIDE.replace(yes) != yes {
            apply(None);
        }
    }

    /// The answer to WM_SETCURSOR over the window's contents.
    pub fn message(message: u32, lparam: isize) -> Option<isize> {
        if message != 0x20 || lparam & 0xffff != 1 {
            return None;
        }
        // SAFETY: a cursor of ours, or none.
        wanted().map(|cursor| unsafe {
            SetCursor(cursor);
            1
        })
    }
}

#[test]
fn see_through_pixels_are_in_the_mask() {
    let mut pixels = vec![[1, 2, 3, 255]; 34];
    pixels[0][3] = 0;
    pixels[16][3] = 0;
    pixels[17 + 9][3] = 0;
    let (color, mask) = bits(&DecodedPointer {
        width: 17,
        height: 2,
        hotspot_x: 0,
        hotspot_y: 0,
        bitmap_data: pixels.concat(),
    });
    assert_eq!(color[..8], [3, 2, 1, 0, 3, 2, 1, 255]);
    assert_eq!(mask, [0x80, 0, 0x80, 0, 0, 0x40, 0, 0]);
}
