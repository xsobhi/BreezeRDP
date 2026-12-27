use crate::{
    Profile,
    client::{self, Options, Session},
    flow::{self, Order},
    link::{dial::State, known},
    monitors::Want,
    scene::{Scene, Shared},
    udp,
};
use anyhow::Result;
use ironrdp_input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use minifb::{ScaleMode, Window, WindowOptions};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    task::JoinHandle,
};
use zeroize::Zeroizing;

/// The words in the title bar while nothing special happens: with Link also how the line is.
fn titled(title: &str) -> String {
    known::state().map_or(title.into(), |s| format!("{title}    {}", s.words()))
}

const TICK: Duration = Duration::from_millis(12);

// Use the very same integer viewport for rendering and input. Platforms
// differ in how they align a letterboxed image in the window.
pub fn viewport((ww, wh): (usize, usize), (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
    let dw = ww.min(wh * w / h).max(1);
    let dh = wh.min(ww * h / w).max(1);
    ((ww - dw) / 2, (wh - dh) / 2, dw, dh)
}
pub fn pointer(
    (x, y): (f32, f32),
    (ww, wh): (usize, usize),
    (w, h): (usize, usize),
) -> Option<MousePosition> {
    if ww == 0 || wh == 0 || w == 0 || h == 0 {
        return None;
    }
    let (left, top, dw, dh) = viewport((ww, wh), (w, h));
    let x = x - left as f32;
    let y = y - top as f32;
    if !(0.0..dw as f32).contains(&x) || !(0.0..dh as f32).contains(&y) {
        return None;
    }
    Some(MousePosition {
        x: ((x as usize * w) / dw).min(w - 1) as u16,
        y: ((y as usize * h) / dh).min(h - 1) as u16,
    })
}

pub fn requested_size((ww, wh): (usize, usize), profile: Profile) -> Option<(u32, u32)> {
    if ww < 200 || wh < 200 {
        return None;
    }
    let edge = ww.max(wh);
    let limit = edge.min(profile.width() as usize);
    let w = (ww * limit / edge) as u32 & !3;
    let h = (wh * limit / edge) as u32 & !1;
    (w >= 200 && h >= 200).then_some((w, h))
}

/// Local input in the order it happened. Positions are window pixels.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Key(u16, bool),
    Move(f32, f32),
    Button(MouseButton, bool),
    /// Vertical or horizontal, 120 units to a wheel step.
    Wheel(bool, i32),
}

// Keys come through a callback: a key pressed and released between two
// redraws, and the order of a shortcut, would be lost by asking for a state.
#[cfg(not(windows))]
type Keys = std::rc::Rc<std::cell::RefCell<Vec<Event>>>;
#[cfg(not(windows))]
struct Listener(Keys);
#[cfg(not(windows))]
impl minifb::InputCallback for Listener {
    fn add_char(&mut self, _: u32) {}
    fn set_key_state(&mut self, key: minifb::Key, down: bool) {
        if let Some(code) = crate::input::scan(key) {
            self.0.borrow_mut().push(Event::Key(code, down));
        }
    }
}

struct Input {
    #[cfg(not(windows))]
    keys: Keys,
    /// The pointer is over the picture, not over the black bars.
    inside: bool,
    /// Parts of a wheel step from touchpads, horizontal and vertical.
    wheel: [i32; 2],
}

impl Input {
    fn new(window: &mut Window) -> Self {
        #[cfg(windows)]
        crate::native::hook(window);
        #[cfg(not(windows))]
        let keys = {
            let keys = Keys::default();
            window.set_input_callback(Box::new(Listener(keys.clone())));
            keys
        };
        Self {
            #[cfg(not(windows))]
            keys,
            inside: false,
            wheel: [0; 2],
        }
    }

    #[cfg(windows)]
    fn events(&mut self, _: &Window) -> Vec<Event> {
        crate::native::events()
    }

    #[cfg(not(windows))]
    fn events(&mut self, window: &Window) -> Vec<Event> {
        use minifb::{MouseButton as Button, MouseMode};
        let mut list = Vec::new();
        if let Some((x, y)) = window.get_unscaled_mouse_pos(MouseMode::Pass) {
            list.push(Event::Move(x, y));
        }
        list.append(&mut self.keys.borrow_mut());
        for (local, remote) in [
            (Button::Left, MouseButton::Left),
            (Button::Right, MouseButton::Right),
            (Button::Middle, MouseButton::Middle),
        ] {
            list.push(Event::Button(remote, window.get_mouse_down(local)));
        }
        let (dx, dy) = window.get_scroll_wheel().unwrap_or_default();
        // On X11 the library counts one wheel step twice, press and release.
        let step = if cfg!(target_os = "macos") { 120. } else { 60. };
        list.push(Event::Wheel(false, (dx * step).round() as i32));
        list.push(Event::Wheel(true, (dy * step).round() as i32));
        list
    }

    fn translate(
        &mut self,
        events: Vec<Event>,
        window: (usize, usize),
        desktop: (usize, usize),
    ) -> Vec<Operation> {
        let mut list = Vec::new();
        for event in events {
            match event {
                Event::Key(code, true) => {
                    list.push(Operation::KeyPressed(Scancode::from_u16(code)));
                }
                Event::Key(code, false) => {
                    list.push(Operation::KeyReleased(Scancode::from_u16(code)));
                }
                Event::Move(x, y) => {
                    let position = pointer((x, y), window, desktop);
                    self.inside = position.is_some();
                    list.extend(position.map(Operation::MouseMove));
                }
                Event::Button(button, true) if self.inside => {
                    list.push(Operation::MouseButtonPressed(button));
                }
                Event::Button(_, true) => {}
                Event::Button(button, false) => {
                    list.push(Operation::MouseButtonReleased(button));
                }
                Event::Wheel(is_vertical, units) if self.inside => {
                    let pending = &mut self.wheel[usize::from(is_vertical)];
                    *pending += units;
                    let steps = *pending / 120;
                    *pending %= 120;
                    // Whole steps only: some servers scroll a full step for
                    // every event, however small.
                    for _ in 0..steps.abs().min(10) {
                        list.push(Operation::WheelRotations(WheelRotations {
                            is_vertical,
                            rotation_units: 120 * steps.signum() as i16,
                        }));
                    }
                }
                Event::Wheel(..) => {}
            }
        }
        list
    }
}

fn interrupted(error: &anyhow::Error) -> bool {
    use std::io::{Error, ErrorKind::*};
    error.downcast_ref::<Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            UnexpectedEof
                | ConnectionAborted
                | ConnectionReset
                | BrokenPipe
                | TimedOut
                | NotConnected
        )
    })
}

/// UDP died under the desktop. Either end can notice first, and a server that
/// does closes TCP as well.
pub fn lost_udp(over_udp: bool, error: &anyhow::Error) -> bool {
    error.is::<udp::Lost>() || over_udp && interrupted(error)
}

#[cfg(windows)]
use crate::fullscreen::Screen;
// shortcut: full screen is for Windows only, the window library has none on
// Linux and macOS. Those keep a normal window.
#[cfg(not(windows))]
struct Screen;
impl Screen {
    /// No desktop for a while: no picture, no full screen. True: it was on.
    fn clear(
        &mut self,
        #[cfg_attr(not(windows), allow(unused_variables))] window: &Window,
    ) -> bool {
        #[cfg(windows)]
        crate::surface::set(crate::native::handle(), None);
        #[cfg(windows)]
        return self.leave(window);
        #[cfg(not(windows))]
        false
    }
}

/// When the system's own key combinations, such as Alt+Tab, go to the remote computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum KeysGo {
    #[default]
    FullScreen,
    Always,
    Never,
}

/// How the window starts.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct View {
    /// Keep the negotiated pixel size when resizing the viewer window
    #[arg(long)]
    pub fixed_size: bool,
    /// Retry a dropped connection to the same computer up to three times
    #[arg(long)]
    pub reconnect: bool,
    /// Size of the window inside, such as 1280x800. Without it the window is as large as the
    /// screen allows
    #[cfg(windows)]
    #[arg(long, value_parser = size, conflicts_with = "full_screen")]
    pub size: Option<(usize, usize)>,
    /// Start in full screen
    #[cfg(windows)]
    #[arg(long)]
    pub full_screen: bool,
    /// Start on this monitor. The main one is 1
    #[cfg(windows)]
    #[arg(long)]
    pub monitor: Option<usize>,
    /// Use all monitors in full screen, each as a monitor of the other computer
    #[cfg(windows)]
    #[arg(long, conflicts_with = "fixed_size")]
    pub all_monitors: bool,
    /// When Alt+Tab, the Windows key and the like go to the other computer
    #[cfg(windows)]
    #[arg(long, value_enum, default_value_t)]
    pub windows_keys: KeysGo,
}

/// "1280x800"
pub fn size(text: &str) -> Result<(usize, usize), String> {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|(w, h)| (200..=8192).contains(w) && (200..=8192).contains(h))
        .ok_or_else(|| "Expected a width and a height such as 1280x800".into())
}

pub async fn open(mut options: Options, view: View) -> Result<()> {
    let View {
        fixed_size,
        reconnect,
        ..
    } = view;
    #[cfg(windows)]
    crate::fullscreen::prepare();
    #[cfg(windows)]
    let start = crate::fullscreen::start(&view);
    #[cfg(windows)]
    {
        options.size = start.size;
    }
    let profile = options.profile;
    let address = crate::trust::address(&options.host, options.port);
    // Link carries TCP, and brings the desktop back whatever was ticked.
    let far = known::is(&options.host);
    let reconnect = reconnect || far;
    options.udp &= !far && !udp::avoided(&address);
    // Kept for the whole session: a lost UDP channel means signing in again.
    let secret = Zeroizing::new(std::mem::take(&mut options.password));
    let mut template = options.clone();
    options.password = secret.to_string();
    let name = known::called(&options.host);
    #[cfg(windows)]
    let mut screen = Screen::new(
        name.clone(),
        view.all_monitors.then(|| profile.width()),
        view.windows_keys,
    );
    let title = format!("{name} - BreezeRDP");
    #[cfg(not(windows))]
    let mut screen = Screen;
    let mut session = client::connect(options).await?;
    let mut window = Window::new(
        &titled(&title),
        session.image.width() as usize,
        session.image.height() as usize,
        WindowOptions {
            resize: true,
            scale_mode: ScaleMode::Stretch,
            ..Default::default()
        },
    )?;
    window.set_target_fps(0);
    #[cfg(windows)]
    let _nothing_after_the_window = crate::surface::Shown;
    #[cfg(windows)]
    crate::fullscreen::place(
        &mut window,
        // A window can be larger than the picture that the quality allows.
        if view.fixed_size { None } else { view.size }
            .unwrap_or((session.image.width().into(), session.image.height().into())),
        start.corner,
    );
    let mut input = Input::new(&mut window);
    #[cfg(windows)]
    {
        crate::shell::icon(crate::native::handle());
        if view.full_screen {
            screen.enter(&window);
        }
    }
    let (mut attempts, mut resumed) = (0u32, false);
    loop {
        let began = Instant::now();
        let shown = show(
            &mut window,
            &mut input,
            &mut screen,
            session,
            How {
                title: &title,
                profile,
                fixed_size,
                resumed,
            },
        );
        let (Err(failure), over_udp) = Box::pin(shown).await else {
            return Ok(());
        };
        resumed = true;
        // Three tries for one loss, not for a long session.
        if began.elapsed() > Duration::from_secs(60) {
            attempts = 0;
        }
        let lost_udp = template.udp && lost_udp(over_udp, &failure);
        let again = lost_udp || reconnect && interrupted(&failure);
        if !window.is_open() || !again || attempts >= 3 {
            return Err(failure);
        }
        // A line that loses UDP once gets TCP alone from here on.
        template.udp &= !lost_udp;
        template.size = Some(window.get_size());
        eprintln!("{failure:#}");
        // While the title bar shows how it goes the keyboard is free. Only
        // the change to TCP is quick enough to keep the picture meanwhile.
        let (mut quick, since) = (lost_udp, Instant::now());
        let mut was_full = !quick && screen.clear(&window);
        loop {
            attempts += 1;
            let wait = if quick { 0 } else { 1 << attempts };
            let words = if far {
                State::Away.words().into()
            } else {
                format!("Reconnecting {attempts}/3")
            };
            window.set_title(&format!("{title}    {words}"));
            eprintln!("{words}");
            let mut target = template.clone();
            target.password = secret.to_string();
            // On its own, because dragging the window stops this loop.
            let mut next = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(wait)).await;
                client::connect(target).await
            });
            let result = loop {
                tokio::select! {
                    r=&mut next=>break r?,
                    _=tokio::time::sleep(Duration::from_millis(32))=>{
                        if quick && since.elapsed() > Duration::from_secs(4) {
                            quick = false;
                            was_full = screen.clear(&window);
                        }
                        #[cfg(windows)]
                        window.update();
                        #[cfg(not(windows))]
                        if quick {
                            window.update();
                        } else {
                            window.update_with_buffer(&[0x102436; 64],8,8)?;
                        }
                        if !window.is_open() {
                            next.abort();
                            return Ok(());
                        }
                    }
                }
            };
            match result {
                Ok(new_session) => {
                    window.set_title(&titled(&title));
                    session = new_session;
                    // Not where the whole line was gone.
                    if quick && let Err(e) = udp::avoid(&address, &failure) {
                        eprintln!("{e:#}");
                    }
                    if was_full {
                        #[cfg(windows)]
                        screen.enter(&window);
                    }
                    break;
                }
                // Retry a failed socket open only. A peer that rejects TLS
                // or authentication must never be given a second attempt.
                Err(e) if attempts < 3 && e.is::<client::SocketOpen>() => {
                    if std::mem::take(&mut quick) {
                        was_full = screen.clear(&window);
                    }
                    // A network may be gone for an hour. Closing the window ends this.
                    if far {
                        attempts = 0;
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[derive(Clone, Copy)]
struct How<'a> {
    title: &'a str,
    profile: Profile,
    fixed_size: bool,
    resumed: bool,
}

/// Until the window is closed or the connection ends. The second value: the
/// desktop came over UDP.
async fn show(
    window: &mut Window,
    input: &mut Input,
    #[cfg_attr(not(windows), allow(unused_variables))] screen: &mut Screen,
    session: Session,
    how: How<'_>,
) -> (Result<()>, bool) {
    eprintln!("Desktop ready");
    if let Some(state) = known::state() {
        eprintln!("{}", state.words());
    }
    let shared = Arc::new(Shared::default());
    shared.update(&session.image, &[]);
    let scene = Scene::new(shared.clone());
    #[cfg(windows)]
    crate::surface::set(crate::native::handle(), Some(scene));
    let (orders, received) = unbounded_channel();
    let connection = tokio::spawn(flow::run(session, shared.clone(), received));
    let looked = look(
        window,
        input,
        screen,
        &shared,
        #[cfg(not(windows))]
        scene,
        orders,
        &connection,
        how,
    );
    // Its end also closes the channel for orders, which ends the connection.
    let looked = looked.await;
    match (looked, connection.await) {
        (Ok(()), Ok(ended)) => ended,
        (Err(error), _) => (Err(error), false),
        (_, Err(error)) => (Err(error.into()), false),
    }
}

/// The desktop that suits the window as it is now.
fn wanted(
    window: &Window,
    #[cfg_attr(not(windows), allow(unused_variables))] screen: &Screen,
    profile: Profile,
) -> Option<Want> {
    #[cfg(windows)]
    if let Some(places) = screen.monitors() {
        return Some(Want::Monitors(places.to_vec()));
    }
    requested_size(window.get_size(), profile).map(|(w, h)| Want::Size(w, h))
}

/// The window's side: draw what came in, and pass on what the person does.
#[allow(clippy::too_many_arguments)]
async fn look(
    window: &mut Window,
    input: &mut Input,
    screen: &mut Screen,
    shared: &Shared,
    #[cfg(not(windows))] mut scene: Scene,
    orders: UnboundedSender<Order>,
    connection: &JoinHandle<(Result<()>, bool)>,
    how: How<'_>,
) -> Result<()> {
    let desktop = shared.frame().size;
    let mut last_request = Want::Size(desktop.0 as u32, desktop.1 as u32);
    let How {
        title,
        profile,
        fixed_size,
        resumed,
    } = how;
    let mut last_wanted = wanted(window, screen, profile);
    let mut pending = resumed.then(Instant::now);
    let mut focused = false;
    let _ = orders.send(Order::Focus(false));
    let (mut told, mut line) = (None, known::state());
    let mut events = Vec::new();
    let mut sent = Instant::now();
    while window.is_open() && !connection.is_finished() {
        #[cfg(windows)]
        shared.wake.wait();
        #[cfg(not(windows))]
        let _ = tokio::time::timeout(TICK, shared.wake.notified()).await;
        #[cfg(windows)]
        window.update();

        // A mouse reports up to a thousand positions a second. All else goes out at once.
        events.append(&mut input.events(window));
        let urgent = events.iter().any(|e| !matches!(e, Event::Move(..)));
        if urgent || sent.elapsed() >= TICK {
            sent = Instant::now();
            #[cfg(windows)]
            let active = crate::native::focused();
            #[cfg(not(windows))]
            let active = window.is_active();
            #[cfg(windows)]
            let changed = {
                screen.allow(shared.monitors.load(std::sync::atomic::Ordering::Relaxed));
                screen.step(window, &mut events, active)
            };
            #[cfg(not(windows))]
            let changed = false;
            let events = std::mem::take(&mut events);
            // The connection may just have ended. The loop sees it next time.
            if active {
                #[cfg(windows)]
                if !focused {
                    let (scroll, num, caps) = crate::native::locks();
                    let _ = orders.send(Order::Locks(scroll, num, caps));
                }
                let desktop = shared.frame().size;
                let list = input.translate(events, window.get_size(), desktop);
                if !list.is_empty() {
                    let _ = orders.send(Order::Input(list));
                }
            }
            if focused && !active || changed {
                let _ = orders.send(Order::Release);
            }
            if focused != active {
                let _ = orders.send(Order::Focus(active));
            }
            focused = active;
            #[cfg(windows)]
            if crate::native::STOP_FILES.take() {
                let _ = orders.send(Order::StopFiles);
            }
        }

        let size = window.get_size();
        #[cfg(windows)]
        crate::surface::scene(|scene| {
            let parts = scene.draw(size, Some(screen))?;
            crate::surface::show(crate::native::handle(), scene, &parts);
            anyhow::Ok(())
        })
        .transpose()?;
        // shortcut: the window library draws all of it here, every time.
        // Draw parts as on Windows when Linux or macOS get slow.
        #[cfg(not(windows))]
        {
            scene.draw(size)?;
            window.update_with_buffer(&scene.pixels, scene.canvas.0, scene.canvas.1)?;
        }

        if !fixed_size {
            let want = wanted(window, screen, profile);
            if want != last_wanted {
                last_wanted = want;
                pending = Some(Instant::now());
            }
        }
        if pending.is_some_and(|since| since.elapsed() >= Duration::from_millis(300)) {
            pending = None;
            if let Some(want) = &last_wanted
                && *want != last_request
            {
                last_request = want.clone();
                let _ = orders.send(Order::Resize(want.clone()));
            }
        }
        if let Some(notice) = shared.frame().notice.take() {
            window.set_title(&format!("{title}    {notice}"));
            told = Some(Instant::now());
            #[cfg(windows)]
            screen.tell(notice);
        }
        if told.is_some_and(|at: Instant| at.elapsed() > Duration::from_secs(8)) {
            window.set_title(&titled(title));
            told = None;
        }
        let now = known::state();
        if now != line {
            line = now;
            told = None;
            window.set_title(&titled(title));
            if let Some(state) = now {
                eprintln!("{}", state.words());
                #[cfg(windows)]
                screen.tell(state.words().into());
            }
        }
    }
    Ok(())
}

#[test]
fn retry_only_on_transport_loss() {
    assert!(interrupted(
        &std::io::Error::from(std::io::ErrorKind::ConnectionReset).into()
    ));
    assert!(!interrupted(&anyhow::anyhow!("Server closed the session")));
    assert!(!interrupted(
        &std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()
    ));
}

#[test]
fn letterbox_mapping() {
    let win = (1200, 600);
    let buffer = (1024, 768);
    assert!(pointer((199., 200.), win, buffer).is_none());
    assert!(pointer((1000., 200.), win, buffer).is_none());
    let p = pointer((600., 300.), win, buffer).unwrap();
    assert_eq!((p.x, p.y), (512, 384));
    assert!(pointer((200., 299.), (800, 1200), buffer).is_none());
    assert!(pointer((0., 0.), (0, 0), buffer).is_none());
    assert_eq!(
        requested_size((3840, 2160), Profile::Slow),
        Some((1024, 576))
    );
    assert_eq!(
        requested_size((801, 601), Profile::Balanced),
        Some((800, 600))
    );
    assert_eq!(requested_size((200, 2000), Profile::Slow), None);
}

#[test]
fn input_keeps_order_and_whole_wheel_steps() {
    let mut input = Input {
        #[cfg(not(windows))]
        keys: Keys::default(),
        inside: false,
        wheel: [0; 2],
    };
    let mut run = |events: &[Event]| input.translate(events.to_vec(), (200, 100), (100, 100));
    // A press on the black bar is not a press on the desktop.
    let press = Event::Button(MouseButton::Left, true);
    let release = Event::Button(MouseButton::Left, false);
    assert!(run(&[Event::Move(10., 10.), press, Event::Wheel(true, 120)]).is_empty());
    // Tap and shortcut inside one redraw: nothing lost, order kept.
    let list = run(&[
        Event::Move(100., 50.),
        Event::Key(0x1d, true),
        Event::Key(0x2e, true),
        press,
        release,
        Event::Key(0x2e, false),
        Event::Key(0x1d, false),
    ]);
    assert!(matches!(
        list.as_slice(),
        [
            Operation::MouseMove(MousePosition { x: 50, y: 50 }),
            Operation::KeyPressed(_),
            Operation::KeyPressed(_),
            Operation::MouseButtonPressed(_),
            Operation::MouseButtonReleased(_),
            Operation::KeyReleased(_),
            Operation::KeyReleased(_),
        ]
    ));
    // Touchpad crumbs add up to one step, a fast wheel gives several.
    let steps = |list: Vec<Operation>| list.len();
    assert_eq!(steps(run(&[Event::Wheel(true, -50); 2])), 0);
    assert_eq!(steps(run(&[Event::Wheel(true, -50)])), 1);
    assert_eq!(steps(run(&[Event::Wheel(true, 390)])), 3);
}

/// AltGr on a keyboard that has it: Windows itself puts a left Ctrl before the
/// right Alt, and its own client passes on both. [MS-RDPBCGR] 2.2.8.1.2.2.1:
/// the right Alt has the code of the left one and the extended flag.
#[test]
fn altgr_goes_out_as_left_ctrl_and_right_alt() {
    use ironrdp_pdu::input::fast_path::{FastPathInputEvent::KeyboardEvent, KeyboardFlags};
    let mut input = Input {
        #[cfg(not(windows))]
        keys: Keys::default(),
        inside: false,
        wheel: [0; 2],
    };
    let keys = [
        (0x1d, true),
        (0xe038, true),
        (0x10, true),
        (0x10, false),
        (0x1d, false),
        (0xe038, false),
    ];
    let events = keys.map(|(code, down)| Event::Key(code, down)).to_vec();
    let sent = ironrdp_input::Database::new().apply(input.translate(events, (9, 9), (9, 9)));
    let (up, more) = (KeyboardFlags::RELEASE, KeyboardFlags::EXTENDED);
    assert_eq!(
        sent.to_vec(),
        [
            KeyboardEvent(KeyboardFlags::empty(), 0x1d),
            KeyboardEvent(more, 0x38),
            KeyboardEvent(KeyboardFlags::empty(), 0x10),
            KeyboardEvent(up, 0x10),
            KeyboardEvent(up, 0x1d),
            KeyboardEvent(up | more, 0x38),
        ]
    );
}
