//! Whether the picture really is on the screen.
use super::BGRA;
use crate::game::win::{
    Label,
    convert::Convert,
    game::Game,
    gpu::Gpu,
    nv12::{Nv12, target, view},
    pane::Onto,
    pattern::Pattern,
    play::Stage as _,
    show::Show,
    window,
};
use std::{sync::atomic::Ordering::Relaxed, time::Duration};
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::{Direct3D11::*, Dxgi::Common::*, Gdi::*},
    UI::WindowsAndMessaging::*,
};

/// Brightness and colour each on their own, for Wine, whose cards do not know
/// the encoder's format. The same to everything that draws.
fn planes(gpu: &Gpu, size: (u32, u32)) -> Option<Nv12> {
    let part = |size, format| {
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        let texture = gpu.texture(size, format, bind).ok()?;
        let both = view(gpu, &texture, format).zip(target(gpu, &texture, format))?;
        Some((texture, both))
    };
    let (texture, bright) = part(size, DXGI_FORMAT_R8_UNORM)?;
    let (_, colour) = part((size.0 / 2, size.1 / 2), DXGI_FORMAT_R8G8_UNORM)?;
    Some(Nv12 {
        texture,
        size,
        views: (bright.0, colour.0),
        targets: (bright.1, colour.1),
    })
}

/// Needs a desktop, so by hand. Works in Wine.
#[test]
#[ignore = "needs a desktop"]
fn the_picture_is_in_the_window() {
    let gpu = Gpu::first().unwrap();
    println!("{}", gpu.name());
    let parent = window::make(None, [100, 100, 960, 540]).unwrap();
    let _ = unsafe { ShowWindow(parent, SW_SHOWNOACTIVATE) };
    let mut game = Game::open(parent.0 as isize, true).unwrap();
    let child = HWND(game.pane.window as *mut _);
    let mut show = Show::new(&gpu, child).unwrap();
    let convert = Convert::new(&gpu).unwrap();
    let mut pattern = Pattern::new(&gpu, (1280, 720)).unwrap();
    let from = view(&gpu, &pattern.frame, BGRA).unwrap();
    let there = planes(&gpu, (1280, 720)).unwrap();
    game.pane.shown.store(true, Relaxed);
    game.numbers = true;
    let red = Label {
        at: (400, 0),
        width: 100,
        pixels: vec![0xff0000; 100 * 30],
    };
    let onto = Onto(game.pane.clone());
    let colour = |x, y| unsafe {
        let dc = GetDC(None);
        let colour = GetPixel(dc, 100 + x, 100 + y).0;
        ReleaseDC(None, dc);
        [colour & 0xff, colour >> 8 & 0xff, colour >> 16 & 0xff]
    };
    for size in [(960, 540), (700, 700)] {
        unsafe {
            let how = SWP_NOMOVE | SWP_NOACTIVATE;
            SetWindowPos(
                parent,
                Some(HWND_TOPMOST),
                0,
                0,
                size.0 as i32,
                size.1 as i32,
                how,
            )
            .unwrap();
        }
        for _ in 0..30 {
            assert!(game.step(size, (1600, 900), Some(red.clone())));
            pattern.number = 0;
            pattern.draw(&gpu);
            convert.encode(&gpu, &from, &there);
            show.picture(&gpu, &convert, &there, |s| onto.place(s), &onto.labels())
                .unwrap();
            window::pump();
            std::thread::sleep(Duration::from_millis(16));
        }
        // Number 1: the first field is white, the second black. In the wide window
        // the numbers lie on top of them.
        let top = (size.1 as i32 - size.0 as i32 * 9 / 16) / 2;
        let field = 32 * size.0 as i32 / 1280;
        assert_eq!(colour(450, 10), [255, 0, 0]);
        let first = colour(field / 2, top + field / 2);
        let second = colour(field * 3 / 2, top + field / 2);
        if top == 0 {
            assert_eq!([first, second], [[18, 20, 24]; 2]);
        } else {
            assert_eq!(colour(5, 60), [0; 3]);
            assert_eq!([first, second], [[255; 3], [0; 3]]);
        }
    }
    let there = unsafe { WindowFromPoint(POINT { x: 400, y: 400 }) };
    assert_ne!(there, child, "the mouse must reach the window underneath");
}
