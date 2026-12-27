//! A desktop session driven from outside: commands go in, events and changed
//! pixels come out. The Android app and `examples/drive.rs` use this.
use crate::{
    client::{self, Options, Session, interrupted, lost_udp},
    phone::{News, Phone},
    trust::{self, Question, Store},
};
use anyhow::{Result, anyhow};
use ironrdp_input::{MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_session::{ActiveStageOutput, image::DecodedImage};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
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
    /// The computer copied text: [`Desktop::take_clipboard`].
    Clipboard,
    /// Files: a new list, progress or the end of a save.
    Files(News),
    /// The end. Empty when this side asked for it.
    Closed(String),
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
        let idle = self.dirty.is_none();
        let [ol, ot, or, ob] = match self.dirty.filter(|_| !resized) {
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
    phone: Phone,
}

impl Desktop {
    /// Returns at once. The password leaves only under a certificate that the
    /// list in `trusted` or the system accepts.
    pub fn open(options: Options, trusted: PathBuf) -> Self {
        let (commands, inbox) = unbounded_channel();
        let (outbox, events) = mpsc::channel();
        let frame = Arc::new(Mutex::new(Frame::default()));
        let shared = frame.clone();
        let phone = Phone::default();
        let clipboard = phone.clone();
        std::thread::spawn(move || {
            clipboard.attach();
            let worker = Worker {
                events: outbox.clone(),
                frame: shared,
                size: None,
                keys_only: false,
                phone: clipboard,
                told: false,
            };
            let end = runtime().and_then(|rt| rt.block_on(worker.run(options, trusted, inbox)));
            let words = end.err().map_or(String::new(), |e| e.to_string());
            let _ = outbox.send(Event::Closed(words));
        });
        Self {
            commands,
            events: Mutex::new(events),
            frame,
            phone,
        }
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

    pub fn input(&self, input: Input) {
        let _ = self.commands.send(Command::Input(input));
    }

    /// Ask for a desktop of this size, enlarged by `scale` percent.
    pub fn resize(&self, width: u32, height: u32, scale: u32) {
        let _ = self.commands.send(Command::Resize(width, height, scale));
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
    /// The size wanted, kept for a new connection.
    size: Option<(u32, u32, u32)>,
    /// xrdp before 0.10.2 drops Unicode input. It is also the server without NLA.
    keys_only: bool,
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
        let udp = template.udp;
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
                        // Another network may carry UDP again.
                        Some(Command::Reconnect) => template.udp = udp,
                        _ => {}
                    }
                }
            };
            let mut session = match connected {
                Ok(session) => session,
                // As in the viewer: only a socket that did not open is retried.
                Err(e) if attempts > 0 && attempts < 3 && e.is::<client::SocketOpen>() => {
                    attempts += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let known = Store::load(trusted.clone())?.get(&address);
            self.keys_only = known.is_some_and(|k| !k.nla);
            let began = Instant::now();
            match self.show(&mut session, &mut inbox).await {
                Ok(End::Asked) => {
                    let _ = tokio::time::timeout(Duration::from_secs(2), session.close()).await;
                    return Ok(());
                }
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
                }
            }
        }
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
        }
        if fresh || resized {
            self.send(Event::Changed);
        }
    }

    async fn show(
        &mut self,
        session: &mut Session,
        inbox: &mut UnboundedReceiver<Command>,
    ) -> Result<End> {
        self.paint(&session.image, None);
        // The server offers resizing a moment after sign-in, or never.
        let mut retry = self.size.map(|_| (Instant::now(), 0));
        // The clipboard channel is served on the clock, in small parts.
        let mut clipboard = tokio::time::interval(Duration::from_millis(50));
        loop {
            let due = retry.map_or_else(Instant::now, |(at, _)| at);
            tokio::select! {
                outputs = session.read() => {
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
                    for part in &changed {
                        self.paint(&session.image, Some(part));
                    }
                    if again {
                        self.paint(&session.image, None);
                    }
                }
                command = inbox.recv() => match command {
                    None | Some(Command::Close) => return Ok(End::Asked),
                    Some(Command::Reconnect) => return Ok(End::Retry),
                    Some(Command::Resize(w, h, s)) => {
                        self.size = Some((w, h, s));
                        retry = Some((Instant::now(), 0));
                    }
                    Some(Command::Input(input)) => {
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
                _ = clipboard.tick() => {
                    // A write into a dead line would hold up everything, the
                    // reconnect command included.
                    tokio::time::timeout(Duration::from_secs(20), session.clipboard())
                        .await
                        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
                    if self.phone.arrived() && !self.told {
                        self.send(Event::Clipboard);
                    }
                    self.told = self.phone.arrived();
                    for news in self.phone.news() {
                        self.send(Event::Files(news));
                    }
                    // Files cross in small parts: no long pause while some are under way.
                    if session.clipboard_waits() || self.phone.saving() {
                        clipboard.reset_after(Duration::from_millis(2));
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
    fn changed_parts_add_up_until_taken() {
        let mut frame = Frame::default();
        let source = [7u8; 4 * 3 * 4];
        assert!(frame.update(&source, (4, 3), Some([1, 1, 2, 2])));
        assert_eq!(frame.dirty, Some([0, 0, 4, 3])); // first picture: all of it
        assert_eq!(&frame.pixels[..4], &[7, 7, 7, 255]);
        frame.dirty = None;
        assert!(frame.update(&source, (4, 3), Some([1, 1, 2, 2])));
        assert!(!frame.update(&source, (4, 3), Some([3, 2, 9, 9])));
        assert_eq!(frame.dirty, Some([1, 1, 4, 3]));
    }
}
