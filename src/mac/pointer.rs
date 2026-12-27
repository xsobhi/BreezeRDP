//! The shape of the pointer, for a client that draws it.
use super::screen::{CGDisplayBounds, CGMainDisplayID, Pair};
use crate::{
    layout::Layout,
    pointers::{Cursor, Pointers},
};
use ironrdp_server::DisplayUpdate;
use objc2::{
    encode::{Encode, Encoding, RefEncode},
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use std::{ffi::c_void, ptr::null_mut, thread, time::Duration};
use tokio::sync::mpsc::UnboundedSender;

/// A CGPoint.
#[repr(C)]
#[derive(Clone, Copy)]
struct Point(f64, f64);

// SAFETY: it is two numbers.
unsafe impl Encode for Point {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

/// A CGImage, which only the system looks into.
#[repr(C)]
struct Picture([u8; 0]);

// SAFETY: only used behind a pointer.
unsafe impl RefEncode for Picture {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

/// A CGRect, of which none is given.
#[repr(C)]
struct Proposed([u8; 0]);

// SAFETY: as in the headers of the system.
unsafe impl RefEncode for Proposed {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct(
        "CGRect",
        &[Point::ENCODING, Pair::ENCODING],
    ));
}

const LOOK: Duration = Duration::from_millis(50);
/// Shapes above this are wrong rather than large.
const LARGEST: f64 = 512.;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        row: usize,
        space: *mut c_void,
        info: u32,
    ) -> *mut c_void;
    fn CGContextRelease(context: *mut c_void);
    fn CGContextDrawImage(context: *mut c_void, at: super::screen::Rect, image: *const c_void);
}

/// The present shape, larger by `scale`. None while there is none.
fn shape(scale: f64) -> Option<Cursor> {
    let cursors = AnyClass::get(c"NSCursor")?;
    // SAFETY: the types are those of the methods, and debug builds check them.
    // The picture belongs to the image, which lives to the end.
    unsafe {
        let cursor: Option<Retained<AnyObject>> = msg_send![cursors, currentSystemCursor];
        let cursor = cursor?;
        let image: Option<Retained<AnyObject>> = msg_send![&*cursor, image];
        let image = image?;
        let size: Pair = msg_send![&*image, size];
        let picture: *mut Picture = msg_send![
            &*image,
            CGImageForProposedRect: null_mut::<Proposed>(),
            context: null_mut::<AnyObject>(),
            hints: null_mut::<AnyObject>()
        ];
        let hot: Point = msg_send![&*cursor, hotSpot];
        let side = |points: f64| {
            let side = (points * scale).round();
            (1. ..=LARGEST).contains(&side).then_some(side as usize)
        };
        let (width, height) = (side(size.0)?, side(size.1)?);
        if picture.is_null() {
            return None;
        }
        let pixels = draw(picture.cast(), width, height)?;
        let hot = ((hot.0 * scale) as usize, (hot.1 * scale) as usize);
        Some(trim(&pixels, width, hot))
    }
}

/// Premultiplied ARGB, top row first.
///
/// # Safety
/// `picture` has to be a CGImage.
unsafe fn draw(picture: *const c_void, width: usize, height: usize) -> Option<Vec<u32>> {
    /// Premultiplied, alpha first, in 32 bits of this processor.
    const ARGB: u32 = 2 | 2 << 12;
    let mut pixels = vec![0_u32; width * height];
    // SAFETY: the buffer has the size it says and outlives the context.
    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let data = pixels.as_mut_ptr().cast();
        let context = CGBitmapContextCreate(data, width, height, 8, width * 4, space, ARGB);
        CGColorSpaceRelease(space);
        if context.is_null() {
            return None;
        }
        let whole = super::screen::Rect {
            at: [0.; 2],
            size: [width as f64, height as f64],
        };
        CGContextDrawImage(context, whole, picture);
        CGContextRelease(context);
    }
    Some(pixels)
}

/// Without the empty edges. macOS has wide ones, and some clients take only
/// small shapes. The point that counts stays inside.
fn trim(pixels: &[u32], width: usize, hot: (usize, usize)) -> Cursor {
    let height = pixels.len() / width;
    let hot = (hot.0.min(width - 1), hot.1.min(height - 1));
    let (mut left, mut top, mut right, mut bottom) = (hot.0, hot.1, hot.0, hot.1);
    for (i, _) in pixels.iter().enumerate().filter(|(_, p)| *p >> 24 != 0) {
        let (x, y) = (i % width, i / width);
        (left, right) = (left.min(x), right.max(x));
        (top, bottom) = (top.min(y), bottom.max(y));
    }
    let rows = pixels.chunks(width).take(bottom + 1).skip(top);
    Cursor {
        width: (right - left + 1) as u16,
        height: (bottom - top + 1) as u16,
        hot: ((hot.0 - left) as u16, (hot.1 - top) as u16),
        pixels: rows.flat_map(|r| &r[left..=right]).copied().collect(),
    }
}

/// Tells each new shape, until `out` gives nothing any more.
pub fn follow(
    out: impl Fn() -> Option<UnboundedSender<DisplayUpdate>> + Send + 'static,
    mut known: Pointers,
    layout: Layout,
) {
    let look = move || {
        let mut last = None;
        while let Some(out) = out() {
            // SAFETY: only questions.
            let points = unsafe { CGDisplayBounds(CGMainDisplayID()).size[0] };
            let scale = f64::from(layout.current().width) / points.max(1.);
            let now = autoreleasepool(|_| shape(scale));
            if now != last
                && let Some(new) = now
            {
                last = Some(new.clone());
                let _ = out.send(known.show(new));
            }
            drop(out);
            thread::sleep(LOOK);
        }
    };
    if let Err(e) = thread::Builder::new().name("pointer".into()).spawn(look) {
        eprintln!("No pointer shapes: {e}");
    }
}

#[test]
fn a_shape_loses_only_its_empty_edges() {
    // 4 x 3 with two pixels, and the point that counts on an empty one.
    let mut pixels = [0; 12];
    (pixels[5], pixels[10]) = (0xff00_0000, 0x8000_0000);
    let cursor = trim(&pixels, 4, (1, 0));
    assert_eq!((cursor.width, cursor.height, cursor.hot), (2, 3, (0, 0)));
    assert_eq!(cursor.pixels, [0, 0, 0xff00_0000, 0, 0, 0x8000_0000]);
    let empty = trim(&[0; 12], 4, (9, 9));
    assert_eq!((empty.width, empty.height, empty.hot), (1, 1, (0, 0)));
}

#[test]
fn macos_tells_its_shape() {
    // Without a session there is none, which is fine as well.
    if let Some(cursor) = autoreleasepool(|_| shape(1.25)) {
        assert!(cursor.pixels.iter().any(|p| p >> 24 != 0));
        assert_eq!(
            cursor.pixels.len(),
            usize::from(cursor.width) * usize::from(cursor.height)
        );
        assert!(cursor.hot.0 < cursor.width && cursor.hot.1 < cursor.height);
        println!("{} x {}, {:?}", cursor.width, cursor.height, cursor.hot);
    }
}
