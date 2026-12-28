//! What macOS brings along: its video chip, its scaler, its users and its
//! rules for programs that must not wait.
pub mod allow;
pub mod decode;
pub mod first;
pub mod keys;
pub mod open;
pub mod pointer;
pub mod screen;
#[cfg(test)]
pub mod tests;
pub mod toolbox;
pub mod unlock;
pub mod user;

use anyhow::Result;
use std::{
    ffi::c_void,
    time::{Duration, Instant},
};
use toolbox::text;

#[repr(C)]
struct Picture {
    data: *mut c_void,
    height: usize,
    width: usize,
    row: usize,
}

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageScale_ARGB8888(
        from: *const Picture,
        to: *const Picture,
        space: *mut c_void,
        flags: u32,
    ) -> isize;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionDeclareUserActivity(name: *const c_void, kind: i32, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, less: i32) -> i32;
}

/// Four bytes for each pixel, in any order. Blends, so small text stays readable.
pub fn scale(pixels: &[u8], from: (usize, usize), to: (usize, usize)) -> Option<Vec<u8>> {
    if pixels.len() != from.0 * from.1 * 4 || from.0 * from.1 == 0 || to.0 * to.1 == 0 {
        return None;
    }
    let mut out = vec![0; to.0 * to.1 * 4];
    let picture = |data: *mut u8, (width, height): (usize, usize)| Picture {
        data: data.cast(),
        height,
        width,
        row: width * 4,
    };
    let old = picture(pixels.as_ptr().cast_mut(), from);
    let new = picture(out.as_mut_ptr(), to);
    // SAFETY: both buffers have the size they say, and the first is only read.
    let done = unsafe { vImageScale_ARGB8888(&old, &new, std::ptr::null_mut(), 0) };
    (done == 0).then_some(out)
}

/// The name of this Mac, as Windows would have it.
pub fn hostname() -> Option<String> {
    let mut name = [0_u8; 256];
    // SAFETY: as long as it says, and one zero stays at the end.
    let status = unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    let name = std::ffi::CStr::from_bytes_until_nul(&name)
        .ok()?
        .to_str()
        .ok()?;
    let first = name.split('.').next()?.to_uppercase();
    (status == 0 && !first.is_empty()).then_some(first)
}

/// This thread makes what somebody is looking at: fast cores, no naps.
pub fn hurry() {
    const USER_INTERACTIVE: u32 = 0x21;
    // SAFETY: only changes the calling thread.
    unsafe { pthread_set_qos_class_self_np(USER_INTERACTIVE, 0) };
}

/// The display stays on while this lives. A dark one gives no pictures.
pub struct Awake(Vec<u32>);

impl Awake {
    pub fn new() -> Self {
        let name = text("BreezeRDP shares this display");
        let kind = text("PreventUserIdleDisplaySleep");
        let (mut stay, mut wake) = (0, 0);
        // SAFETY: the texts live through the calls, which fill the numbers in.
        unsafe {
            let mut held = Vec::new();
            if IOPMAssertionCreateWithName(kind.get(), 255, name.get(), &mut stay) == 0 {
                held.push(stay);
            }
            if IOPMAssertionDeclareUserActivity(name.get(), 0, &mut wake) == 0 {
                held.push(wake);
            }
            Self(held)
        }
    }
}

/// Wake the screen, and wait until `look` finds it.
pub async fn woken<T>(look: impl Fn() -> Result<T>) -> Result<Awake> {
    let awake = Awake::new();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match look() {
            Ok(_) => return Ok(awake),
            Err(e) if Instant::now() > end => {
                return Err(e.context("The screen of this Mac does not wake up"));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        for id in &self.0 {
            // SAFETY: made by `new` and released once.
            unsafe { IOPMAssertionRelease(*id) };
        }
    }
}

#[test]
fn scaling_blends() {
    // Black and white columns become grey, not one of them.
    let pixels: Vec<u8> = (0..64 * 64)
        .flat_map(|i| [[0, 0, 0, 255], [255; 4]][i % 2])
        .collect();
    let small = scale(&pixels, (64, 64), (32, 32)).unwrap();
    let middle = &small[(16 * 32 + 16) * 4..][..4];
    assert!(
        middle[..3].iter().all(|c| (100..156).contains(c)),
        "{middle:?}"
    );
    assert_eq!(middle[3], 255);
    assert!(scale(&pixels, (64, 63), (32, 32)).is_none());
}

#[test]
fn the_display_is_kept_awake() {
    assert_eq!(Awake::new().0.len(), 2);
}

#[tokio::test]
async fn a_visitor_waits_for_the_screen_to_wake() {
    let looks = std::cell::Cell::new(0);
    let awake = woken(|| {
        looks.set(looks.get() + 1);
        anyhow::ensure!(looks.get() > 3, "No primary monitor");
        Ok(())
    });
    assert_eq!(awake.await.unwrap().0.len(), 2);
    assert_eq!(looks.get(), 4);
}
