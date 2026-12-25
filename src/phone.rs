//! Text clipboard for a front end that hands text over itself (the Android
//! app): no system clipboard here, and nothing is logged or stored.
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackend},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
        FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
    },
};
use std::{
    cell::RefCell,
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
            state.offer();
        }
    }

    pub fn arrived(&self) -> bool {
        self.0.lock().unwrap().arrived.is_some()
    }

    pub fn take(&self) -> Option<String> {
        self.0.lock().unwrap().arrived.take()
    }

    pub fn backend(&self, proxy: impl ClipboardMessageProxy + 'static) -> Box<dyn CliprdrBackend> {
        self.0.lock().unwrap().proxy = Some(Box::new(proxy));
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
        ClipboardGeneralCapabilityFlags::empty()
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {
        self.0.0.lock().unwrap().offer();
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    // A phone cannot fetch on paste, so text is fetched when it is copied.
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if formats.iter().any(|f| f.id == TEXT) {
            let state = self.0.0.lock().unwrap();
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
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}
