//! Mouse and keyboard from the viewer's window to the host's programs. Here both
//! are the same window: what the host's hands do comes back in as input.
use crate::{
    game::{
        hands::Device,
        line::Line,
        tests::words::{both, pair},
        win::{desk::Desk, game::Game, inject::Real},
        word::{Hint, Word},
    },
    native,
    viewer::Event,
};
use ironrdp_input::MouseButton;
use std::{
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::WindowsAndMessaging::*,
};

/// A window with the focus, and what comes in there in the next so many ms.
fn window() -> impl FnMut(u64) -> Vec<Event> {
    let mut window = minifb::Window::new("Test", 800, 600, Default::default()).unwrap();
    native::hook(&window);
    let _ = unsafe { SetForegroundWindow(HWND(native::handle() as *mut _)) };
    let mut events = move |wait: u64| {
        let mut all = Vec::new();
        for _ in 0..wait / 10 {
            std::thread::sleep(Duration::from_millis(10));
            window.update();
            all.extend(native::events());
        }
        all
    };
    events(300);
    assert!(native::focused(), "the test's window needs the focus");
    events
}

fn keys(events: &[Event]) -> Vec<(u16, bool)> {
    let key = |e: &Event| match e {
        Event::Key(code, down) => Some((*code, *down)),
        _ => None,
    };
    events.iter().filter_map(key).collect()
}

/// Needs a desktop, so by hand. Works in Wine. Moves the real pointer.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a desktop"]
async fn what_the_hands_do_arrives_in_a_window() {
    let (viewer, heard) = both(None).await;
    let mut events = window();
    let handle = HWND(native::handle() as *mut _);
    let mut hands = Real::new(viewer.clone());
    let mut centre = RECT::default();
    unsafe { GetWindowRect(handle, &mut centre) }.unwrap();
    let (x, y) = (centre.left + 400, centre.top + 300);
    let side = |at: i32, length| (at * 65536 / unsafe { GetSystemMetrics(length) } + 32) as u16;
    hands.place(side(x, SM_CXSCREEN), side(y, SM_CYSCREEN));
    let codes = [0x1e, 0x39, 0xe048, 0x48, 0xe01d, 0x1d, 0x36, 0x01];
    for code in codes {
        hands.key(code, true);
        hands.key(code, false);
    }
    for which in 0..5 {
        hands.button(which, true);
        hands.button(which, false);
    }
    hands.wheel(true, 120);
    let done = events(300);
    assert_eq!(keys(&done), codes.map(|c| [(c, true), (c, false)]).concat());
    let buttons: Vec<_> = (done.iter())
        .filter_map(|e| match e {
            Event::Button(button, true) => Some(*button),
            _ => None,
        })
        .collect();
    use MouseButton::*;
    assert_eq!(buttons, [Left, Right, Middle, X1, X2]);
    assert!(done.iter().any(|e| matches!(e, Event::Wheel(true, 120))));

    // The game takes the mouse, and gives it back.
    let pointer = || {
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at) }.unwrap();
        (at.x, at.y)
    };
    let before = pointer();
    assert!(
        (before.0 - x).abs() < 2 && (before.1 - y).abs() < 2,
        "{before:?}"
    );
    let mut game = Game::open(native::handle(), true).unwrap();
    *game.pane.line.lock().unwrap() = Some(viewer);
    game.step((800, 600), (1600, 1200), None);
    game.input(&[], true, false);
    game.pane.told(Word::Pointer { hidden: true });
    game.input(&[], true, false);
    events(100);
    // Small steps, because Wine speeds up larger ones even here.
    for _ in 0..20 {
        hands.slide(5, -3);
    }
    let moved = events(200);
    let slides = moved.iter().filter_map(|e| match e {
        Event::Slide(x, y) => Some((*x, *y)),
        _ => None,
    });
    let sum = slides.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    assert_eq!(sum, (100, -60));
    let held = pointer();
    game.input(&moved, true, false);
    native::MOUSE.set(true);
    game.input(&[], true, false);
    assert_eq!(
        pointer(),
        before,
        "back where it was, and it was at {held:?}"
    );
    assert!(game.notice().unwrap().contains("free"));
    // Nothing listens to the mouse itself any more.
    hands.slide(3, 3);
    assert!(!events(200).iter().any(|e| matches!(e, Event::Slide(..))));
    // The window loses the focus.
    game.input(&[Event::Key(0x11, true)], true, false);
    game.input(&[Event::Key(0x12, true)], false, false);
    assert!(!game.pane.active.load(Relaxed));
    game.pane.told(Word::Hint(Hint::NoPadDriver));
    assert!(game.notice().unwrap().contains("ViGEmBus"));
    sleep(Duration::from_millis(200)).await;
    let words: Vec<_> = heard.lock().unwrap().iter().map(|h| h.0).collect();
    let w = Word::Key {
        code: 0x11,
        down: true,
    };
    assert_eq!(words, [Word::Slide { x: 100, y: -60 }, w, Word::LetGo]);
}

/// The next key within 3 s.
fn next(events: &mut impl FnMut(u64) -> Vec<Event>) -> Option<(u16, bool)> {
    (0..300).find_map(|_| keys(&events(10)).first().copied())
}

/// From the viewer's line through the host's to a program there, and back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a desktop"]
async fn nothing_stays_down_when_the_line_goes() {
    let mut events = window();
    let [host, viewer] = pair(None).await;
    let desk = Desk::open(&host, true);
    tokio::spawn(async move {
        while let Ok(packet) = host.read_datagram().await {
            desk.hear(&packet);
        }
    });
    // Nobody runs this line, so it says nothing by itself.
    let line = Line::new(viewer.clone());
    let key = |down| Word::Key { code: 0x1e, down };
    line.say([key(true)]);
    let start = Instant::now();
    assert_eq!(next(&mut events), Some((0x1e, true)));
    assert_eq!(next(&mut events), Some((0x1e, false)));
    let held = start.elapsed().as_millis();
    assert!((450..2000).contains(&held), "{held}");

    // The program hides the pointer.
    unsafe { ShowCursor(false) };
    events(100);
    unsafe { ShowCursor(true) };
    let mut said = Vec::new();
    while let Ok(Ok(packet)) = timeout(Duration::from_millis(100), viewer.read_datagram()).await {
        said.extend(line.hear(&packet));
    }
    let pointer = [false, true, false].map(|hidden| Word::Pointer { hidden });
    assert_eq!(said, pointer);

    line.say([key(true)]);
    assert_eq!(next(&mut events), Some((0x1e, true)));
    line.close();
    assert_eq!(next(&mut events), Some((0x1e, false)));
}
