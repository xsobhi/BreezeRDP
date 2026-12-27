//! A screen of our own for a Mac without a monitor. macOS gives such a Mac one
//! of 1920 x 1080 and no other size. Ours has four pixels for each point, so
//! everything can be larger and stay sharp.
//!
//! A process of its own holds it. It is gone with that process, and macOS puts
//! its own one back. What makes it is not documented, so it may be missing in
//! another version of macOS.
use anyhow::{Context, Result, bail, ensure};
use objc2::{
    encode::{Encode, Encoding, RefEncode},
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use std::{
    ffi::{CStr, c_void},
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// "Br", to know it again.
const MAKER: u32 = 0x4252;
const PATIENCE: Duration = Duration::from_secs(10);

static SHOWN: AtomicBool = AtomicBool::new(false);

/// What is shared now is a screen of our own.
pub fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Pair(pub f64, pub f64);

// SAFETY: a CGSize is two numbers.
unsafe impl Encode for Pair {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}
// SAFETY: as above.
unsafe impl RefEncode for Pair {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Rect {
    pub at: [f64; 2],
    pub size: [f64; 2],
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGDisplayShowDuplicateLowResolutionModes: *const c_void;
    pub fn CGMainDisplayID() -> u32;
    pub fn CGDisplayBounds(display: u32) -> Rect;
    fn CGDisplayVendorNumber(display: u32) -> u32;
    fn CGDisplayCopyAllDisplayModes(display: u32, options: *const c_void) -> *const c_void;
    fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
    fn CGConfigureDisplayWithDisplayMode(
        config: *mut c_void,
        display: u32,
        mode: *const c_void,
        options: *const c_void,
    ) -> i32;
    fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
}

unsafe extern "C" {
    fn dispatch_get_global_queue(id: isize, flags: usize) -> *mut AnyObject;
}

/// How many points there are at this scale. A screen has even sides.
fn points(size: [f64; 2], scale: u16) -> (u32, u32) {
    let side = |points: f64| (points * 50. / f64::from(scale)).round() as u32 * 2;
    (side(size[0]), side(size[1]))
}

fn class(name: &CStr) -> Result<&'static AnyClass> {
    AnyClass::get(name).context("This version of macOS lets no program make a screen")
}

/// Alive as long as what it returns.
fn make((width, height): (u32, u32)) -> Result<Retained<AnyObject>> {
    let descriptor = class(c"CGVirtualDisplayDescriptor")?;
    let settings = class(c"CGVirtualDisplaySettings")?;
    let (mode, display) = (class(c"CGVirtualDisplayMode")?, class(c"CGVirtualDisplay")?);
    let (strings, arrays) = (class(c"NSString")?, class(c"NSArray")?);
    // SAFETY: the types are those of the methods, and debug builds check them.
    unsafe {
        let name: Option<Retained<AnyObject>> =
            msg_send![strings, stringWithUTF8String: c"BreezeRDP".as_ptr()];
        let about: Retained<AnyObject> = msg_send![descriptor, new];
        let _: () = msg_send![&*about, setQueue: dispatch_get_global_queue(0, 0)];
        let _: () = msg_send![&*about, setName: name.as_deref()];
        let _: () = msg_send![&*about, setMaxPixelsWide: width * 2];
        let _: () = msg_send![&*about, setMaxPixelsHigh: height * 2];
        // As large as at 110 points for each inch.
        let millimeters = Pair(f64::from(width) * 0.23, f64::from(height) * 0.23);
        let _: () = msg_send![&*about, setSizeInMillimeters: millimeters];
        let _: () = msg_send![&*about, setVendorID: MAKER];
        let _: () = msg_send![&*about, setProductID: width];
        let _: () = msg_send![&*about, setSerialNum: height];
        let new: *mut AnyObject = msg_send![display, alloc];
        let new: *mut AnyObject = msg_send![new, initWithDescriptor: &*about];
        let new = Retained::from_raw(new).context("macOS makes no screen")?;
        let size: *mut AnyObject = msg_send![mode, alloc];
        let size: *mut AnyObject =
            msg_send![size, initWithWidth: width, height: height, refreshRate: 60_f64];
        let size = Retained::from_raw(size).context("macOS makes no screen of this size")?;
        let sizes: Retained<AnyObject> = msg_send![arrays, arrayWithObject: &*size];
        let wanted: Retained<AnyObject> = msg_send![settings, new];
        let _: () = msg_send![&*wanted, setHiDPI: 1_u32];
        let _: () = msg_send![&*wanted, setModes: &*sizes];
        let done: bool = msg_send![&*new, applySettings: &*wanted];
        ensure!(done, "macOS makes no screen of this size");
        Ok(new)
    }
}

/// The process that holds the screen, until nobody holds its input any more.
pub fn hold(scale: u16) -> Result<()> {
    // SAFETY: only questions.
    let look = || unsafe {
        let main = CGMainDisplayID();
        (
            CGDisplayBounds(main).size,
            CGDisplayVendorNumber(main) == MAKER,
        )
    };
    let (mut now, mut other) = look();
    let end = Instant::now() + PATIENCE / 2;
    // The one there is may still be waking up, or ours of just before may
    // still be going.
    while (now[0] < 640. || other) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
        (now, other) = look();
    }
    ensure!(
        !other,
        "Another BreezeRDP shows a screen of its own already"
    );
    ensure!(
        now[0] >= 640. && now[1] >= 400.,
        "There is no screen to replace"
    );
    let _screen = make(points(now, scale))?;
    // A process hears of new screens only at its start, so another one looks.
    let picked = Command::new(std::env::current_exe()?)
        .arg("screen")
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        picked.status.success(),
        "{}",
        String::from_utf8_lossy(&picked.stderr).trim()
    );
    println!("ready");
    std::io::stdout().flush()?;
    std::io::stdin().read_to_end(&mut Vec::new())?;
    Ok(())
}

/// Give our screen the size with four pixels for each point.
pub fn pick() -> Result<()> {
    let end = Instant::now() + PATIENCE / 2;
    // SAFETY: what is copied stays until the end of this short process, and
    // what is asked belongs to it.
    unsafe {
        let display = loop {
            let main = CGMainDisplayID();
            if CGDisplayVendorNumber(main) == MAKER {
                break main;
            }
            ensure!(
                Instant::now() < end,
                "This works only on a Mac without a monitor. Choose the size of yours in System Settings, Displays."
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        let yes = super::toolbox::yes_no(true);
        let all = super::toolbox::dictionary(&[(kCGDisplayShowDuplicateLowResolutionModes, yes)]);
        let modes = loop {
            let modes = CGDisplayCopyAllDisplayModes(display, all.get());
            if !modes.is_null() && CFArrayGetCount(modes) > 0 {
                break modes;
            }
            ensure!(Instant::now() < end, "The new screen has no sizes");
            std::thread::sleep(Duration::from_millis(100));
        };
        let sharp = (0..CFArrayGetCount(modes))
            .map(|i| CFArrayGetValueAtIndex(modes, i))
            .filter(|&m| CGDisplayModeGetPixelWidth(m) == 2 * CGDisplayModeGetWidth(m))
            .max_by_key(|&m| {
                (
                    CGDisplayModeGetPixelWidth(m),
                    CGDisplayModeGetPixelHeight(m),
                )
            })
            .context("The new screen has no sharp size")?;
        const FOR_SESSION: u32 = 1;
        let mut change = null_mut();
        let done = CGBeginDisplayConfiguration(&mut change) == 0
            && CGConfigureDisplayWithDisplayMode(change, display, sharp, null()) == 0
            && CGCompleteDisplayConfiguration(change, FOR_SESSION) == 0;
        ensure!(done, "The new screen does not take its size");
    }
    Ok(())
}

/// A screen of our own, as long as this lives.
pub struct Own(Child);

impl Own {
    pub fn open(scale: u16) -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(["screen", "--scale", &scale.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let told = child.stdout.take().context("no output")?;
        let own = Self(child);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(told).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(PATIENCE).unwrap_or_default();
        if line.trim() != "ready" {
            bail!("No screen of its own. {}", own.trouble());
        }
        // Windows move over to it.
        std::thread::sleep(Duration::from_millis(500));
        SHOWN.store(true, Ordering::Release);
        Ok(own)
    }

    fn trouble(mut self) -> String {
        let _ = self.0.kill();
        let mut text = String::new();
        if let Some(mut told) = self.0.stderr.take() {
            let _ = told.read_to_string(&mut text);
        }
        text.trim().trim_start_matches("Error: ").to_string()
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        SHOWN.store(false, Ordering::Release);
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sizes_at_a_scale() {
    let hd = [1920., 1080.];
    assert_eq!(points(hd, 100), (1920, 1080));
    assert_eq!(points(hd, 125), (1536, 864));
    assert_eq!(points(hd, 150), (1280, 720));
    let (w, h) = points(hd, 175);
    assert!(w % 2 == 0 && h % 2 == 0 && w.abs_diff(1097) < 2 && h.abs_diff(617) < 2);
}
