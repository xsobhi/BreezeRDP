//! Game mode in the viewer's window: a window without borders on top of the
//! desktop's picture, which stays underneath and is there again afterwards.
use super::{mouse::Mouse, pane::Pane, show::Label, window::make};
use crate::{
    fullscreen::{Pen, image, scale},
    game::{press::Press, word::Word},
    native,
    viewer::Event,
};
use anyhow::Result;
use egui::{Color32, FontId, pos2};
use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

/// On the thread of the viewer's window.
pub struct Game {
    pub pane: Arc<Pane>,
    child: HWND,
    mouse: Mouse,
    press: Press,
    size: (usize, usize),
    visible: bool,
    pub numbers: bool,
    pub chosen: bool,
    text: (Label, Option<Instant>),
    pen: Pen,
}

impl Game {
    /// `chosen` by the person, not switched on by itself.
    pub fn open(parent: isize, chosen: bool) -> Result<Self> {
        let parent = HWND(parent as *mut _);
        let child = make(Some(parent), [0, 0, 16, 16])?;
        Ok(Self {
            pane: Arc::new(Pane {
                window: child.0 as isize,
                ..Default::default()
            }),
            child,
            mouse: Mouse::new(parent),
            press: Press::default(),
            size: (0, 0),
            visible: false,
            numbers: false,
            chosen,
            text: Default::default(),
            pen: None,
        })
    }

    /// From here on mouse and keyboard go through `input`.
    pub fn runs(&self) -> bool {
        self.visible && self.pane.line.lock().unwrap().is_some()
    }

    /// And nowhere else.
    pub fn plays(&self) -> bool {
        self.runs() && (!self.pane.beside.load(Relaxed) || self.pane.grip.lock().unwrap().holds())
    }

    /// What the person did, right away. `changed`: the window did, so let go of
    /// everything.
    pub fn input(&mut self, events: &[Event], active: bool, changed: bool) {
        let Some(line) = self.pane.line.lock().unwrap().clone() else {
            return;
        };
        let mut grip = self.pane.grip.lock().unwrap();
        if native::MOUSE.take() {
            grip.key();
            self.pane.tell(if grip.holds() {
                "The mouse belongs to the game. Ctrl+Alt+Page Up gives it back"
            } else {
                "The mouse is free. Ctrl+Alt+Page Up gives it to the game"
            });
        }
        let holds = active && grip.holds();
        drop(grip);
        self.mouse.hold(holds);
        if self.pane.active.swap(active, Relaxed) && !active || changed {
            line.say([Word::LetGo]);
        }
        if active && (holds || !self.pane.beside.load(Relaxed)) {
            let desktop = *self.pane.desktop.lock().unwrap();
            let words = self.press.words(events, holds, self.size, desktop);
            if !words.is_empty() {
                line.say(words);
            }
        }
    }

    pub fn notice(&self) -> Option<String> {
        self.pane.notice.lock().unwrap().take()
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
        let shown = self.pane.shown.load(Relaxed);
        if self.visible != shown {
            self.visible = shown;
            let _ = unsafe { ShowWindow(self.child, if shown { SW_SHOWNA } else { SW_HIDE }) };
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
        if again && let Some(pictures) = &*self.pane.pictures.lock().unwrap() {
            let _ = pictures.upgrade().map(|queue| queue.try_send(None));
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
