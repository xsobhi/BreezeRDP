use crate::Profile;
use crate::client::{self, Options, Session};
use anyhow::Result;
use ironrdp_input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_session::ActiveStageOutput;
use minifb::{ScaleMode, Window, WindowOptions};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

// Use the very same integer viewport for rendering and input. Platforms
// differ in how they align a letterboxed image in the window.
fn viewport((ww, wh): (usize, usize), (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
    let dw = ww.min(wh * w / h).max(1);
    let dh = wh.min(ww * h / w).max(1);
    ((ww - dw) / 2, (wh - dh) / 2, dw, dh)
}
fn pointer(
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

// Coalesce damage until the next display tick. Keep only a bounding box so
// a slow viewer never builds up an unbounded queue of small rectangles.
#[derive(Default)]
struct Damage {
    area: Option<InclusiveRectangle>,
    /// Mix neighbors when the picture does not fit the window's pixels.
    smooth: bool,
}

// Two colors, `part` of 256 from the second one.
fn mix(a: u32, b: u32, part: u32) -> u32 {
    let of = |mask| ((a & mask) * (256 - part) + (b & mask) * part) >> 8 & mask;
    of(0xff00ff) | of(0xff00)
}

// The two pixels around the center of pixel `at` of `out`, and the part of the
// second one.
fn between(at: usize, out: usize, size: usize) -> (usize, usize, u32) {
    let position = ((2 * at + 1) * size * 128 / out).saturating_sub(128);
    let first = (position >> 8).min(size - 1);
    (first, (first + 1).min(size - 1), (position & 255) as u32)
}

impl Damage {
    fn add(&mut self, r: &InclusiveRectangle) {
        if let Some(old) = &mut self.area {
            old.left = old.left.min(r.left);
            old.top = old.top.min(r.top);
            old.right = old.right.max(r.right);
            old.bottom = old.bottom.max(r.bottom);
        } else {
            self.area = Some(r.clone());
        }
    }

    fn full(&mut self) {
        self.area = Some(InclusiveRectangle {
            left: 0,
            top: 0,
            right: u16::MAX,
            bottom: u16::MAX,
        });
    }

    fn render(
        &mut self,
        src: &[u8],
        dst: &mut [u32],
        (width, height): (usize, usize),
        window: (usize, usize),
    ) {
        let Some(mut r) = self.area.take() else {
            return;
        };
        let (ox, oy, dw, dh) = viewport(window, (width, height));
        if self.smooth {
            // A pixel also shows up in its neighbors.
            let reach = 1 + width.div_ceil(dw) as u16;
            r.left = r.left.saturating_sub(reach);
            r.top = r.top.saturating_sub(reach);
            r.right = r.right.saturating_add(reach);
            r.bottom = r.bottom.saturating_add(reach);
        }
        let left = r.left as usize;
        let right = (r.right as usize + 1).min(width);
        if left >= right {
            return;
        }
        let src = src.as_chunks::<4>().0;
        // Invert the nearest-neighbor sampling map to bound the output work.
        let x1 = (left * dw).div_ceil(width);
        let x2 = (right * dw).div_ceil(width);
        let y1 = (r.top as usize * dh).div_ceil(height);
        let y2 = (((r.bottom as usize + 1).min(height)) * dh).div_ceil(height);
        let rgb = |pixel: &[u8; 4]| u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        if self.smooth {
            // Rows are stretched once and kept for the next ones that need them.
            let columns: Vec<_> = (x1..x2).map(|x| between(x, dw, width)).collect();
            let mut rows = [
                (usize::MAX, vec![0; x2 - x1]),
                (usize::MAX, vec![0; x2 - x1]),
            ];
            for y in y1..y2 {
                let (first, second, part) = between(y, dh, height);
                for line in [first, second] {
                    let (known, row) = &mut rows[line & 1];
                    if *known != line {
                        *known = line;
                        let from = &src[line * width..][..width];
                        for (out, &(a, b, part)) in row.iter_mut().zip(&columns) {
                            *out = mix(rgb(&from[a]), rgb(&from[b]), part);
                        }
                    }
                }
                let to = (oy + y) * window.0 + ox;
                let (above, below) = (&rows[first & 1].1, &rows[second & 1].1);
                for ((out, a), b) in dst[to + x1..to + x2].iter_mut().zip(above).zip(below) {
                    *out = mix(*a, *b, part);
                }
            }
            return;
        }
        for y in y1..y2 {
            let from = (y * height / dh) * width;
            let to = (oy + y) * window.0 + ox;
            if dw == width {
                for (out, pixel) in dst[to + x1..to + x2]
                    .iter_mut()
                    .zip(&src[from + x1..from + x2])
                {
                    *out = rgb(pixel);
                }
            } else {
                for x in x1..x2 {
                    dst[to + x] = rgb(&src[from + x * width / dw]);
                }
            }
        }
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
pub fn lost_udp(session: &Session, error: &anyhow::Error) -> bool {
    error.is::<crate::udp::Lost>() || session.over_udp() && interrupted(error)
}

#[cfg(windows)]
use crate::fullscreen::Screen;
// shortcut: full screen is for Windows only, the window library has none on
// Linux and macOS. Those keep a normal window.
#[cfg(not(windows))]
struct Screen;

pub async fn open(mut options: Options, fixed_size: bool, reconnect: bool) -> Result<()> {
    #[cfg(windows)]
    crate::fullscreen::prepare();
    let profile = options.profile;
    // Kept for the whole session: a lost UDP channel means signing in again.
    let secret = Zeroizing::new(std::mem::take(&mut options.password));
    let mut template = options.clone();
    options.password = secret.to_string();
    #[cfg(windows)]
    let mut screen = Screen::new(options.host.clone());
    #[cfg(not(windows))]
    let mut screen = Screen;
    let mut session = client::connect(options).await?;
    let mut window = Window::new(
        "BreezeRDP",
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
    crate::fullscreen::place(
        &mut window,
        (session.image.width().into(), session.image.height().into()),
    );
    let mut input = Input::new(&mut window);
    let mut attempts = 0u32;
    loop {
        let resumed = attempts > 0;
        let shown = show(
            &mut window,
            &mut input,
            &mut screen,
            &mut session,
            profile,
            fixed_size,
            resumed,
        );
        let failure = match shown.await {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let lost_udp = template.udp && lost_udp(&session, &failure);
        let again = lost_udp || reconnect && interrupted(&failure);
        if !window.is_open() || !again || attempts >= 3 {
            return Err(failure);
        }
        // A line that loses UDP once gets TCP alone from here on.
        template.udp &= !lost_udp;
        drop(session);
        // The title bar shows how it goes, and the keyboard is free.
        #[cfg(windows)]
        let was_full = screen.leave(&window);
        loop {
            attempts += 1;
            window.set_title(&format!("BreezeRDP    Reconnecting {attempts}/3"));
            eprintln!("Reconnecting {attempts}/3");
            let next = async {
                tokio::time::sleep(Duration::from_secs(1 << attempts)).await;
                let mut target = template.clone();
                target.password = secret.to_string();
                client::connect(target).await
            };
            let mut next = Box::pin(next);
            let result = loop {
                tokio::select! {
                    r=&mut next=>break r,
                    _=tokio::time::sleep(Duration::from_millis(32))=>{
                        window.update_with_buffer(&[0x102436; 64],8,8)?;
                        if !window.is_open() {return Ok(());}
                    }
                }
            };
            match result {
                Ok(new_session) => {
                    window.set_title("BreezeRDP");
                    session = new_session;
                    #[cfg(windows)]
                    if was_full {
                        screen.enter(&window);
                    }
                    break;
                }
                // Retry a failed socket open only. A peer that rejects TLS
                // or authentication must never be given a second attempt.
                Err(e) if attempts < 3 && e.is::<client::SocketOpen>() => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

async fn show(
    window: &mut Window,
    input: &mut Input,
    #[cfg_attr(not(windows), allow(unused_variables))] screen: &mut Screen,
    session: &mut Session,
    profile: Profile,
    fixed_size: bool,
    resumed: bool,
) -> Result<()> {
    let (mut w, mut h) = (
        session.image.width() as usize,
        session.image.height() as usize,
    );
    eprintln!("Desktop ready");
    let mut pixels = Vec::new();
    let mut canvas = (0usize, 0usize);
    let mut tick = tokio::time::interval(Duration::from_millis(12));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = Damage::default();
    let mut last_window = window.get_size();
    let mut pending = resumed.then(Instant::now);
    let mut last_request = (w as u32, h as u32);
    let mut focused = false;
    let mut told = None;
    while window.is_open() {
        tokio::select! {
            outputs=session.read()=>{
                let outputs=outputs?;
                for output in &outputs {
                    match output {
                        ActiveStageOutput::GraphicsUpdate(r)=>dirty.add(r),
                        ActiveStageOutput::DeactivateAll=>dirty.full(),
                        _=>{}
                    }
                }
                session.outputs(outputs).await?;
            }
            _=tick.tick()=>{
                let size=(session.image.width() as usize,session.image.height() as usize);
                let (ww,wh)=window.get_size();
                let target=(ww.max(1),wh.max(1));
                if size!=(w,h) || target!=canvas {
                    (w,h)=size;
                    canvas=target;
                    anyhow::ensure!(canvas.0.saturating_mul(canvas.1)<=33_554_432,"Viewer window exceeds 32 megapixels");
                    pixels.clear();
                    pixels.resize(canvas.0*canvas.1,0);
                    dirty.full();
                    dirty.smooth=!viewport(canvas,(w,h)).2.is_multiple_of(w);
                }
                #[cfg(windows)]
                if screen.lift(&mut pixels,canvas) {
                    dirty.full();
                }
                dirty.render(session.image.data(),&mut pixels,(w,h),canvas);
                #[cfg(windows)]
                screen.paint(&mut pixels,canvas);
                window.update_with_buffer(&pixels,canvas.0,canvas.1)?;
                if !fixed_size && window.get_size()!=last_window {
                    last_window=window.get_size();
                    pending=Some(Instant::now());
                }
                if let Some(since) = pending && since.elapsed() >= Duration::from_millis(300) {
                    if let Some(size) = requested_size(last_window,profile) && size!=last_request && since.elapsed()<Duration::from_secs(5) {
                        if session.resize(size.0,size.1).await? {
                            last_request=size;
                            pending=None;
                        }
                    } else { pending=None; }
                }
                if let Some(notice)=session.clipboard().await? {
                    window.set_title(&format!("BreezeRDP    {notice}"));
                    told=Some(Instant::now());
                    #[cfg(windows)]
                    screen.tell(notice);
                }
                if told.is_some_and(|at| at.elapsed()>Duration::from_secs(8)) {
                    window.set_title("BreezeRDP");
                    told=None;
                }
                #[cfg_attr(not(windows),allow(unused_mut))]
                let mut events=input.events(window);
                #[cfg(windows)]
                let active=crate::native::focused();
                #[cfg(not(windows))]
                let active=window.is_active();
                #[cfg(windows)]
                let changed=screen.step(window,&mut events,active);
                #[cfg(not(windows))]
                let changed=false;
                if active {
                    #[cfg(windows)]
                    if !focused {
                        let (scroll,num,caps)=crate::native::locks();
                        session.locks(scroll,num,caps).await?;
                    }
                    session.send(Some(input.translate(events,window.get_size(),(w,h)))).await?;
                    focused=true;
                } else if focused {
                    session.send(None).await?;
                    focused=false;
                }
                if changed {
                    session.send(None).await?;
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), session.close()).await;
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
fn redraw_changed_rows_and_clip_bounds() {
    let mut d = Damage::default();
    let mut dst = [0; 12];
    let src = [0x25; 48];
    d.add(&InclusiveRectangle {
        left: 2,
        top: 1,
        right: 2,
        bottom: 1,
    });
    d.add(&InclusiveRectangle {
        left: 3,
        top: 2,
        right: u16::MAX,
        bottom: u16::MAX,
    });
    d.render(&src, &mut dst, (4, 3), (4, 3));
    assert_eq!(
        dst,
        [
            0, 0, 0, 0, 0, 0, 0x252525, 0x252525, 0, 0, 0x252525, 0x252525
        ]
    );
    d.render(&[0; 48], &mut dst, (4, 3), (4, 3));
    assert_eq!(dst[11], 0x252525);
}

#[test]
fn smooth_scaling_has_no_seams() {
    let (size, window) = ((40, 30), (60, 45));
    let mut src = vec![0u8; size.0 * size.1 * 4];
    let mut d = Damage {
        smooth: true,
        ..Default::default()
    };
    let mut dst = vec![0; window.0 * window.1];
    d.full();
    d.render(&src, &mut dst, size, window);
    // Change a part, and draw only that. It must equal a complete picture.
    for y in 10..=19 {
        for x in 10..=14 {
            src[(y * size.0 + x) * 4..][..3].copy_from_slice(&[(x * 16) as u8, 200, (y * 9) as u8]);
        }
    }
    d.add(&InclusiveRectangle {
        left: 10,
        top: 10,
        right: 14,
        bottom: 19,
    });
    d.render(&src, &mut dst, size, window);
    let mut whole = vec![0; window.0 * window.1];
    d.full();
    d.render(&src, &mut whole, size, window);
    assert!(dst == whole);
    assert_eq!(mix(0x102030, 0x102030, 77), 0x102030);
    assert_eq!(mix(0, 0xffffff, 128), 0x7f7f7f);
    assert_eq!(between(0, 60, 40), (0, 1, 0));
    assert_eq!(between(59, 60, 40).1, 39);
}

#[test]
fn every_mapped_click_hits_the_displayed_pixel() {
    let mut d = Damage::default();
    let mut src = vec![0u8; 13 * 7 * 4];
    for (i, p) in src.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        p[2] = (i + 1) as u8;
    }
    for window in [(53, 15), (9, 17), (13, 7), (7, 4), (24, 17)] {
        let mut dst = vec![0; window.0 * window.1];
        d.full();
        d.render(&src, &mut dst, (13, 7), window);
        for y in 0..window.1 {
            for x in 0..window.0 {
                let v = pointer((x as f32, y as f32), window, (13, 7))
                    .map(|p| u32::from(p.y) * 13 + u32::from(p.x) + 1)
                    .unwrap_or(0);
                assert_eq!(dst[y * window.0 + x], v);
            }
        }
    }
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
