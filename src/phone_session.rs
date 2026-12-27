//! A desktop session driven from outside: commands go in, events and changed
//! pixels come out. The Android app and `examples/drive.rs` use this.
use crate::{
    client::{self, Cursor, Options, Session, interrupted, lost_udp},
    meter,
    phone::{News, Phone},
    trust::{self, Question, Store},
    udp,
};
use anyhow::{Result, anyhow};
use ironrdp_input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_session::{ActiveStageOutput, image::DecodedImage};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering::Relaxed, mpsc},
    time::Duration,
};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{Instant, sleep, sleep_until},
};
use zeroize::Zeroizing;

/// Look at a computer without signing in. A question means: ask the person,
/// and call [`accept`] only after a yes.
pub fn probe(host: &str, port: u16, trusted: &Path) -> Result<Option<Question>> {
    let seen = runtime()?.block_on(client::probe(host, port))?;
    let store = Store::load(trusted.into())?;
    Ok(store.question(&trust::address(host, port), &seen))
}

pub fn accept(question: &Question, trusted: &Path) -> Result<()> {
    Store::load(trusted.into())?.accept(question)
}

/// Whether this computer was trusted before, so that [`probe`] can be left out.
/// No network.
pub fn known(host: &str, port: u16, trusted: &Path) -> bool {
    let list = Store::load(trusted.into());
    list.is_ok_and(|list| list.get(&trust::address(host, port)).is_some())
}

/// Copy `area` (left, top, right, bottom) of the desktop into a tile of RGBA
/// pixels whose top left corner is the desktop's `at`. Clamped to both; false:
/// nothing to copy.
fn copy_into(
    frame: &Frame,
    tile: &mut [u8],
    (width, height, stride): (usize, usize, usize),
    at: (i32, i32),
    area: [i32; 4],
) -> bool {
    let (x, y) = (i64::from(at.0), i64::from(at.1));
    let [l, t, r, b] = area.map(i64::from);
    let left = l.max(x).max(0);
    let top = t.max(y).max(0);
    let right = r.min(x + width as i64).min(frame.width as i64);
    let bottom = b.min(y + height as i64).min(frame.height as i64);
    if left >= right || top >= bottom || stride < width * 4 || tile.len() < stride * height {
        return false;
    }
    let length = (right - left) as usize * 4;
    for row in top..bottom {
        let from = (row as usize * frame.width + left as usize) * 4;
        let to = (row - y) as usize * stride + (left - x) as usize * 4;
        tile[to..to + length].copy_from_slice(&frame.pixels[from..from + length]);
    }
    true
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Signed in, or the desktop has another size.
    Size(u16, u16),
    /// There are changed pixels to take.
    Changed,
    /// The line dropped: attempt 1 to 3.
    Reconnecting(u32),
    /// The pointer looks different: [`Desktop::cursor`].
    Cursor,
    /// The computer copied text: [`Desktop::take_clipboard`].
    Clipboard,
    /// Files: a new list, progress or the end of a save.
    Files(News),
    /// The end. Empty when this side asked for it.
    Closed(String),
    /// The end, because the computer's certificate is not the trusted one.
    Untrusted,
}

#[derive(Clone, Debug)]
pub enum Input {
    Move(u16, u16),
    /// 0 left, 1 middle, 2 right.
    Button(u8, bool),
    /// Vertical or horizontal, 120 units to a wheel step.
    Wheel(bool, i16),
    /// Scancode, 0xE0.. for the extended ones.
    Key(u16, bool),
    /// Typed text. `keys` sends Latin characters as key presses, which
    /// shortcuts need.
    Text(String, bool),
    ReleaseAll,
}

enum Command {
    Input(Input),
    Resize(u32, u32, u32),
    /// The phone changed networks: the old socket is dead.
    Reconnect,
    /// Whether somebody looks.
    Visible(bool),
    Close,
}

/// The picture, RGBA with opaque alpha, and what changed since it was taken.
#[derive(Default)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    /// Left, top, right and bottom, the last two not included.
    pub dirty: Option<[usize; 4]>,
}

impl Frame {
    pub fn copy(
        &self,
        tile: &mut [u8],
        size: (usize, usize, usize),
        at: (i32, i32),
        area: [i32; 4],
    ) -> bool {
        copy_into(self, tile, size, at, area)
    }

    /// Copy a changed part. True when nothing was waiting to be taken.
    fn update(&mut self, source: &[u8], size: (usize, usize), part: Option<[usize; 4]>) -> bool {
        let resized = size != (self.width, self.height);
        if resized {
            (self.width, self.height) = size;
            self.pixels = vec![0; size.0 * size.1 * 4];
        }
        let whole = [0, 0, size.0, size.1];
        let [l, t, r, b] = if resized {
            whole
        } else {
            part.unwrap_or(whole)
        };
        let (r, b) = (r.min(size.0), b.min(size.1));
        if l >= r || t >= b {
            return false;
        }
        for y in t..b {
            let row = (y * size.0 + l) * 4..(y * size.0 + r) * 4;
            let out = &mut self.pixels[row.clone()];
            out.copy_from_slice(&source[row]);
            out.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        // After a new size everything is copied anyway: nothing waits, so that
        // the next change is told again.
        if resized {
            self.dirty = None;
            return false;
        }
        let idle = self.dirty.is_none();
        let [ol, ot, or, ob] = match self.dirty {
            Some(old) => old,
            None => [l, t, r, b],
        };
        self.dirty = Some([ol.min(l), ot.min(t), or.max(r), ob.max(b)]);
        idle
    }
}

pub struct Desktop {
    commands: UnboundedSender<Command>,
    events: Mutex<mpsc::Receiver<Event>>,
    frame: Arc<Mutex<Frame>>,
    line: Arc<Mutex<Option<Line>>>,
    cursor: Arc<Mutex<Cursor>>,
    phone: Phone,
}

/// How the line is, for the person to see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    /// In milliseconds.
    pub round_trip: Option<u32>,
    pub received_kbits: u32,
    pub udp: bool,
    /// 0 none, 1 H.264, 2 HEVC, 3 AV1.
    pub video: u8,
}

impl Desktop {
    /// Returns at once. The password leaves only under a certificate that the
    /// list in `trusted` or the system accepts.
    /// What the computer's pictures left behind and where UDP failed are kept
    /// beside that list.
    pub fn open(mut options: Options, trusted: PathBuf) -> Self {
        options.pictures_in = trusted.parent().map(|folder| folder.join("pictures"));
        options.pictures = options.pictures_in.is_some();
        let (commands, inbox) = unbounded_channel();
        let (outbox, events) = mpsc::channel();
        let frame = Arc::new(Mutex::new(Frame::default()));
        let shared = frame.clone();
        let line = Arc::new(Mutex::new(None));
        let figures = line.clone();
        let cursor = Arc::new(Mutex::new(Cursor::Arrow));
        let look = cursor.clone();
        let phone = Phone::default();
        let clipboard = phone.clone();
        std::thread::spawn(move || {
            clipboard.attach();
            let worker = Worker {
                events: outbox.clone(),
                frame: shared,
                line: figures,
                cursor: look,
                measured: (Instant::now(), 0),
                size: None,
                keys_only: false,
                hidden: false,
                phone: clipboard,
                told: false,
            };
            let end = runtime().and_then(|rt| rt.block_on(worker.run(options, trusted, inbox)));
            let last = match end {
                Ok(()) => Event::Closed(String::new()),
                Err(e) if e.is::<client::Untrusted>() => Event::Untrusted,
                Err(e) => Event::Closed(e.to_string()),
            };
            let _ = outbox.send(last);
        });
        Self {
            commands,
            events: Mutex::new(events),
            frame,
            line,
            cursor,
            phone,
        }
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor.lock().unwrap().clone()
    }

    /// The text this side's clipboard holds now.
    pub fn set_clipboard(&self, text: String) {
        self.phone.set(text);
    }

    pub fn take_clipboard(&self) -> Option<String> {
        self.phone.take()
    }

    pub fn send_files(&self, files: Vec<(String, File)>) -> bool {
        self.phone.send_files(files)
    }

    pub fn remote_files(&self) -> Vec<(String, Option<u64>)> {
        self.phone.remote_files()
    }

    pub fn save_file(&self, index: usize, out: File) -> bool {
        self.phone.save(index, out)
    }

    pub fn stop_saving(&self) {
        self.phone.stop_saving();
    }

    /// Waits up to `wait` for the next event.
    pub fn event(&self, wait: Duration) -> Option<Event> {
        match self.events.lock().unwrap().recv_timeout(wait) {
            Ok(event) => Some(event),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Some(Event::Closed("The session stopped unexpectedly.".into()))
            }
        }
    }

    pub fn frame<T>(&self, take: impl FnOnce(&mut Frame) -> T) -> T {
        take(&mut self.frame.lock().unwrap())
    }

    /// None until the desktop is there.
    pub fn line(&self) -> Option<Line> {
        *self.line.lock().unwrap()
    }

    pub fn input(&self, input: Input) {
        let _ = self.commands.send(Command::Input(input));
    }

    /// Ask for a desktop of this size, enlarged by `scale` percent.
    pub fn resize(&self, width: u32, height: u32, scale: u32) {
        let _ = self.commands.send(Command::Resize(width, height, scale));
    }

    /// Whether the desktop is on a screen somebody sees.
    pub fn visible(&self, yes: bool) {
        let _ = self.commands.send(Command::Visible(yes));
    }

    pub fn reconnect(&self) {
        let _ = self.commands.send(Command::Reconnect);
    }

    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.close();
    }
}

enum End {
    Asked,
    Retry,
}

struct Worker {
    events: mpsc::Sender<Event>,
    frame: Arc<Mutex<Frame>>,
    line: Arc<Mutex<Option<Line>>>,
    cursor: Arc<Mutex<Cursor>>,
    /// When the received bytes were last counted, and how many.
    measured: (Instant, u64),
    /// The size wanted, kept for a new connection.
    size: Option<(u32, u32, u32)>,
    /// xrdp before 0.10.2 drops Unicode input. It is also the server without NLA.
    keys_only: bool,
    /// Nobody looks: the computer is told to send no pictures.
    hidden: bool,
    phone: Phone,
    /// The front end was told about text that waits for it.
    told: bool,
}

impl Worker {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    async fn run(
        mut self,
        mut template: Options,
        trusted: PathBuf,
        mut inbox: UnboundedReceiver<Command>,
    ) -> Result<()> {
        let secret = Zeroizing::new(std::mem::take(&mut template.password));
        let address = trust::address(&template.host, template.port);
        let mut attempts = 0u32;
        // As the viewer remembers where UDP failed. A network change tries it
        // again all the same.
        let udp = template.udp;
        let tcp_only = trusted.with_file_name(udp::LIST);
        template.udp &= !udp::avoided_at(&tcp_only, &address);
        let mut lost: Option<anyhow::Error> = None;
        loop {
            let mut target = template.clone();
            target.password = secret.to_string();
            let (wait, events, list) = (attempts, self.events.clone(), trusted.clone());
            // Owns what it uses: commands change the worker while it runs.
            let next = async move {
                if wait > 0 {
                    let _ = events.send(Event::Reconnecting(wait));
                    sleep(Duration::from_secs(1 << wait)).await;
                }
                client::connect_with(target, Store::load(list)).await
            };
            tokio::pin!(next);
            let connected = loop {
                tokio::select! {
                    result = &mut next => break result,
                    command = inbox.recv() => match command {
                        None | Some(Command::Close) => return Ok(()),
                        Some(Command::Resize(w, h, s)) => self.size = Some((w, h, s)),
                        // Another network may carry UDP again, and its change
                        // may be all that ended the session.
                        Some(Command::Reconnect) => {
                            template.udp = udp;
                            lost = None;
                        }
                        Some(Command::Visible(yes)) => self.hidden = !yes,
                        _ => {}
                    }
                }
            };
            let mut session = match connected {
                Ok(session) => session,
                // As in the viewer: only a socket that did not open is retried.
                Err(e) if attempts > 0 && attempts < 3 && e.is::<client::SocketOpen>() => {
                    attempts += 1;
                    // The whole line was gone: that says nothing about UDP.
                    lost = None;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(why) = lost.take()
                && let Err(e) = udp::avoid_at(&tcp_only, &address, &why)
            {
                eprintln!("{e:#}");
            }
            meter::VIDEO.store(0, Relaxed);
            self.measured = (Instant::now(), meter::RECEIVED.load(Relaxed));
            self.measure(&session);
            let known = Store::load(trusted.clone())?.get(&address);
            self.keys_only = known.is_some_and(|k| !k.nla);
            let began = Instant::now();
            let end = self.show(&mut session, &mut inbox).await;
            *self.line.lock().unwrap() = None;
            if matches!(end, Ok(End::Asked)) {
                let _ = tokio::time::timeout(Duration::from_secs(2), session.close()).await;
            }
            // However it ended: the next sign-in need not get it all again.
            session.keep_pictures().await;
            match end {
                Ok(End::Asked) => return Ok(()),
                Ok(End::Retry) => {
                    attempts = 1;
                    template.udp = udp;
                }
                Err(e) => {
                    // Three tries for one loss: a phone loses its line many
                    // times in a long session.
                    if began.elapsed() > Duration::from_secs(60) {
                        attempts = 0;
                    }
                    let lost_udp = template.udp && lost_udp(session.over_udp(), &e);
                    if !(lost_udp || interrupted(&e)) || attempts >= 3 {
                        return Err(e);
                    }
                    // A line that loses UDP once gets TCP alone from here on.
                    template.udp &= !lost_udp;
                    attempts += 1;
                    // The computer may notice first, and then it only hangs up:
                    // that counts as a silence, for an hour.
                    if e.is::<udp::Lost>() {
                        lost = Some(e);
                    } else if lost_udp {
                        lost = Some(udp::Lost(udp::SILENT.into()).into());
                    }
                }
            }
        }
    }

    /// The figures of the line, the rate over at least a second.
    fn measure(&mut self, session: &Session) {
        let (since, before) = self.measured;
        let passed = since.elapsed().as_millis() as u64;
        let mut line = self.line.lock().unwrap();
        if line.is_some() && passed < 1000 {
            return;
        }
        let now = meter::RECEIVED.load(Relaxed);
        *line = Some(Line {
            round_trip: session.round_trip(),
            // Bits per millisecond are kbit/s.
            received_kbits: ((now - before) * 8 / passed.max(1000)) as u32,
            udp: session.over_udp(),
            video: meter::VIDEO.load(Relaxed),
        });
        self.measured = (Instant::now(), now);
    }

    fn point(&self, cursor: Cursor) {
        *self.cursor.lock().unwrap() = cursor;
        self.send(Event::Cursor);
    }

    fn paint(&self, image: &DecodedImage, part: Option<&InclusiveRectangle>) {
        let size = (usize::from(image.width()), usize::from(image.height()));
        let part = part.map(|r| {
            let [l, t, r, b] = [r.left, r.top, r.right, r.bottom].map(usize::from);
            [l, t, r + 1, b + 1]
        });
        let mut frame = self.frame.lock().unwrap();
        let resized = size != (frame.width, frame.height);
        let fresh = frame.update(image.data(), size, part);
        drop(frame);
        if resized {
            self.send(Event::Size(image.width(), image.height()));
        } else if fresh {
            self.send(Event::Changed);
        }
    }

    async fn show(
        &mut self,
        session: &mut Session,
        inbox: &mut UnboundedReceiver<Command>,
    ) -> Result<End> {
        self.paint(&session.image, None);
        // A new sign-in begins with the arrow.
        self.point(session.cursor().unwrap_or_default());
        if self.hidden {
            session.show_picture(false).await?;
        }
        // The server offers resizing a moment after sign-in, or never.
        let mut retry = self.size.map(|_| (Instant::now(), 0));
        // The clipboard channel, the watch over UDP and the line's figures go by
        // the clock: soon after something happened, seldom while nothing does, to
        // let the phone sleep.
        const SOON: Duration = Duration::from_millis(20);
        const IDLE: Duration = Duration::from_millis(250);
        let mut tick = Instant::now();
        loop {
            let due = retry.map_or_else(Instant::now, |(at, _)| at);
            tokio::select! {
                outputs = session.read() => {
                    tick = tick.min(Instant::now() + SOON);
                    let outputs = outputs?;
                    let changed: Vec<_> = outputs
                        .iter()
                        .filter_map(|o| match o {
                            ActiveStageOutput::GraphicsUpdate(r) => Some(r.clone()),
                            _ => None,
                        })
                        .collect();
                    let again = outputs.iter().any(|o| matches!(o, ActiveStageOutput::DeactivateAll));
                    session.outputs(outputs).await?;
                    if let Some(cursor) = session.cursor() {
                        self.point(cursor);
                    }
                    for part in &changed {
                        self.paint(&session.image, Some(part));
                    }
                    if again {
                        if self.hidden {
                            session.show_picture(false).await?;
                        }
                        self.paint(&session.image, None);
                    }
                }
                command = inbox.recv() => match command {
                    None | Some(Command::Close) => return Ok(End::Asked),
                    Some(Command::Reconnect) => return Ok(End::Retry),
                    Some(Command::Visible(yes)) => {
                        if self.hidden == yes {
                            self.hidden = !yes;
                            session.show_picture(yes).await?;
                        }
                    }
                    Some(Command::Resize(w, h, s)) => {
                        self.size = Some((w, h, s));
                        retry = Some((Instant::now(), 0));
                    }
                    Some(Command::Input(input)) => {
                        tick = tick.min(Instant::now() + SOON);
                        let release = matches!(input, Input::ReleaseAll);
                        if release {
                            session.send(None).await?;
                        } else {
                            // A fast-path message holds at most 255 events.
                            for part in operations(input, self.keys_only).chunks(60) {
                                session.send(Some(part.to_vec())).await?;
                            }
                        }
                    }
                },
                _ = sleep_until(tick) => {
                    // A write into a dead line would hold up everything, the
                    // reconnect command included.
                    let served = async {
                        // Fails when UDP went silent: then TCP alone.
                        // No pictures come while hidden: silence says nothing.
                        if !self.hidden {
                            session.watch().await?;
                        }
                        session.clipboard().await
                    };
                    tokio::time::timeout(Duration::from_secs(20), served)
                        .await
                        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
                    self.measure(session);
                    if self.phone.arrived() && !self.told {
                        self.send(Event::Clipboard);
                    }
                    self.told = self.phone.arrived();
                    for news in self.phone.news() {
                        self.send(Event::Files(news));
                    }
                    // Files cross in small parts: no long pause while some are under way.
                    if session.clipboard_waits() || self.phone.saving() {
                        tick = Instant::now() + Duration::from_millis(2);
                    } else {
                        tick = Instant::now() + IDLE;
                    }
                }
                _ = sleep_until(due), if retry.is_some() => {
                    let (w, h, s) = self.size.ok_or_else(|| anyhow!("No size"))?;
                    let (_, tries) = retry.take().unwrap_or((due, 0));
                    let done = session.resize_scaled(w, h, s.clamp(100, 200)).await?;
                    if !done && tries < 20 {
                        retry = Some((Instant::now() + Duration::from_millis(500), tries + 1));
                    }
                }
            }
        }
    }
}

// The key of a character on a US keyboard, and whether it needs Shift.
fn us_key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 4] = [
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
        (0x1e, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2b, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    if c == ' ' {
        return Some((0x39, false));
    }
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let at = |row: &str| row.chars().position(|x| x == c).map(|i| first + i as u16);
        at(plain)
            .map(|code| (code, false))
            .or_else(|| at(shifted).map(|code| (code, true)))
    })
}

fn operations(input: Input, keys_only: bool) -> Vec<Operation> {
    let button = |b| match b {
        1 => MouseButton::Middle,
        2 => MouseButton::Right,
        _ => MouseButton::Left,
    };
    let key = |code, down| {
        let code = Scancode::from_u16(code);
        if down {
            Operation::KeyPressed(code)
        } else {
            Operation::KeyReleased(code)
        }
    };
    match input {
        Input::Move(x, y) => vec![Operation::MouseMove(MousePosition { x, y })],
        Input::Button(b, true) => vec![Operation::MouseButtonPressed(button(b))],
        Input::Button(b, false) => vec![Operation::MouseButtonReleased(button(b))],
        Input::Wheel(is_vertical, rotation_units) => {
            vec![Operation::WheelRotations(WheelRotations {
                is_vertical,
                rotation_units,
            })]
        }
        Input::Key(code, down) => vec![key(code, down)],
        Input::Text(text, keys) => {
            let mut list = Vec::new();
            for c in text.chars() {
                // Shift is already down or not, as the key row left it: only a
                // shifted character brings its own.
                match us_key(c).filter(|_| keys || keys_only) {
                    Some((code, shift)) => {
                        list.extend(shift.then(|| key(0x2a, true)));
                        list.extend([key(code, true), key(code, false)]);
                        list.extend(shift.then(|| key(0x2a, false)));
                    }
                    None => list.extend([
                        Operation::UnicodeKeyPressed(c),
                        Operation::UnicodeKeyReleased(c),
                    ]),
                }
            }
            list
        }
        Input::ReleaseAll => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_keys_or_unicode() {
        let keys = |t: &str, keys| operations(Input::Text(t.into(), keys), false).len();
        assert_eq!(keys("aم", false), 4);
        assert_eq!(keys("A", true), 4); // shift, A, release, shift
        assert_eq!(keys("م", true), 2);
        assert_eq!(us_key('q'), Some((0x10, false)));
        assert_eq!(us_key('?'), Some((0x35, true)));
        assert_eq!(us_key('é'), None);
    }

    #[test]
    fn changed_parts_add_up_and_are_taken_once() {
        let mut frame = Frame::default();
        let source = [7u8; 4 * 3 * 4];
        // A new size: all of it is copied without asking what changed.
        assert!(!frame.update(&source, (4, 3), Some([1, 1, 2, 2])));
        assert_eq!(&frame.pixels[..4], &[7, 7, 7, 255]);
        assert_eq!(frame.dirty.take(), None);
        assert!(frame.update(&source, (4, 3), Some([1, 1, 2, 2])));
        assert!(!frame.update(&source, (4, 3), Some([3, 2, 9, 9])));
        assert_eq!(frame.dirty.take(), Some([1, 1, 4, 3]));
        assert_eq!(frame.dirty.take(), None);
        assert!(frame.update(&source, (4, 3), Some([0, 0, 1, 1])));
        assert_eq!(frame.dirty, Some([0, 0, 1, 1]));
        // A new size drops what waited.
        assert!(!frame.update(&source, (3, 4), None));
        assert_eq!(frame.dirty, None);
    }

    #[test]
    fn a_copy_stays_inside_the_tile_and_the_desktop() {
        // A 4x3 desktop whose pixels tell their place.
        let pixels = (0..12).flat_map(|i| [i; 4]).collect();
        let frame = Frame {
            width: 4,
            height: 3,
            pixels,
            dirty: None,
        };
        // A 2x2 tile with a longer row, at (2, 2): one desktop row is left.
        let mut tile = [99u8; 12 * 2];
        let all = [i32::MIN, i32::MIN, i32::MAX, i32::MAX];
        assert!(frame.copy(&mut tile, (2, 2, 12), (2, 2), all));
        assert_eq!(tile[..12], [10, 10, 10, 10, 11, 11, 11, 11, 99, 99, 99, 99]);
        assert_eq!(tile[12..], [99; 12]);
        // A corner before the desktop.
        let mut tile = [99u8; 16];
        assert!(frame.copy(&mut tile, (2, 2, 8), (-1, -1), all));
        assert_eq!(
            tile,
            [99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 0, 0, 0, 0]
        );
        // Nothing: beside it, empty, far off, a tile that is too short.
        for (at, area) in [
            ((4, 0), all),
            ((0, 0), [2, 1, 2, 3]),
            ((0, 0), [3, 3, 1, 1]),
            ((i32::MAX, i32::MIN), all),
        ] {
            assert!(
                !frame.copy(&mut tile, (2, 2, 8), at, area),
                "{at:?} {area:?}"
            );
        }
        assert!(!frame.copy(&mut tile[..15], (2, 2, 8), (0, 0), all));
    }

    /// A wait for something the session on its own thread has to do.
    fn wait(desktop: &Desktop, what: &str, done: impl Fn(Option<&Event>) -> bool) -> Result<()> {
        let started = std::time::Instant::now();
        loop {
            let event = desktop.event(Duration::from_millis(100));
            anyhow::ensure!(
                !matches!(event, Some(Event::Closed(_) | Event::Untrusted)),
                "{what}: {event:?}"
            );
            if done(event.as_ref()) {
                return Ok(());
            }
            anyhow::ensure!(started.elapsed() < Duration::from_secs(40), "no {what}");
        }
    }

    // The person does nothing: the session signs in again by itself, on TCP.
    #[tokio::test]
    async fn udp_that_dies_under_the_phone_gives_way_to_tcp() -> Result<()> {
        use crate::{auth, gfx_tests};
        use std::sync::atomic::AtomicBool;
        let own = auth::identity()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let door = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let options = gfx_tests::options(door.local_addr()?.port(), &own, true);
        let cut = Arc::new(AtomicBool::new(false));
        let passing = tokio::spawn(gfx_tests::relay(door, at, cut.clone()));
        let screen = gfx_tests::Desktop::default();
        let mut server = gfx_tests::server(at, at, &screen, &own, None, None);
        let serve = async {
            loop {
                let (tcp, _) = listener.accept().await?;
                // The first one ends with an error.
                let _ = server.run_connection(tcp).await;
            }
        };
        let folder = std::env::temp_dir().join(format!("breezerdp-phone-{}", at.port()));
        let trusted = folder.join("trusted.txt");
        let view = tokio::task::spawn_blocking(move || -> Result<()> {
            let desktop = Desktop::open(options.clone(), trusted.clone());
            let udp = |wanted| desktop.line().is_some_and(|line| line.udp == wanted);
            wait(&desktop, "UDP", |_| udp(true))?;
            cut.store(true, Relaxed);
            wait(&desktop, "new sign-in", |e| {
                e == Some(&Event::Reconnecting(1))
            })?;
            wait(&desktop, "desktop on TCP", |_| udp(false))?;
            let list = trusted.with_file_name(crate::udp::LIST);
            let address = trust::address("127.0.0.1", options.port);
            anyhow::ensure!(crate::udp::avoided_at(&list, &address), "not remembered");
            drop(desktop);
            // The line is fine again, the next session starts on TCP all the same.
            cut.store(false, Relaxed);
            let desktop = Desktop::open(options, trusted);
            wait(&desktop, "second desktop", |_| desktop.line().is_some())?;
            let until = std::time::Instant::now() + Duration::from_secs(3);
            while std::time::Instant::now() < until {
                anyhow::ensure!(
                    !desktop.line().is_some_and(|line| line.udp),
                    "UDP was tried"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        });
        let result = tokio::select! {
            result = view => result?,
            result = Box::pin(serve) => {
                let result: Result<()> = result;
                result.and(Err(anyhow!("The server ended first")))
            }
        };
        passing.abort();
        let _ = std::fs::remove_dir_all(folder);
        result
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn the_pointer_looks_as_on_the_computer() -> Result<()> {
        use crate::{auth, gfx_tests, pointers};
        let own = auth::identity()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let options = gfx_tests::options(at.port(), &own, false);
        let screen = gfx_tests::Desktop::default();
        // Half red, half see-through green, the hot spot in the second row.
        let mut host = pointers::Pointers::new(8, 96);
        let shape = pointers::Cursor {
            width: 2,
            height: 2,
            hot: (0, 1),
            pixels: vec![0xffff0000, 0xffff0000, 0x80008000, 0],
        };
        let nothing = pointers::Cursor {
            pixels: vec![0; 4],
            ..shape.clone()
        };
        let looks = [
            ("shape", shape.clone()),
            ("no pointer", nothing),
            ("the kept shape", shape),
        ];
        let sent = screen.pointers.clone();
        let mut server = gfx_tests::server(at, at, &screen, &own, None, None);
        let folder = std::env::temp_dir().join(format!("breezerdp-cursor-{}", at.port()));
        let trusted = folder.join("trusted.txt");
        let view = tokio::task::spawn_blocking(move || -> Result<()> {
            let desktop = Desktop::open(options, trusted);
            for (what, look) in looks {
                let wanted = look.pixels[0] != 0;
                sent.lock().unwrap().push_back(host.show(look));
                wait(&desktop, what, |e| {
                    e == Some(&Event::Cursor)
                        && match desktop.cursor() {
                            Cursor::Shape(s) => {
                                wanted
                                    && (s.width, s.height, s.hotspot_x, s.hotspot_y) == (2, 2, 0, 1)
                                    && s.bitmap_data[..8] == [255, 0, 0, 255, 255, 0, 0, 255]
                                    && s.bitmap_data[8..12] == [0, 255, 0, 128]
                                    && s.bitmap_data[15] == 0
                            }
                            Cursor::Hidden => !wanted,
                            Cursor::Arrow => false,
                        }
                })?;
            }
            Ok(())
        });
        let serve = async {
            let (tcp, _) = listener.accept().await?;
            let _ = server.run_connection(tcp).await;
            std::future::pending::<Result<()>>().await
        };
        let result = tokio::select! {
            result = view => result?,
            result = Box::pin(serve) => result,
        };
        let _ = std::fs::remove_dir_all(folder);
        result
    }

    #[tokio::test]
    async fn another_certificate_ends_the_session_as_untrusted() -> Result<()> {
        use crate::{auth, gfx_tests};
        let own = auth::identity()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let folder = std::env::temp_dir().join(format!("breezerdp-other-{}", at.port()));
        std::fs::create_dir_all(&folder)?;
        let trusted = folder.join("trusted.txt");
        assert!(!known("127.0.0.1", at.port(), &trusted));
        std::fs::write(&trusted, format!("{at} {} nla\n", "0".repeat(64)))?;
        assert!(known("127.0.0.1", at.port(), &trusted));
        let mut options = gfx_tests::options(at.port(), &own, false);
        options.pin = None;
        let screen = gfx_tests::Desktop::default();
        let elsewhere = "127.0.0.1:0".parse()?;
        let mut server = gfx_tests::server(at, elsewhere, &screen, &own, None, None);
        let desktop = Desktop::open(options, trusted.clone());
        let view = tokio::task::spawn_blocking(move || desktop.event(Duration::from_secs(30)));
        let serve = async {
            let (tcp, _) = listener.accept().await?;
            let _ = server.run_connection(tcp).await;
            std::future::pending::<Result<()>>().await
        };
        let event = tokio::select! {
            event = view => event?,
            result = Box::pin(serve) => return result,
        };
        let _ = std::fs::remove_dir_all(folder);
        assert_eq!(event, Some(Event::Untrusted));
        Ok(())
    }
}
