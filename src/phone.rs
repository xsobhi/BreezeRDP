//! Clipboard for a front end that hands text and files over itself (the
//! Android app): no system clipboard here, and nothing is logged or stored.
use crate::files::{self, Download, Offered, Outgoing};
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackend},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
        FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest,
        FormatDataResponse, LockDataId,
    },
};
use std::{
    cell::RefCell,
    fs::File,
    sync::{Arc, Mutex},
};

const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;

#[derive(Default)]
struct State {
    /// What both sides have now, so that nothing is announced back and forth.
    text: String,
    /// Came from the computer and was not taken yet.
    arrived: Option<String>,
    proxy: Option<Box<dyn ClipboardMessageProxy>>,
    /// Files offered to the computer instead of text, and their list.
    outgoing: Outgoing,
    list: Vec<FileDescriptor>,
    /// What the computer has on offer, and whether the front end was told.
    remote: Vec<Offered>,
    listed: bool,
    download: Option<(Download<File>, u64)>,
    stream: u32,
    saved: Option<bool>,
    percent: Option<u8>,
}

#[derive(Debug, PartialEq)]
pub enum News {
    /// The computer copied files: [`Phone::remote_files`].
    Files,
    /// Of the file being saved.
    Percent(u8),
    Saved(bool),
}

impl State {
    fn send(&self, message: ClipboardMessage) {
        if let Some(proxy) = &self.proxy {
            proxy.send_clipboard_message(message);
        }
    }

    fn offer(&self) {
        let formats = (!self.text.is_empty()).then(|| ClipboardFormat::new(TEXT));
        self.send(ClipboardMessage::SendInitiateCopy(
            formats.into_iter().collect(),
        ));
    }

    fn offer_files(&self) {
        if !self.list.is_empty() {
            self.send(ClipboardMessage::SendInitiateFileCopy(self.list.clone()));
        }
    }

    /// Ask for the next piece, or note that the file is complete.
    fn step(&mut self) {
        match self.download.as_ref().map(|(d, _)| d.request()) {
            Some(Some(request)) => self.send(request),
            Some(None) => self.finish(true),
            None => {}
        }
    }

    fn finish(&mut self, whole: bool) {
        if self.download.take().is_some() {
            self.saved = Some(whole);
        }
    }
}

#[derive(Clone, Default)]
pub struct Phone(Arc<Mutex<State>>);

thread_local!(static CURRENT: RefCell<Option<Phone>> = const { RefCell::new(None) });

/// The phone's side for sessions started on this thread, if there is one.
pub fn current() -> Option<Phone> {
    CURRENT.with_borrow(Clone::clone)
}

impl Phone {
    pub fn attach(&self) {
        CURRENT.set(Some(self.clone()));
    }

    /// The phone's clipboard holds this now.
    pub fn set(&self, text: String) {
        let mut state = self.0.lock().unwrap();
        if state.text != text {
            state.text = text;
            state.list.clear();
            state.offer();
        }
    }

    pub fn arrived(&self) -> bool {
        self.0.lock().unwrap().arrived.is_some()
    }

    pub fn take(&self) -> Option<String> {
        self.0.lock().unwrap().arrived.take()
    }

    /// Offer files to the computer; they are read when it pastes them.
    pub fn send_files(&self, files: Vec<(String, File)>) -> bool {
        let mut state = self.0.lock().unwrap();
        let Ok(ClipboardMessage::SendInitiateFileCopy(list)) = state.outgoing.offer(files) else {
            return false;
        };
        state.list = list;
        state.text.clear();
        state.offer_files();
        true
    }

    /// Names and sizes.
    pub fn remote_files(&self) -> Vec<(String, Option<u64>)> {
        let state = self.0.lock().unwrap();
        state
            .remote
            .iter()
            .map(|f| (f.name.clone(), f.size))
            .collect()
    }

    /// Fetch one of [`Self::remote_files`] into `out`, one at a time.
    pub fn save(&self, index: usize, out: File) -> bool {
        let mut state = self.0.lock().unwrap();
        let Some(file) = state.remote.get(index).filter(|_| state.download.is_none()) else {
            return false;
        };
        let (size, stream) = (file.size.unwrap_or(0), state.stream.wrapping_add(1));
        let download = Download::new(file, stream, out);
        state.stream = stream;
        state.saved = None;
        state.percent = None;
        state.download = Some((download, size));
        state.step();
        true
    }

    /// A file is on its way here.
    pub fn saving(&self) -> bool {
        self.0.lock().unwrap().download.is_some()
    }

    /// Give up the save under way: it ends as not whole.
    pub fn stop_saving(&self) {
        self.0.lock().unwrap().finish(false);
    }

    /// What happened to files since the last call.
    pub fn news(&self) -> Vec<News> {
        let mut state = self.0.lock().unwrap();
        let mut news = Vec::new();
        if std::mem::take(&mut state.listed) {
            news.push(News::Files);
        }
        let percent = state
            .download
            .as_ref()
            .filter(|(_, size)| *size > 0)
            .map(|(d, size)| (d.done().saturating_mul(100) / size).min(100) as u8);
        if percent.is_some() && percent != state.percent {
            state.percent = percent;
            news.extend(percent.map(News::Percent));
        }
        news.extend(state.saved.take().map(News::Saved));
        news
    }

    pub fn backend(&self, proxy: impl ClipboardMessageProxy + 'static) -> Box<dyn CliprdrBackend> {
        let mut state = self.0.lock().unwrap();
        state.proxy = Some(Box::new(proxy));
        // A new connection: what was on the way is lost.
        state.finish(false);
        state.remote.clear();
        drop(state);
        Box::new(Backend(self.clone()))
    }
}

struct Backend(Phone);
// Never the text.
impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phone clipboard")
    }
}
ironrdp_core::impl_as_any!(Backend);

impl CliprdrBackend for Backend {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        files::CAPABILITIES
    }
    // Files cannot be in the first offer: the channel takes them only now.
    fn on_ready(&mut self) {
        self.0.0.lock().unwrap().offer_files();
    }
    fn on_request_format_list(&mut self) {
        self.0.0.lock().unwrap().offer();
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    // A phone cannot fetch on paste, so text is fetched when it is copied.
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let files = formats.iter().find(|f| {
            f.name
                .as_ref()
                .is_some_and(|n| n.value() == ClipboardFormatName::FILE_LIST.value())
        });
        let mut state = self.0.0.lock().unwrap();
        state.remote.clear();
        if let Some(files) = files {
            state.send(ClipboardMessage::SendInitiatePaste(files.id));
        } else if formats.iter().any(|f| f.id == TEXT) {
            state.send(ClipboardMessage::SendInitiatePaste(TEXT));
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let state = self.0.0.lock().unwrap();
        let data = if request.format == TEXT {
            let units = state.text.encode_utf16().chain([0]);
            FormatDataResponse::new_data(units.flat_map(u16::to_le_bytes).collect::<Vec<_>>())
        } else {
            FormatDataResponse::new_error()
        };
        state.send(ClipboardMessage::SendFormatData(data));
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() {
            return;
        }
        let units = response.data().as_chunks::<2>().0.iter();
        let units = units
            .map(|u| u16::from_le_bytes(*u))
            .take_while(|u| *u != 0);
        let text: String = char::decode_utf16(units)
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect();
        let mut state = self.0.0.lock().unwrap();
        state.text.clone_from(&text);
        state.arrived = Some(text);
    }
    fn on_remote_file_list(&mut self, list: &[FileDescriptor], _: Option<u32>) {
        let mut state = self.0.0.lock().unwrap();
        // Folders keep their place: the name says it.
        state.remote = files::offered_tree(list)
            .into_iter()
            .filter_map(|(path, file)| {
                file.map(|mut file| {
                    file.name = path.join("/");
                    file
                })
            })
            .collect();
        state.listed = !state.remote.is_empty();
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let state = self.0.0.lock().unwrap();
        state.send(state.outgoing.answer(&request));
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let mut state = self.0.0.lock().unwrap();
        let Some((download, _)) = &mut state.download else {
            return;
        };
        match download.take(&response) {
            Ok(true) => state.step(),
            Ok(false) => {}
            Err(_) => state.finish(false),
        }
    }
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
