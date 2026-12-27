//! Copied text and files, both ways between the client and the display it sits
//! at. They travel when somebody pastes them, not when they are copied.
use crate::{
    files::{self, Outgoing},
    notice::Notice,
    pasted::{self, Fetch, Folders},
};
use anyhow::Result;
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
        FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest,
        FormatDataResponse, LockDataId, OwnedFormatDataResponse,
    },
};
use ironrdp_server::{CliprdrServerFactory, ServerEvent, ServerEventSender};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;
use x11rb::{
    CURRENT_TIME, NONE,
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        xfixes::{self, ConnectionExt as _},
        xproto::{self, Atom, ConnectionExt as _, Window},
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;
/// Longer texts are left out, in both directions.
const LONGEST: usize = 16 << 20;
/// How long a program or the client may take to hand over its text.
const PATIENCE: Duration = Duration::from_secs(5);
/// A program that wants the files this soon after they were copied is one that
/// keeps every copy, not somebody who pastes.
const HASTE: Duration = Duration::from_millis(300);
/// Programs stand still while they wait, and those with Qt 5 give up after 5
/// seconds whatever comes. So what takes longer needs a second paste.
const HOLD: Duration = Duration::from_secs(4);
/// From when on a window tells how far it is, and how often.
const TELL: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(500);
/// How long it says that the files are here, or why not.
const READY: Duration = Duration::from_secs(30);
const FAILED: Duration = Duration::from_secs(8);
const TOO_MANY: [&str; 2] = [
    "Too many files for the other computer",
    "It takes 1000 at once. Pack them into one file first.",
];

#[derive(Default)]
struct State {
    sender: Option<UnboundedSender<ServerEvent>>,
    ready: bool,
    /// The client has text to offer.
    offered: bool,
    /// That text, once somebody pasted it.
    text: Option<Vec<u8>>,
    desk: Option<Arc<Desk>>,
    /// Programs that wait for the client's text.
    pasting: Vec<xproto::SelectionRequestEvent>,
    /// Counts questions, so that a late alarm finds its own or none.
    asked: u64,
    /// The client waits for the text of a program.
    copying: bool,
    /// The client can take files.
    takes_files: bool,
    outgoing: Outgoing,
    /// The client has files to offer, since then, under this number.
    files: Option<(ClipboardFormatId, Instant)>,
    fetch: Fetching,
    /// Since then.
    began: Option<Instant>,
    /// Counts the fetches.
    turn: u64,
    /// Their addresses, once they are here.
    here: Option<Vec<String>>,
    folders: Folders,
    /// The last number for a question about files.
    stream: u32,
    /// Programs that wait for files.
    wanting: Vec<xproto::SelectionRequestEvent>,
    notice: Option<Notice>,
    /// What the window says after the fetch, and until when.
    word: Option<([&'static str; 2], Instant)>,
}

#[derive(Default)]
enum Fetching {
    #[default]
    No,
    /// Asked for the list.
    List,
    Files(Fetch),
}

/// The connection to one display.
struct Desk {
    conn: RustConnection,
    screen: usize,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    mime: Atom,
    incr: Atom,
    /// Property for what we are given.
    given: Atom,
    uris: Atom,
    /// The same for file managers that know only this one.
    gnome: Atom,
    /// Property for what we look at when something was copied.
    seen: Atom,
}

#[derive(Clone, Default)]
pub struct Clipboard(Arc<Mutex<State>>);

impl Clipboard {
    /// Belong to this display from now on, or to none.
    pub fn at(&self, display: Option<&str>) {
        let desk = display.and_then(|name| {
            Desk::open(name)
                .inspect_err(|e| eprintln!("No clipboard at {name}: {e:#}"))
                .ok()
        });
        let desk = desk.map(Arc::new);
        let mut state = self.0.lock().unwrap();
        state.stop("the client left the display");
        if let Some(old) = std::mem::replace(&mut state.desk, desk.clone()) {
            old.leave();
        }
        state.pasting.clear();
        state.outgoing = Outgoing::default();
        if std::mem::take(&mut state.copying) {
            state.answer(None);
        }
        let Some(desk) = desk else { return };
        if state.offered || state.files.is_some() {
            desk.own();
        } else if desk.owned().unwrap_or(false) {
            desk.look(desk.targets);
        }
        drop(state);
        let clipboard = self.clone();
        std::thread::spawn(move || {
            // Ends with the display, or when the client leaves it.
            let _ = clipboard.watch(&desk);
        });
    }

    /// The client is gone and its text with it.
    pub fn reset(&self) {
        self.at(None);
        let mut state = self.0.lock().unwrap();
        (state.ready, state.offered, state.text) = (false, false, None);
        (state.takes_files, state.files, state.here) = (false, None, None);
        state.folders = Folders::default();
    }

    /// Look after the fetch with this number until nothing is left to tell.
    fn attend(&self, turn: u64) {
        let clipboard = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(TICK);
                let mut state = clipboard.0.lock().unwrap();
                if state.turn != turn {
                    return;
                }
                let past = state.began.map_or(Duration::ZERO, |b| b.elapsed());
                let stalled = match &state.fetch {
                    Fetching::No => false,
                    Fetching::List => past > pasted::PATIENCE,
                    Fetching::Files(fetch) => fetch.stalled(),
                };
                if stalled {
                    state.fetched(Err(anyhow::anyhow!("the client stopped sending")));
                }
                if past > HOLD {
                    state.serve();
                }
                state.tell();
                if matches!(state.fetch, Fetching::No) && state.notice.is_none() {
                    return;
                }
            }
        });
    }

    /// Give up on the question with this number.
    fn alarm(&self, number: u64) {
        let clipboard = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(PATIENCE);
            let mut state = clipboard.0.lock().unwrap();
            if state.asked != number {
                return;
            }
            if std::mem::take(&mut state.copying) {
                state.answer(None);
            }
            state.paste(None);
        });
    }

    fn watch(&self, desk: &Arc<Desk>) -> Result<()> {
        // A long text comes in pieces.
        let mut pieces: Option<Vec<u8>> = None;
        loop {
            let event = desk.conn.wait_for_event()?;
            let mut state = self.0.lock().unwrap();
            if !state.desk.as_ref().is_some_and(|d| Arc::ptr_eq(d, desk)) {
                return Ok(());
            }
            match event {
                Event::XfixesSelectionNotify(e) if e.owner == desk.window => {}
                Event::XfixesSelectionNotify(e) => {
                    (state.offered, state.text) = (false, None);
                    (state.files, state.here) = (None, None);
                    if e.owner != NONE {
                        desk.look(desk.targets);
                    }
                }
                Event::SelectionRequest(e) => {
                    let file = [desk.uris, desk.gnome].contains(&e.target);
                    if e.target == desk.targets {
                        let mut all = vec![desk.targets];
                        if state.files.is_some() {
                            all.extend([desk.uris, desk.gnome]);
                        }
                        if state.offered {
                            all.extend([desk.utf8, desk.mime]);
                        }
                        let (kind, place) = (xproto::AtomEnum::ATOM, e.property);
                        desk.conn.change_property32(
                            xproto::PropMode::REPLACE,
                            e.requestor,
                            place,
                            kind,
                            &all,
                        )?;
                        desk.done(&e, true)?;
                    } else if file {
                        if let Some(turn) = state.want(desk, e)? {
                            self.attend(turn);
                        }
                    } else if ![desk.utf8, desk.mime].contains(&e.target) || !state.offered {
                        desk.done(&e, false)?;
                    } else {
                        state.pasting.push(e);
                        if let Some(text) = state.text.clone() {
                            state.paste(Some(text));
                        } else if state.pasting.len() == 1 {
                            state.asked += 1;
                            let number = state.asked;
                            state.send(ClipboardMessage::SendInitiatePaste(TEXT));
                            drop(state);
                            self.alarm(number);
                        }
                    }
                }
                Event::SelectionNotify(e) if [desk.targets, desk.uris].contains(&e.target) => {
                    let found = match e.property {
                        NONE => Vec::new(),
                        _ => desk.take(desk.seen)?.1,
                    };
                    if e.target == desk.targets {
                        let atoms = found.as_chunks::<4>().0.iter();
                        let mut atoms = atoms.map(|a| u32::from_ne_bytes(*a));
                        if state.takes_files && atoms.any(|a| a == desk.uris) {
                            desk.look(desk.uris);
                        } else {
                            state.announce();
                        }
                        continue;
                    }
                    // Walking through folders can take a while.
                    drop(state);
                    let entries = pasted::walk(pasted::listed(&found));
                    let mut state = self.0.lock().unwrap();
                    if !state.desk.as_ref().is_some_and(|d| Arc::ptr_eq(d, desk)) {
                        return Ok(());
                    }
                    match entries {
                        Ok(entries) if entries.is_empty() => state.announce(),
                        Ok(entries) => {
                            let list = state.outgoing.offer_tree(entries);
                            state.send(list);
                        }
                        // There are too many.
                        Err(e) => {
                            eprintln!("Copied files are not offered to the client: {e:#}");
                            state.announce();
                            state.word = Some((TOO_MANY, Instant::now() + FAILED));
                            state.tell();
                            state.turn += 1;
                            self.attend(state.turn);
                        }
                    }
                }
                // A click on the window stops the fetch, or closes it.
                Event::ButtonPress(e) if state.shows(e.event) => {
                    state.stop("stopped");
                }
                Event::Expose(e) if state.shows(e.window) => {
                    if let Some(notice) = &mut state.notice {
                        notice.draw(&desk.conn)?;
                    }
                }
                Event::SelectionNotify(e) if state.copying => {
                    if e.property == NONE {
                        state.copying = false;
                        state.answer(None);
                    } else {
                        let (kind, data) = desk.take(desk.given)?;
                        if kind == desk.incr {
                            pieces = Some(Vec::new());
                        } else {
                            state.copying = false;
                            state.answer(Some(data));
                        }
                    }
                }
                Event::PropertyNotify(e)
                    if e.atom == desk.given && e.state == xproto::Property::NEW_VALUE =>
                {
                    let Some(all) = &mut pieces else { continue };
                    let (_, data) = desk.take(desk.given)?;
                    if !data.is_empty() && all.len() + data.len() <= LONGEST {
                        all.extend(data);
                        // It is still coming, so the alarm starts again.
                        state.asked += 1;
                        let number = state.asked;
                        drop(state);
                        self.alarm(number);
                        continue;
                    }
                    let all = pieces.take().filter(|_| data.is_empty());
                    if std::mem::take(&mut state.copying) {
                        state.answer(all);
                    }
                }
                _ => {}
            }
        }
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} kB", bytes / 1000),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

impl State {
    fn send(&self, message: ClipboardMessage) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(ServerEvent::Clipboard(message));
        }
    }

    /// A program wants files. Returns the number of the fetch it started.
    fn want(&mut self, desk: &Desk, e: xproto::SelectionRequestEvent) -> Result<Option<u64>> {
        let Some((format, since)) = self.files else {
            desk.done(&e, false)?;
            return Ok(None);
        };
        if self.here.is_none() && since.elapsed() < HASTE {
            desk.done(&e, false)?;
            return Ok(None);
        }
        self.wanting.push(e);
        if self.here.is_some() {
            self.word = None;
            self.serve();
            self.tell();
            return Ok(None);
        }
        if let Some(began) = self.began {
            if began.elapsed() > HOLD {
                self.serve();
            }
            return Ok(None);
        }
        self.turn += 1;
        self.fetch = Fetching::List;
        self.began = Some(Instant::now());
        self.word = None;
        self.send(ClipboardMessage::SendInitiatePaste(format));
        Ok(Some(self.turn))
    }

    /// Give the programs that wait for files the addresses, or a refusal.
    fn serve(&mut self) {
        let waiting = std::mem::take(&mut self.wanting);
        let Some(desk) = &self.desk else { return };
        for e in waiting {
            let given = self.here.as_ref().is_some_and(|here| {
                let text = if e.target == desk.gnome {
                    format!("copy\n{}", here.join("\n"))
                } else {
                    here.iter().map(|uri| format!("{uri}\r\n")).collect()
                };
                let mode = xproto::PropMode::REPLACE;
                let (to, place, text) = (e.requestor, e.property, text.as_bytes());
                desk.conn
                    .change_property8(mode, to, place, e.target, text)
                    .is_ok()
            });
            let _ = desk.done(&e, given);
        }
    }

    /// The fetch is over.
    fn fetched(&mut self, uris: Result<Vec<String>>) {
        if self.began.take().is_none() {
            return;
        }
        self.fetch = Fetching::No;
        let now = Instant::now();
        self.word = match &uris {
            Ok(_) if !self.wanting.is_empty() => None,
            Ok(_) => Some((["The files are here", "Paste once more"], now + READY)),
            Err(e) => {
                eprintln!("Files from the client did not arrive: {e:#}");
                let text = [
                    "The files did not arrive",
                    "Copy them again, or fewer at once",
                ];
                Some((text, now + FAILED))
            }
        };
        self.here = uris.ok();
        self.serve();
    }

    /// End a fetch that nobody wants any more.
    fn stop(&mut self, why: &'static str) {
        self.fetched(Err(anyhow::anyhow!(why)));
        self.word = None;
        self.tell();
    }

    fn shows(&self, window: Window) -> bool {
        self.notice.as_ref().is_some_and(|n| n.window == window)
    }

    /// The window about files, if there is something to say.
    fn tell(&mut self) {
        let text = match (&self.fetch, self.began, self.word) {
            (Fetching::Files(fetch), Some(began), _) if began.elapsed() > TELL => {
                let percent = fetch.done.saturating_mul(100) / fetch.total.max(1);
                let line = match fetch.total {
                    // Some clients do not say how much there is.
                    0 => format!("Fetching the copied files, {}", size(fetch.done)),
                    all => format!(
                        "Fetching the copied files, {}% of {}",
                        percent.min(100),
                        size(all)
                    ),
                };
                let hint = "Paste once more when they are here. Click to stop.";
                Some([line, hint.into()])
            }
            (_, None, Some((text, end))) if Instant::now() < end => Some(text.map(Into::into)),
            _ => None,
        };
        let Some(desk) = &self.desk else {
            self.notice = None;
            return;
        };
        let Some(text) = text else {
            if let Some(notice) = self.notice.take() {
                notice.close(&desk.conn);
            }
            return;
        };
        if self.notice.is_none() {
            let opened = Notice::open(&desk.conn, desk.screen);
            self.notice = opened
                .inspect_err(|e| eprintln!("No window about files: {e:#}"))
                .ok();
        }
        if let Some(notice) = &mut self.notice {
            let _ = notice.say(&desk.conn, text);
        }
    }

    /// Ask for the next piece, or finish.
    fn step(&mut self) {
        let Fetching::Files(fetch) = &mut self.fetch else {
            return;
        };
        let next = fetch.next();
        let uris = std::mem::take(&mut fetch.uris);
        self.stream = self.stream.max(fetch.stream());
        match next {
            Ok(Some(question)) => {
                fetch.uris = uris;
                self.send(question);
            }
            Ok(None) => self.fetched(Ok(uris)),
            Err(e) => self.fetched(Err(e)),
        }
    }

    /// Tell the client that a program has text for it.
    fn announce(&self) {
        if self.ready {
            let formats = vec![ClipboardFormat::new(TEXT)];
            self.send(ClipboardMessage::SendInitiateCopy(formats));
        }
    }

    /// The text of a program for the client.
    fn answer(&self, text: Option<Vec<u8>>) {
        let text = text.filter(|t| t.len() <= LONGEST);
        let answer = text.map_or_else(OwnedFormatDataResponse::new_error, |text| {
            let text = String::from_utf8_lossy(&text);
            // Windows ends lines with two characters.
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            FormatDataResponse::new_unicode_string(&text)
        });
        self.send(ClipboardMessage::SendFormatData(answer));
    }

    /// The text of the client for the programs that wait for it.
    fn paste(&mut self, text: Option<Vec<u8>>) {
        let waiting = std::mem::take(&mut self.pasting);
        let Some(desk) = &self.desk else { return };
        // shortcut: in one piece, which every server takes up to its request
        // limit of 16 MB. Send it in pieces if a longer text has to pass.
        let fits = |text: &&Vec<u8>| text.len() + 64 < desk.conn.maximum_request_bytes();
        for e in waiting {
            let given = text.as_ref().filter(fits).is_some_and(|text| {
                desk.conn
                    .change_property8(
                        xproto::PropMode::REPLACE,
                        e.requestor,
                        e.property,
                        e.target,
                        text,
                    )
                    .is_ok()
            });
            let _ = desk.done(&e, given);
        }
        self.text = text;
    }
}

impl Desk {
    fn open(display: &str) -> Result<Self> {
        let (conn, number) = RustConnection::connect(Some(display))?;
        let root = conn.setup().roots[number].root;
        let window = conn.generate_id()?;
        let look = xproto::CreateWindowAux::new().event_mask(xproto::EventMask::PROPERTY_CHANGE);
        let class = xproto::WindowClass::INPUT_ONLY;
        conn.create_window(0, window, root, 0, 0, 1, 1, 0, class, 0, &look)?
            .check()?;
        let atom = |name: &str| -> Result<Atom> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let clipboard = atom("CLIPBOARD")?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let mask = xfixes::SelectionEventMask::SET_SELECTION_OWNER;
        conn.xfixes_select_selection_input(window, clipboard, mask)?
            .check()?;
        let desk = Self {
            clipboard,
            targets: atom("TARGETS")?,
            utf8: atom("UTF8_STRING")?,
            mime: atom("text/plain;charset=utf-8")?,
            incr: atom("INCR")?,
            given: atom("BREEZERDP_CLIPBOARD")?,
            uris: atom("text/uri-list")?,
            gnome: atom("x-special/gnome-copied-files")?,
            seen: atom("BREEZERDP_COPIED")?,
            window,
            screen: number,
            conn,
        };
        Ok(desk)
    }

    fn owned(&self) -> Result<bool> {
        let answer = self.conn.get_selection_owner(self.clipboard)?.reply()?;
        Ok(answer.owner != NONE)
    }

    /// Ask the program that has the clipboard what it has.
    fn look(&self, target: Atom) {
        let (window, what) = (self.window, self.clipboard);
        let _ = self
            .conn
            .convert_selection(window, what, target, self.seen, CURRENT_TIME);
        let _ = self.conn.flush();
    }

    /// Offer what the client has to the programs.
    fn own(&self) {
        let _ = self
            .conn
            .set_selection_owner(self.window, self.clipboard, CURRENT_TIME);
        let _ = self.conn.flush();
    }

    /// Ask the program that has the clipboard for its text.
    fn ask(&self) {
        let _ = self.conn.convert_selection(
            self.window,
            self.clipboard,
            self.utf8,
            self.given,
            CURRENT_TIME,
        );
        let _ = self.conn.flush();
    }

    fn take(&self, place: Atom) -> Result<(Atom, Vec<u8>)> {
        let any = xproto::AtomEnum::ANY;
        let words = (LONGEST / 4) as u32 + 1;
        let answer = self
            .conn
            .get_property(true, self.window, place, any, 0, words)?
            .reply()?;
        // Not read to its end, the property would stay.
        if answer.bytes_after > 0 {
            self.conn.delete_property(self.window, place)?;
        }
        self.conn.flush()?;
        Ok((answer.type_, answer.value))
    }

    fn done(&self, e: &xproto::SelectionRequestEvent, given: bool) -> Result<()> {
        let answer = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if given { e.property } else { NONE },
        };
        let mask = xproto::EventMask::NO_EVENT;
        self.conn.send_event(false, e.requestor, mask, answer)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Without its window the waiting thread gets an event and ends.
    fn leave(&self) {
        let stop = xproto::ClientMessageEvent::new(32, self.window, self.clipboard, [0u32; 5]);
        let mask = xproto::EventMask::NO_EVENT;
        let _ = self.conn.send_event(false, self.window, mask, stop);
        let _ = self.conn.flush();
    }
}

impl ServerEventSender for Clipboard {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        self.0.lock().unwrap().sender = Some(sender);
    }
}

impl CliprdrBackendFactory for Clipboard {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Backend(self.clone()))
    }
}

impl CliprdrServerFactory for Clipboard {}

struct Backend(Clipboard);

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clipboard")
    }
}

ironrdp_core::impl_as_any!(Backend);

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(LONGEST * 2 + 64)
    }
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        files::CAPABILITIES
    }
    fn on_ready(&mut self) {
        let mut state = self.0.0.lock().unwrap();
        state.ready = true;
        // At a display before the channel was open.
        if let Some(desk) = state.desk.as_ref().filter(|_| !state.offered)
            && desk.owned().unwrap_or(false)
        {
            desk.look(desk.targets);
        }
    }
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, both: ClipboardGeneralCapabilityFlags) {
        let files = ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED;
        self.0.0.lock().unwrap().takes_files = both.contains(files);
    }
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let mut state = self.0.0.lock().unwrap();
        state.text = None;
        state.offered = formats.iter().any(|f| f.id() == TEXT);
        // shortcut: what was still on its way is lost. Lock the client's
        // clipboard while fetching if people copy on during long pastes.
        state.stop("something else was copied");
        let files = |f: &&ClipboardFormat| {
            let name = f.name.as_ref().map(|n| n.value());
            name == Some(ClipboardFormatName::FILE_LIST.value())
        };
        let files = formats.iter().find(files);
        (state.files, state.here) = (files.map(|f| (f.id(), Instant::now())), None);
        let any = state.offered || state.files.is_some();
        if let Some(desk) = state.desk.as_ref().filter(|_| any) {
            desk.own();
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let mut state = self.0.0.lock().unwrap();
        let desk = state.desk.clone().filter(|_| request.format == TEXT);
        let Some(desk) = desk else {
            state.answer(None);
            return;
        };
        state.copying = true;
        state.asked += 1;
        let number = state.asked;
        desk.ask();
        drop(state);
        self.0.alarm(number);
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let mut state = self.0.0.lock().unwrap();
        if response.is_error() && matches!(state.fetch, Fetching::List) {
            state.fetched(Err(anyhow::anyhow!("no list")));
            return;
        }
        let text = (!response.is_error())
            .then(|| response.to_unicode_string().ok())
            .flatten()
            .map(|t| t.trim_end_matches('\0').replace("\r\n", "\n").into_bytes());
        state.paste(text);
    }
    fn on_remote_file_list(&mut self, list: &[FileDescriptor], _: Option<u32>) {
        let mut state = self.0.0.lock().unwrap();
        if !matches!(state.fetch, Fetching::List) {
            return;
        }
        let stream = state.stream;
        let folder = state.folders.next();
        match folder.and_then(|folder| Fetch::new(list, &folder, stream)) {
            Ok(fetch) => {
                state.fetch = Fetching::Files(fetch);
                state.step();
            }
            Err(e) => state.fetched(Err(e)),
        }
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let state = self.0.0.lock().unwrap();
        state.send(state.outgoing.answer(&request));
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let mut state = self.0.0.lock().unwrap();
        let Fetching::Files(fetch) = &mut state.fetch else {
            return;
        };
        match fetch.take(&response) {
            Ok(true) => state.step(),
            Ok(false) => {}
            Err(e) => state.fetched(Err(e)),
        }
    }
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
