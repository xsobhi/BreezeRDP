//! What a person's hands did at the other computer, written into the number of the
//! test picture. So the viewer sees in its own pictures that a key or a click got
//! there, and where.
use crate::game::win::{pattern::Pattern, screen::Screen, show::Show, window};
use anyhow::Result;
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::POINT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// A place is known to this many pixels.
pub const CELL: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// Nothing is pressed. Counts the pictures.
    Free(u16),
    /// The key A is down.
    Key,
    /// The left button is down in this cell.
    Click(u32, u32),
}

const COUNT: u16 = 0x3fff;

pub fn write(count: u16, key: bool, click: Option<(u32, u32)>) -> u16 {
    match click {
        _ if key => 0x8000 | count & COUNT,
        Some((x, y)) => 0x4000 | ((x / CELL).min(127) << 7 | (y / CELL).min(127)) as u16,
        None => count & COUNT,
    }
}

pub fn read(number: u16) -> Mark {
    let low = u32::from(number & COUNT);
    match number >> 14 {
        0 => Mark::Free(number),
        1 => Mark::Click(low >> 7, low & 0x7f),
        _ => Mark::Key,
    }
}

/// Until the screen has another size or something fails.
fn draw(end: Instant, count: &mut u16) -> Result<()> {
    let (gpu, screen) = Screen::main()?;
    let size = (screen.size.width, screen.size.height);
    drop(screen);
    println!("{size:?} on {}", gpu.name());
    let picture = window::make(None, [0, 0, size.0 as i32, size.1 as i32])?;
    let mut pattern = Pattern::new(&gpu, size)?;
    let mut show = Show::new(&gpu, picture)?;
    show.every = 1;
    let _ = unsafe { ShowWindow(picture, SW_SHOWNOACTIVATE) };
    let result = loop {
        window::pump();
        let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
        let click = down(VK_LBUTTON).then(|| {
            let mut at = POINT::default();
            let _ = unsafe { GetCursorPos(&mut at) };
            (at.x.max(0) as u32, at.y.max(0) as u32)
        });
        *count = count.wrapping_add(1);
        // `draw` counts by itself.
        pattern.number = write(*count, down(VK_A), click).wrapping_sub(1);
        pattern.draw(&gpu);
        let done = show.copy(&gpu, &pattern.frame);
        let now = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // The capture takes even sizes only.
        let same = (now.0 as u32 & !1, now.1 as u32 & !1) == size;
        if done.is_err() || !same || Instant::now() > end {
            break done;
        }
    };
    unsafe { DestroyWindow(picture)? };
    result
}

/// Something to look at and to film in a remote session, that also shows what
/// arrives there.
#[test]
#[ignore = "by hand, covers the screen"]
fn a_picture_that_answers() {
    let long = std::env::var("BREEZE_LONG").map_or(90, |s| s.parse().unwrap());
    let end = Instant::now() + Duration::from_secs(long);
    let mut count = 0;
    while Instant::now() < end {
        // Nobody may be connected for a while.
        if let Err(e) = draw(end, &mut count) {
            println!("{e:#}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[test]
fn marks_come_back() {
    assert_eq!(read(write(77, false, None)), Mark::Free(77));
    assert_eq!(read(write(COUNT, true, None)), Mark::Key);
    let corner = read(write(77, false, Some((2559, 1439))));
    assert_eq!(corner, Mark::Click(79, 44));
}
