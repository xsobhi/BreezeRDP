//! The viewer as `connect` starts it, with its window, decoder, keys and mouse, where
//! nobody has a screen. Windows makes the window there, but never brings it to the
//! front, accepts no input for it, and has no swap chain. So with `ALONE` it counts
//! as in front, the messages of a keyboard and a mouse are sent to it by hand, and
//! the finished picture goes to a texture. In a session that has a desktop
//! `BREEZE_DESKTOP` takes all that away: then the window itself has to do it.
use super::way::HEARD;
use crate::{
    client,
    game::{
        tests::session::{REAL, with_host},
        trace::{Step, total},
        word::Word,
    },
    native, viewer,
};
use std::{
    sync::atomic::Ordering::Relaxed,
    thread::sleep,
    time::{Duration, Instant},
};
use tokio::runtime::Handle;
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::*,
};

fn desktop() -> bool {
    std::env::var_os("BREEZE_DESKTOP").is_some()
}

/// The viewer until its window is closed. On a thread of its own, as in the program.
pub async fn open(options: client::Options) -> anyhow::Result<()> {
    let here = Handle::current();
    let viewer = move || {
        native::GAME.set(true);
        native::ALONE.store(!desktop(), Relaxed);
        here.block_on(Box::pin(viewer::open(options, true, false, true)))
    };
    tokio::task::spawn_blocking(viewer).await.unwrap()
}

pub fn post(message: u32, wparam: usize, lparam: usize) {
    let window = HWND(native::handle() as *mut _);
    let _ = unsafe {
        PostMessageW(
            Some(window),
            message,
            WPARAM(wparam),
            LPARAM(lparam as isize),
        )
    };
}

pub fn key(down: bool) {
    let (message, how) = if down {
        (WM_KEYDOWN, 1)
    } else {
        (WM_KEYUP, 0xc000_0001)
    };
    post(message, 0x41, 0x1e << 16 | how);
}

pub fn button(down: bool, (x, y): (u32, u32)) {
    let at = (y << 16 | x) as usize;
    post(WM_MOUSEMOVE, usize::from(!down), at);
    let message = if down { WM_LBUTTONDOWN } else { WM_LBUTTONUP };
    post(message, usize::from(down), at);
}

pub fn until(long: u64, mut done: impl FnMut() -> bool) -> Option<Duration> {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(long) {
            return None;
        }
        sleep(Duration::from_millis(1));
    }
    Some(start.elapsed())
}

/// Sign in, game mode, pictures in the window, keys and mouse to the host, the end.
#[tokio::test(flavor = "multi_thread")]
async fn the_whole_viewer_without_a_screen() {
    let person = std::thread::spawn(|| {
        let shown = until(30, || native::handle() != 0 && total(Step::Shown) > 20);
        key(true);
        key(false);
        button(true, (320, 90));
        button(false, (320, 90));
        let heard = |word| HEARD.lock().unwrap().contains(&word);
        let up = Word::Button {
            which: 0,
            down: false,
        };
        let arrived = until(5, || heard(up));
        if desktop() {
            // For whoever looks at that desktop.
            sleep(Duration::from_secs(8));
        }
        post(WM_CLOSE, 0, 0);
        (shown, arrived)
    });
    with_host(REAL, open).await.unwrap();
    let (shown, arrived) = person.join().unwrap();
    let heard = HEARD.lock().unwrap();
    println!("{shown:?} {arrived:?} {heard:?}");
    assert!(shown.is_some() && arrived.is_some());
    let press = |down| Word::Key { code: 0x1e, down };
    assert!(heard.contains(&press(true)) && heard.contains(&press(false)));
    // The window is as large as the desktop, or smaller but of the same shape.
    let middle = |w: &Word| matches!(w, Word::Place { x, .. } if x.abs_diff(32768) < 600);
    assert!(heard.iter().any(middle), "{heard:?}");
}
