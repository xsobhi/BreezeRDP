//! Where a signed-in client sits: at one display, or on the page that shows
//! them all. The page is drawn here, so every client gets it.
use crate::{
    clip::Clipboard,
    delta::Rect,
    displays::{Finder, Found},
    gfx::Wake,
    input::Controller,
    layout::{Layout, Place},
    page::Page,
    session,
    host_sound::Sound,
    x11,
};
use anyhow::{Context, Result};
use ironrdp_server::{
    ConnectionInfo, DisplayUpdate, KeyboardEvent, MouseEvent, RdpServerInputHandler,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;

/// How long a client whose line broke finds its display again.
const RETURN: Duration = Duration::from_secs(300);
/// How long its display may take to answer until the client has to choose.
const ANSWER: Duration = Duration::from_secs(60);
/// Between two looks for displays while the page is open.
const LOOK: Duration = Duration::from_secs(5);

/// What to do when the displays are known.
#[derive(Clone, Copy, PartialEq)]
enum Goal {
    /// Sit down at once if there is no choice.
    Only,
    Return(u32, Instant),
    Choose,
}

struct State {
    /// Counts moves from page to display and back.
    turn: u64,
    present: bool,
    goal: Goal,
    /// Somebody else got in while the client was still here.
    newcomer: bool,
    client: String,
    windows: u32,
    repeats: bool,
    at: Option<u32>,
    controller: Option<Controller>,
    /// Ctrl, Alt, Shift and D.
    held: [bool; 4],
    /// Where codes go. Until one is right there is nothing but the page that
    /// asks for it: no displays, no clipboard, no sound.
    lock: Option<UnboundedSender<String>>,
}

/// Who left which display, until when it is kept for them.
pub type Left = Arc<Mutex<Option<(String, u32, Instant)>>>;

pub struct Seat {
    left: Left,
    folder: PathBuf,
    keyboard: Option<String>,
    layout: Layout,
    clipboard: Clipboard,
    /// None when it is switched off.
    sound: Option<Sound>,
    wake: Arc<Wake>,
    state: Mutex<State>,
    page: Mutex<Page>,
}

impl Seat {
    pub fn new(
        folder: PathBuf,
        keyboard: Option<String>,
        layout: Layout,
        clipboard: Clipboard,
        sound: Option<Sound>,
        wake: Arc<Wake>,
        left: Left,
    ) -> Arc<Self> {
        let last = std::fs::read_to_string(folder.join("last")).ok();
        Arc::new(Self {
            left,
            page: Mutex::new(Page::new(last.and_then(|n| n.parse().ok()))),
            folder,
            keyboard,
            layout,
            clipboard,
            sound,
            wake,
            state: Mutex::new(State {
                turn: 0,
                present: false,
                goal: Goal::Only,
                newcomer: false,
                client: String::new(),
                windows: 0,
                repeats: true,
                at: None,
                controller: None,
                held: [false; 4],
                lock: None,
            }),
        })
    }

    pub fn connected(self: &Arc<Self>, info: &ConnectionInfo) {
        let mut state = self.state.lock().unwrap();
        state.present = true;
        state.newcomer = false;
        state.client = info.client_name.clone();
        state.windows = info.keyboard_layout;
        // Our viewer up to 0.3 leaves repeating to the host.
        state.repeats = info.client_name != "BreezeRDP" || info.client_build != 0;
        self.layout
            .rescale(info.desktop_scale_factor.unwrap_or(100));
        if state.lock.is_some() {
            self.page.lock().unwrap().ask();
            self.wake.set();
        } else {
            self.enter(&mut state);
        }
    }

    /// The password was right, but a code has to follow.
    pub fn lock(&self, codes: UnboundedSender<String>) {
        self.state.lock().unwrap().lock = Some(codes);
    }

    pub fn locked(&self) -> bool {
        self.state.lock().unwrap().lock.is_some()
    }

    pub fn unlock(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        if state.lock.take().is_some() && state.present {
            self.enter(&mut state);
        }
    }

    pub fn wrong_code(&self) {
        self.page.lock().unwrap().wrong_code();
        self.wake.set();
    }

    fn enter(self: &Arc<Self>, state: &mut State) {
        let back = self.left.lock().unwrap().take_if(|(client, _, until)| {
            // The name is only a hint. Who got here knows the password.
            *client == state.client && Instant::now() < *until
        });
        state.goal = back.map_or(Goal::Only, |(_, number, _)| {
            Goal::Return(number, Instant::now() + ANSWER)
        });
        self.show_page(state, None);
    }

    /// A correct password. Before that nothing here may change.
    pub fn admitted(&self) {
        self.state.lock().unwrap().newcomer = true;
    }

    /// `broken` when the client did not say goodbye.
    pub fn disconnected(&self, broken: bool) {
        let mut state = self.state.lock().unwrap();
        // A client that takes over from itself had lost its line as well.
        let broken = broken || state.newcomer;
        // The line may break again before the display was found.
        let at = match state.goal {
            Goal::Return(number, _) => Some(number),
            _ => state.at,
        };
        state.at = None;
        state.goal = Goal::Choose;
        if let Some(number) = at.filter(|_| broken) {
            let left = (state.client.clone(), number, Instant::now() + RETURN);
            *self.left.lock().unwrap() = Some(left);
        }
        state.present = false;
        state.controller = None;
        state.turn += 1;
        self.layout.put(Place::Page);
        self.clipboard.reset();
        self.listen(false);
    }

    fn listen(&self, here: bool) {
        if let Some(sound) = &self.sound {
            sound.at(here);
        }
    }

    pub fn rescale(&self, scale: u32) {
        if self.layout.rescale(scale)
            && let Place::Own(name) = self.layout.place()
        {
            session::rescale(name, scale);
        }
    }

    fn show_page(self: &Arc<Self>, state: &mut State, note: Option<String>) {
        state.controller = None;
        state.at = None;
        state.turn += 1;
        self.layout.put(Place::Page);
        self.clipboard.at(None);
        self.listen(false);
        self.page.lock().unwrap().open(note);
        self.wake.set();
        let (seat, turn) = (self.clone(), state.turn);
        std::thread::spawn(move || seat.look(turn));
    }

    /// Keep the page up to date until it closes.
    fn look(self: Arc<Self>, turn: u64) {
        let mut finder = Finder::default();
        loop {
            let found = finder.find(&self.folder).unwrap_or_else(|e| {
                eprintln!("Looking for displays: {e:#}");
                Vec::new()
            });
            let goal = {
                let mut state = self.state.lock().unwrap();
                if state.turn != turn || !state.present {
                    return;
                }
                match state.goal {
                    // A busy display can miss a look.
                    Goal::Return(number, until)
                        if Instant::now() < until && found.iter().all(|f| f.number != number) =>
                    {
                        eprintln!("Display :{number}, where the client was, does not answer");
                        state.goal
                    }
                    // Right after the start its window manager may be missing.
                    Goal::Only if finder.missed || !found.iter().any(|f| f.managed) => state.goal,
                    _ => std::mem::replace(&mut state.goal, Goal::Choose),
                }
            };
            let at = match goal {
                Goal::Return(number, _) => found.iter().find(|f| f.number == number),
                Goal::Only if !finder.missed => only(&found),
                _ => None,
            }
            .map(|f| f.number);
            self.page.lock().unwrap().set(found);
            if let Some(number) = at {
                self.choose(number);
            }
            self.wake.set();
            std::thread::sleep(match goal {
                Goal::Choose => LOOK,
                _ => LOOK / 5,
            });
        }
    }

    /// Sit down at a display of the list.
    fn choose(&self, number: u32) {
        let own = self.page.lock().unwrap().own(number);
        let name = format!(":{number}");
        let controller = Controller::at(&name, self.layout.clone(), !own);
        let mut state = self.state.lock().unwrap();
        if !state.present || state.at.is_some() || state.lock.is_some() {
            return;
        }
        match controller {
            Ok(controller) => state.controller = Some(controller),
            Err(e) => {
                eprintln!("Display {name}: {e:#}");
                let note = format!("Display {name} could not be opened.");
                self.page.lock().unwrap().open(Some(note));
                return;
            }
        }
        println!("At display {name}");
        self.clipboard.at(Some(&name));
        self.listen(true);
        state.at = Some(number);
        state.goal = Goal::Choose;
        state.turn += 1;
        self.page.lock().unwrap().last = Some(number);
        let _ = session::write_private(&self.folder.join("last"), number.to_string().as_bytes());
        if own {
            self.layout.put(Place::Own(name.clone()));
            let (chosen, windows, repeats) = (self.keyboard.clone(), state.windows, state.repeats);
            session::rescale(name.clone(), self.layout.scale());
            std::thread::spawn(move || {
                session::keyboard(&name, chosen.as_deref(), windows, repeats)
            });
        } else {
            self.layout.put(Place::Other);
        }
        self.wake.set();
    }

    /// The display of that turn is gone.
    fn lost(self: &Arc<Self>, turn: u64, why: &anyhow::Error) {
        let mut state = self.state.lock().unwrap();
        if let Some(number) = state.at.filter(|_| state.turn == turn) {
            eprintln!("Display :{number}: {why:#}");
            self.show_page(&mut state, Some(format!("Display :{number} was closed.")));
        }
    }
}

/// The display to open without asking: the only one, or the only one that
/// somebody works at.
fn only(found: &[Found]) -> Option<&Found> {
    let mut used = found.iter().filter(|f| f.managed);
    match (used.next(), used.next(), found) {
        (Some(one), None, _) | (None, None, [one]) => Some(one),
        _ => None,
    }
}

#[derive(Clone)]
pub struct Input(pub Arc<Seat>);

impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, event: KeyboardEvent) {
        let mut state = self.0.state.lock().unwrap();
        // Keyboards on a screen send letters, not keys.
        if let KeyboardEvent::UnicodePressed(letter) = event
            && state.controller.is_none()
        {
            self.0.page.lock().unwrap().letter(letter);
            self.0.wake.set();
            return;
        }
        let key = match event {
            KeyboardEvent::Pressed { code, extended, .. } => Some((code, extended, true)),
            KeyboardEvent::Released { code, extended, .. } => Some((code, extended, false)),
            KeyboardEvent::Synchronize(_) => {
                state.held = [false; 4];
                None
            }
            _ => None,
        };
        if let Some((code, _, down)) = key {
            let place = match code {
                0x1d => Some(0),
                0x38 => Some(1),
                0x2a | 0x36 => Some(2),
                0x20 => Some(3),
                _ => None,
            };
            if let Some(place) = place {
                state.held[place] = down;
                // In any order: FreeRDP leaves when D comes last.
                if down && state.held == [true; 4] && state.at.is_some() {
                    self.0.show_page(&mut state, None);
                    return;
                }
            }
        }
        if let Some(controller) = &mut state.controller {
            controller.keyboard(event);
        } else if let Some((code, extended, down)) = key {
            self.0.page.lock().unwrap().key(code, extended, down);
            self.0.wake.set();
        }
    }

    fn mouse(&mut self, event: MouseEvent) {
        let mut state = self.0.state.lock().unwrap();
        if let Some(controller) = &mut state.controller {
            controller.mouse(event);
        } else {
            self.0.page.lock().unwrap().mouse(event);
            self.0.wake.set();
        }
    }
}

enum Shown {
    /// Pixels of the page, and whether the client knows to show an arrow.
    Page(Vec<u32>, bool),
    Screen(x11::Screen),
}

/// What the client sees: a display, or for a seat whatever it is turned to.
pub struct View {
    seat: Option<(Arc<Seat>, u64)>,
    wake: Arc<Wake>,
    shown: Shown,
    /// Report everything next time.
    whole: bool,
    width: usize,
    height: usize,
}

impl View {
    /// The display of this process.
    pub fn screen(wake: &Arc<Wake>) -> Result<Self> {
        let screen = x11::Screen::open(None, wake.clone())?;
        Ok(Self {
            seat: None,
            wake: wake.clone(),
            whole: true,
            width: screen.width,
            height: screen.height,
            shown: Shown::Screen(screen),
        })
    }

    pub fn seat(seat: &Arc<Seat>) -> Self {
        Self {
            // No turn has this number, so the first look sits down.
            seat: Some((seat.clone(), u64::MAX)),
            wake: seat.wake.clone(),
            shown: Shown::Page(Vec::new(), false),
            whole: true,
            width: 0,
            height: 0,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn reread(&mut self) {
        self.whole = true;
    }

    /// Turn to where the seat is now.
    fn turn(&mut self, seat: &Arc<Seat>, now: u64) -> Result<()> {
        let wanted = seat.layout.wanted();
        let name = match seat.layout.place() {
            Place::Page => {
                self.shown = Shown::Page(Vec::new(), false);
                (self.width, self.height) = (wanted.width.into(), wanted.height.into());
                return Ok(());
            }
            Place::Own(name) => {
                // The program that set it up may be older or newer than us.
                if let Err(e) = x11::resize(&name, wanted, seat.layout.scale()) {
                    eprintln!("The desktop keeps its size: {e:#}");
                }
                name
            }
            Place::Other => {
                let state = seat.state.lock().unwrap();
                format!(
                    ":{}",
                    state.at.filter(|_| state.turn == now).context("Left")?
                )
            }
        };
        let screen = x11::Screen::open(Some(&name), self.wake.clone())?;
        (self.width, self.height) = (screen.width, screen.height);
        self.shown = Shown::Screen(screen);
        Ok(())
    }

    /// Changed rectangles since the last call. None if the size may be new.
    pub fn changes(&mut self) -> Result<Option<Vec<Rect>>> {
        let seat = self.seat.clone();
        if let Some((seat, turn)) = &seat {
            let now = seat.state.lock().unwrap().turn;
            if now != *turn {
                self.seat = Some((seat.clone(), now));
                self.whole = true;
                if let Err(e) = self.turn(seat, now) {
                    seat.lost(now, &e);
                    return Ok(Some(Vec::new()));
                }
                return Ok(None);
            }
        }
        match &mut self.shown {
            Shown::Screen(screen) => {
                screen.whole |= std::mem::take(&mut self.whole);
                let changes = screen.changes();
                (self.width, self.height) = (screen.width, screen.height);
                match (changes, seat) {
                    (Err(e), Some((seat, turn))) => {
                        seat.lost(turn, &e);
                        Ok(Some(Vec::new()))
                    }
                    (changes, _) => changes,
                }
            }
            Shown::Page(pixels, _) => {
                let (seat, _) = seat.context("A page without a seat")?;
                let size = seat.layout.current();
                (self.width, self.height) = (size.width.into(), size.height.into());
                let (w, h) = (self.width, self.height);
                let mut page = seat.page.lock().unwrap();
                let (drawn, chosen) = page.draw(w, h, seat.layout.scale(), self.whole);
                let code = page.code();
                drop(page);
                if let (Some(code), Some(codes)) = (code, &seat.state.lock().unwrap().lock) {
                    let _ = codes.send(code);
                }
                self.whole = false;
                if let Some(number) = chosen {
                    seat.choose(number);
                }
                let Some(new) = drawn else {
                    return Ok(Some(Vec::new()));
                };
                *pixels = new;
                Ok(Some(vec![Rect { x: 0, y: 0, w, h }]))
            }
        }
    }

    /// Pixels of one of the rectangles, row after row. None if they are gone.
    pub fn read(&mut self, r: Rect) -> Result<Option<&[u32]>> {
        let screen = match &mut self.shown {
            Shown::Page(pixels, _) => {
                return Ok((pixels.len() == r.w * r.h).then_some(pixels.as_slice()));
            }
            Shown::Screen(screen) => screen,
        };
        match (screen.read(r), &self.seat) {
            (Err(e), Some((seat, turn))) => {
                seat.lost(*turn, &e);
                Ok(None)
            }
            (read, _) => read,
        }
    }

    /// The pointer shape, if it changed.
    pub fn pointer(&mut self, known: &mut crate::pointers::Pointers) -> Option<DisplayUpdate> {
        match &mut self.shown {
            Shown::Page(_, told) => {
                (!std::mem::replace(told, true)).then_some(DisplayUpdate::DefaultPointer)
            }
            // A display that just closed is noticed when it is read.
            Shown::Screen(screen) => screen.cursor().ok()?.map(|cursor| known.show(cursor)),
        }
    }
}

#[test]
fn no_question_without_a_choice() {
    let found = |number, managed| Found {
        number,
        own: false,
        kind: "",
        size: (0, 0),
        managed,
        title: String::new(),
        picture: crate::displays::Picture::default(),
    };
    let number = |all: &[Found]| only(all).map(|f| f.number);
    assert_eq!(number(&[]), None);
    assert_eq!(number(&[found(4, false)]), Some(4));
    assert_eq!(number(&[found(4, false), found(5, false)]), None);
    assert_eq!(number(&[found(4, false), found(5, true)]), Some(5));
    assert_eq!(number(&[found(4, true), found(5, true)]), None);
}
