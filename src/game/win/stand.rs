//! The two windows of the self-test: the test picture all over the main screen,
//! and in a corner the viewer, which the capture leaves out.
use super::{pattern::Pattern, screen::Screen, show::Show, window};
use crate::game::size::Size;
use anyhow::{Context as _, Result};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    thread::JoinHandle,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Stand {
    pub full: Size,
    /// Of the test picture.
    pub size: (u32, u32),
    /// The viewer's window.
    pub viewer: isize,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stand {
    pub fn open() -> Result<Self> {
        // Also finds out whether the screen can be captured at all.
        let full = Screen::main()?.1.size;
        let over = Arc::new(AtomicBool::new(false));
        let (say, hear) = channel();
        let end = over.clone();
        let thread = std::thread::spawn(move || {
            if let Err(e) = windows(full, &say, &end) {
                let _ = say.send(Err(e));
            }
        });
        let viewer = hear.recv().context("No window")??;
        Ok(Self {
            full,
            size: (full.width, full.height),
            viewer,
            over,
            thread: Some(thread),
        })
    }
}

fn windows(full: Size, say: &Sender<Result<isize>>, end: &AtomicBool) -> Result<()> {
    let gpu = Screen::main()?.0;
    let (width, height) = (full.width as i32, full.height as i32);
    let picture = window::make(None, [0, 0, width, height])?;
    let corner = [
        width - width / 3,
        height - height / 3,
        width / 3,
        height / 3,
    ];
    let viewer = window::make(None, corner)?;
    let mut pattern = Pattern::new(&gpu, (full.width, full.height))?;
    let mut show = Show::new(&gpu, picture)?;
    // In step with the monitor, as a game with VSync.
    show.every = 1;
    unsafe {
        // Older versions of Windows film it with the rest, which does no harm.
        let _ = SetWindowDisplayAffinity(viewer, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(picture, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(viewer, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            viewer,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    let _ = say.send(Ok(viewer.0 as isize));
    while !end.load(Ordering::Relaxed) {
        window::pump();
        pattern.draw(&gpu);
        show.copy(&gpu, &pattern.frame)?;
    }
    for window in [picture, viewer] {
        unsafe { DestroyWindow(window)? };
    }
    Ok(())
}

impl Drop for Stand {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
