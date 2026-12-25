//! Copied text, both ways between the client and the display it sits at. Text
//! travels when somebody pastes it, not when it is copied.
use anyhow::Result;
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
        FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
        OwnedFormatDataResponse,
    },
};
use ironrdp_server::{CliprdrServerFactory, ServerEvent, ServerEventSender};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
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
}

/// The connection to one display.
struct Desk {
    conn: RustConnection,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    mime: Atom,
    incr: Atom,
    /// Property for what we are given.
    given: Atom,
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
        if let Some(old) = std::mem::replace(&mut state.desk, desk.clone()) {
            old.leave();
        }
        state.pasting.clear();
        if std::mem::take(&mut state.copying) {
            state.answer(None);
        }
        let Some(desk) = desk else { return };
        if state.offered {
            desk.own();
        } else if desk.owned().unwrap_or(false) {
            state.announce();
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
                    if e.owner != NONE {
                        state.announce();
                    }
                }
                Event::SelectionRequest(e) => {
                    if e.target == desk.targets {
                        let all = [desk.targets, desk.utf8, desk.mime];
                        let (kind, place) = (xproto::AtomEnum::ATOM, e.property);
                        desk.conn.change_property32(
                            xproto::PropMode::REPLACE,
                            e.requestor,
                            place,
                            kind,
                            &all,
                        )?;
                        desk.done(&e, true)?;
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
                Event::SelectionNotify(e) if state.copying => {
                    if e.property == NONE {
                        state.copying = false;
                        state.answer(None);
                    } else {
                        let (kind, data) = desk.take()?;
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
                    let (_, data) = desk.take()?;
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

impl State {
    fn send(&self, message: ClipboardMessage) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(ServerEvent::Clipboard(message));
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
            window,
            conn,
        };
        Ok(desk)
    }

    fn owned(&self) -> Result<bool> {
        let answer = self.conn.get_selection_owner(self.clipboard)?.reply()?;
        Ok(answer.owner != NONE)
    }

    /// Offer the client's text to the programs.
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

    fn take(&self) -> Result<(Atom, Vec<u8>)> {
        let any = xproto::AtomEnum::ANY;
        let words = (LONGEST / 4) as u32 + 1;
        let answer = self
            .conn
            .get_property(true, self.window, self.given, any, 0, words)?
            .reply()?;
        // Not read to its end, the property would stay.
        if answer.bytes_after > 0 {
            self.conn.delete_property(self.window, self.given)?;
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
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }
    fn on_ready(&mut self) {
        self.0.0.lock().unwrap().ready = true;
    }
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let mut state = self.0.0.lock().unwrap();
        state.text = None;
        state.offered = formats.iter().any(|f| f.id() == TEXT);
        if let Some(desk) = state.desk.as_ref().filter(|_| state.offered) {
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
        let text = (!response.is_error())
            .then(|| response.to_unicode_string().ok())
            .flatten()
            .map(|t| t.trim_end_matches('\0').replace("\r\n", "\n").into_bytes());
        self.0.0.lock().unwrap().paste(text);
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
