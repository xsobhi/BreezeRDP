//! Game mode in the viewer's window: a window without borders on top of the
//! desktop's picture, which stays underneath and is there again afterwards.
use super::{gpu::Gpu, nv12::Nv12, play::Stage, show::Label, window::make};
use crate::{
    fullscreen::{Pen, image, scale},
    game::{
        numbers::{Numbers, Way},
        recv::Whole,
    },
    viewer::viewport,
};
use anyhow::Result;
use egui::{Color32, FontId, pos2};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::WeakSender;
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

/// What the window's thread, the connection and the player share.
#[derive(Default)]
pub struct Pane {
    /// Zero: none, in tests.
    pub window: isize,
    /// The desktop as the mouse knows it. Pictures go exactly over it.
    desktop: Mutex<(usize, usize)>,
    labels: Mutex<Vec<Label>>,
    pub numbers: Mutex<Numbers>,
    pub rtt: Mutex<Duration>,
    /// The first picture is in the window.
    pub shown: AtomicBool,
    pub over: AtomicBool,
    pub line: Mutex<Option<WeakSender<Option<Whole>>>>,
}

pub struct Onto(pub Arc<Pane>);

impl Stage for Onto {
    fn place(&self, (width, height): (u32, u32)) -> [u32; 4] {
        let desktop = *self.0.desktop.lock().unwrap();
        let desktop = (desktop.0.max(1), desktop.1.max(1));
        let place = viewport((width as usize, height as usize), desktop);
        [place.0, place.1, place.2, place.3].map(|v| v as u32)
    }
    fn labels(&self) -> Vec<Label> {
        self.0.labels.lock().unwrap().clone()
    }
    fn passed(&mut self, way: &Way, _: &Gpu, _: &Nv12) -> Result<()> {
        self.0.numbers.lock().unwrap().add(*way);
        if way.shown.is_some() {
            self.0.shown.store(true, Relaxed);
        }
        Ok(())
    }
}

/// On the thread of the viewer's window.
pub struct Game {
    pub pane: Arc<Pane>,
    child: HWND,
    size: (usize, usize),
    visible: bool,
    pub numbers: bool,
    text: (Label, Option<Instant>),
    pen: Pen,
}

impl Game {
    pub fn open(parent: isize) -> Result<Self> {
        let child = make(Some(HWND(parent as *mut _)), [0, 0, 16, 16])?;
        Ok(Self {
            pane: Arc::new(Pane {
                window: child.0 as isize,
                ..Default::default()
            }),
            child,
            size: (0, 0),
            visible: false,
            numbers: false,
            text: Default::default(),
            pen: None,
        })
    }

    /// Once per turn of the window's loop. False: it is over.
    pub fn step(
        &mut self,
        size: (usize, usize),
        desktop: (usize, usize),
        bar: Option<Label>,
    ) -> bool {
        if self.pane.over.load(Relaxed) {
            return false;
        }
        *self.pane.desktop.lock().unwrap() = desktop;
        let mut again = false;
        if size != self.size {
            self.size = size;
            again = true;
            let (width, height) = (size.0 as i32, size.1 as i32);
            let how = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(self.child, None, 0, 0, width, height, how) };
        }
        if !self.visible && self.pane.shown.load(Relaxed) {
            self.visible = true;
            let _ = unsafe { ShowWindow(self.child, SW_SHOWNA) };
        }
        let mut labels: Vec<_> = bar.into_iter().collect();
        if self.numbers {
            let (label, drawn) = &mut self.text;
            if drawn.is_none_or(|at| at.elapsed() > Duration::from_millis(500)) {
                let rtt = *self.pane.rtt.lock().unwrap();
                let text = self.pane.numbers.lock().unwrap().text(rtt);
                *label = write(&mut self.pen, &text, scale(self.child.0 as isize));
                *drawn = Some(Instant::now());
            }
            labels.push(label.clone());
        }
        let mut before = self.pane.labels.lock().unwrap();
        if *before != labels {
            *before = labels;
            again = true;
        }
        drop(before);
        // The screen may stand still, and then no picture comes by itself.
        if again && let Some(line) = &*self.pane.line.lock().unwrap() {
            let _ = line.upgrade().map(|line| line.try_send(None));
        }
        true
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.child) };
    }
}

fn write(pen: &mut Pen, lines: &[String; 2], scale: f32) -> Label {
    let size = [(440. * scale) as usize, (42. * scale) as usize];
    let pixels = image(pen, (size[0], size[1]), scale, |p, full| {
        p.rect_filled(full, 0, Color32::from_rgb(18, 20, 24));
        for (line, y) in lines.iter().zip([4., 22.]) {
            let layout = p.layout_no_wrap(line.clone(), FontId::proportional(12.), Color32::WHITE);
            p.galley(pos2(8., y), layout, Color32::WHITE);
        }
    });
    Label {
        at: (8, 8),
        width: size[0] as u32,
        pixels,
    }
}
