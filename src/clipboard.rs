//! One clipboard for both computers. Copying only announces what kinds of data
//! there are. The data itself leaves a computer when the other one pastes.
//! Nothing here logs or stores what was copied.
use anyhow::{Context, Result};
use ironrdp_cliprdr::{
    CliprdrClient,
    backend::{ClipboardMessage, ClipboardMessageProxy, CliprdrBackend},
    pdu::{
        ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
        FileContentsResponse, FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId,
    },
};
use ironrdp_session::ActiveStage;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Largest piece of data sent to the remote computer.
pub const LIMIT: usize = 16 << 20;
const TOO_BIG: &str = "Too large to paste: the shared clipboard takes up to 16 MB";
const NO_EMOJI: &str = "Emoji were replaced: the xrdp on that computer is too old for them";
const TOO_SLOW: &str = "The clipboard did not answer in time. Try again, or copy less at once";

#[derive(Clone, Debug)]
struct Proxy(UnboundedSender<ClipboardMessage>);
impl ClipboardMessageProxy for Proxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        let _ = self.0.send(message);
    }
}

/// What the two directions know about the channel. The answer with the data
/// does not say what it is an answer to, but answers keep the order.
#[derive(Debug, Default)]
struct Channel {
    /// The server has opened it. Nothing may be sent before that.
    open: AtomicBool,
    old_xrdp: AtomicBool,
    /// Data on its way here, and on its way to the server: is it text?
    coming: Mutex<VecDeque<bool>>,
    going: Mutex<VecDeque<bool>>,
}

/// Copies announced by both sides at once, which is usual when connecting.
/// The server then holds what was copied here. Taking its older offer as well
/// would leave each clipboard waiting for the other one.
#[derive(Debug, Default)]
struct Lists {
    /// The server wants to know what there is here.
    asked: Option<Instant>,
    /// Copies here that the server has not confirmed. The time is missing if
    /// there was nothing to offer.
    offered: VecDeque<Option<Instant>>,
    /// The server's copy, until it is clear that it is the newer one.
    waiting: Option<Vec<ClipboardFormat>>,
}

impl Lists {
    fn pending(at: &Instant) -> bool {
        at.elapsed() < Duration::from_secs(5)
    }

    fn remote(&mut self, formats: &[ClipboardFormat]) {
        if !self.offered.iter().flatten().any(Self::pending) {
            self.waiting = Some(formats.to_vec());
        }
    }

    fn local(&mut self, formats: &[ClipboardFormat]) {
        self.asked = None;
        let at = (!formats.is_empty()).then(Instant::now);
        self.offered.push_back(at);
        if at.is_some() {
            self.waiting = None;
        }
    }

    fn next(&mut self) -> Option<Vec<ClipboardFormat>> {
        if self.asked.as_ref().is_some_and(Self::pending) {
            return None;
        }
        self.waiting.take()
    }
}

fn is_text(format: ClipboardFormatId) -> bool {
    format == ClipboardFormatId::CF_UNICODETEXT
}

fn next(list: &Mutex<VecDeque<bool>>) -> bool {
    list.lock().unwrap().pop_front().unwrap_or(false)
}

/// Stands between the server and the clipboard of this computer.
#[derive(Debug)]
struct Between {
    channel: Arc<Channel>,
    system: Box<dyn CliprdrBackend>,
    lists: Lists,
}
ironrdp_core::impl_as_any!(Between);

impl Between {
    fn deliver(&mut self) {
        match self.lists.next() {
            Some(none) if none.is_empty() => self.system.on_remote_empty_copy(),
            Some(formats) => self.system.on_remote_copy(&formats),
            None => {}
        }
    }
}

impl CliprdrBackend for Between {
    fn on_request_format_list(&mut self) {
        self.channel.open.store(true, Relaxed);
        self.lists.asked = Some(Instant::now());
        self.system.on_request_format_list();
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let mut going = self.channel.going.lock().unwrap();
        going.push_back(is_text(request.format));
        drop(going);
        self.system.on_format_data_request(request);
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if next(&self.channel.coming) && !response.is_error() {
            let text = incoming(response.data(), self.channel.old_xrdp.load(Relaxed));
            self.system
                .on_format_data_response(FormatDataResponse::new_data(text));
        } else {
            self.system.on_format_data_response(response);
        }
    }

    fn max_message_size(&self) -> Option<usize> {
        self.system.max_message_size()
    }
    fn temporary_directory(&self) -> &str {
        self.system.temporary_directory()
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        self.system.client_capabilities()
    }
    fn on_ready(&mut self) {
        self.system.on_ready();
    }
    fn on_format_list_response(&mut self, ok: bool) {
        self.lists.offered.pop_front();
        self.system.on_format_list_response(ok);
    }
    fn on_process_negotiated_capabilities(&mut self, flags: ClipboardGeneralCapabilityFlags) {
        self.system.on_process_negotiated_capabilities(flags);
    }
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        self.lists.remote(formats);
    }
    fn on_remote_empty_copy(&mut self) {
        self.lists.remote(&[]);
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        self.system.on_file_contents_request(request);
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        self.system.on_file_contents_response(response);
    }
    // The answer to a paste of files comes here and not as data.
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], lock: Option<u32>) {
        next(&self.channel.coming);
        self.system.on_remote_file_list(files, lock);
    }
    fn on_lock(&mut self, id: LockDataId) {
        self.system.on_lock(id);
    }
    fn on_unlock(&mut self, id: LockDataId) {
        self.system.on_unlock(id);
    }
    fn now_ms(&self) -> u64 {
        self.system.now_ms()
    }
    fn elapsed_ms(&self, since: u64) -> u64 {
        self.system.elapsed_ms(since)
    }
}

// Clipboard text is UTF-16 and ends with a zero. Lines end with CR LF on
// Windows and between computers, and with LF everywhere else.
fn units(text: &[u8]) -> impl Iterator<Item = u16> {
    let units = text.as_chunks::<2>().0.iter();
    units
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|unit| *unit != 0)
}

fn with_lines(units: impl Iterator<Item = u16>, crlf: bool) -> Vec<u8> {
    const CR: u16 = 13;
    const LF: u16 = 10;
    let mut text: Vec<u16> = Vec::new();
    for unit in units {
        if unit == LF {
            text.pop_if(|last| *last == CR);
            if crlf {
                text.push(CR);
            }
        }
        text.push(unit);
    }
    text.push(0);
    text.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// Text from the server for this computer.
fn incoming(text: &[u8], old_xrdp: bool) -> Vec<u8> {
    // xrdp before 0.10 keeps only the lower 16 bits of a character. The blocks
    // with emoji end up where text hardly ever has anything else.
    let cut_off = |unit| {
        old_xrdp
            && matches!(unit, 0xf1e6..=0xf1ff | 0xf300..=0xf64f | 0xf680..=0xf6ff
                | 0xf900..=0xf9ff | 0xfa70..=0xfaff)
    };
    let whole = units(text).flat_map(|unit| {
        if cut_off(unit) {
            let low = 0xdc00 | unit & 0x3ff;
            [Some(0xd83c | (unit >> 10 & 3)), Some(low)]
        } else {
            [Some(unit), None]
        }
    });
    with_lines(whole.flatten(), cfg!(windows))
}

/// Text from this computer for the server. True: some of it was replaced.
fn outgoing(text: &[u8], old_xrdp: bool) -> (Vec<u8>, bool) {
    if !old_xrdp {
        return (with_lines(units(text), true), false);
    }
    // That xrdp gives lines to its programs as they come. And it throws the
    // whole text away if a character needs more than 16 bits.
    let mut replaced = false;
    let short = char::decode_utf16(units(text)).map(|c| {
        let short = c.ok().and_then(|c| u16::try_from(u32::from(c)).ok());
        replaced |= short.is_none();
        short.unwrap_or(0xfffd)
    });
    (with_lines(short, false), replaced)
}

pub struct Clipboard {
    messages: UnboundedReceiver<ClipboardMessage>,
    channel: Arc<Channel>,
    queue: Queue,
    /// Connects to the clipboard of this computer until it is dropped.
    _system: Option<system::Guard>,
}

impl Clipboard {
    pub fn start() -> Result<(Self, Box<dyn CliprdrBackend>)> {
        let (sender, messages) = unbounded_channel();
        let (guard, system) = match crate::phone::current() {
            Some(phone) => (None, phone.backend(Proxy(sender))),
            None => {
                let (guard, system) =
                    system::start(Proxy(sender)).context("The clipboard is not shared")?;
                (Some(guard), system)
            }
        };
        let channel = Arc::<Channel>::default();
        let backend = Between {
            channel: channel.clone(),
            system,
            lists: Lists::default(),
        };
        let clipboard = Self {
            messages,
            channel,
            queue: Queue::default(),
            _system: guard,
        };
        Ok((clipboard, Box::new(backend)))
    }

    /// The session is there. `id`: MCS channel of the clipboard.
    pub fn joined(&mut self, id: Option<u16>, old_xrdp: bool) {
        self.queue.channel = id;
        self.channel.old_xrdp.store(old_xrdp, Relaxed);
    }

    /// Turn requests from this computer's clipboard into packets. Returns
    /// something to tell the person, if any.
    pub fn collect(&mut self, stage: &mut ActiveStage) -> Result<Option<&'static str>> {
        let mut notice = None;
        while let Ok(message) = self.messages.try_recv() {
            let Some(remote) = stage.get_svc_processor_mut::<CliprdrClient>() else {
                break;
            };
            let packets = match message {
                // The server asks for the list when the channel is open.
                ClipboardMessage::SendInitiateCopy(_) if !self.channel.open.load(Relaxed) => {
                    continue;
                }
                ClipboardMessage::SendInitiateCopy(formats) => {
                    let packets = remote.initiate_copy(&formats);
                    let between = remote.downcast_backend_mut::<Between>();
                    if let Some(between) = between.filter(|_| packets.is_ok()) {
                        between.lists.local(&formats);
                    }
                    packets
                }
                ClipboardMessage::SendInitiatePaste(format) => {
                    let mut coming = self.channel.coming.lock().unwrap();
                    coming.push_back(is_text(format));
                    drop(coming);
                    remote.initiate_paste(format).inspect_err(|_| {
                        self.channel.coming.lock().unwrap().pop_back();
                    })
                }
                ClipboardMessage::SendFormatData(data) => {
                    let text = next(&self.channel.going);
                    let (data, said) = checked(data, text, self.channel.old_xrdp.load(Relaxed));
                    notice = said.or(notice);
                    remote.submit_format_data(data)
                }
                ClipboardMessage::Error(_) => {
                    notice = Some(TOO_SLOW);
                    continue;
                }
                // Files (files.rs). A backend that offers none never asks.
                ClipboardMessage::SendInitiateFileCopy(files) => {
                    let packets = remote.initiate_file_copy(files);
                    let between = remote.downcast_backend_mut::<Between>();
                    if let Some(between) = between.filter(|_| packets.is_ok()) {
                        between
                            .lists
                            .local(&[ClipboardFormat::new(ClipboardFormatId::CF_HDROP)]);
                    }
                    packets
                }
                ClipboardMessage::SendFileContentsRequest(request) => {
                    remote.request_file_contents(request)
                }
                ClipboardMessage::SendFileContentsResponse(response) => {
                    remote.submit_file_contents(response)
                }
            };
            // Refused only while the channel is still starting.
            if let Ok(packets) = packets {
                let packets = stage.process_svc_processor_messages(packets)?;
                self.queue.bytes.extend(packets);
            }
        }
        let remote = stage.get_svc_processor_mut::<CliprdrClient>();
        if let Some(between) = remote.and_then(|r| r.downcast_backend_mut::<Between>()) {
            between.deliver();
        }
        Ok(notice)
    }

    pub fn queue(&mut self) -> &mut Queue {
        &mut self.queue
    }
}

/// The data as the server may have it, and what to tell the person.
fn checked(
    data: FormatDataResponse<'static>,
    text: bool,
    old_xrdp: bool,
) -> (FormatDataResponse<'static>, Option<&'static str>) {
    if data.data().len() > LIMIT {
        return (FormatDataResponse::new_error(), Some(TOO_BIG));
    }
    if data.is_error() {
        return (data, None);
    }
    if !text {
        let mut picture = data.data().to_vec();
        if old_xrdp {
            // It counts the 14 bytes of a file header it adds, but cuts them
            // off at the end.
            picture.extend([0; 14]);
        }
        return (FormatDataResponse::new_data(picture), None);
    }
    let (text, replaced) = outgoing(data.data(), old_xrdp);
    let notice = replaced.then_some(NO_EMOJI);
    (FormatDataResponse::new_data(text), notice)
}

/// Clipboard packets on their way out. A large paste goes in small parts, so
/// that keys, mouse and picture keep moving on a slow line.
#[derive(Default)]
pub struct Queue {
    channel: Option<u16>,
    bytes: Vec<u8>,
    sent: usize,
    not_before: Option<Instant>,
}

impl Queue {
    const PART: usize = 16 << 10;

    /// Take over a packet for the clipboard channel while a message is on its
    /// way there: a second one in the middle of it would destroy both.
    pub fn takes(&mut self, packet: &[u8]) -> bool {
        // TPKT and X.224 headers, then an MCS Send Data Request.
        let channel = match packet.get(7..12) {
            Some([0x64, _, _, high, low]) => Some(u16::from_be_bytes([*high, *low])),
            _ => None,
        };
        let ours = channel.is_some() && channel == self.channel && !self.bytes.is_empty();
        if ours {
            self.bytes.extend(packet);
        }
        ours
    }

    /// The next whole packets to write, if it is time.
    pub fn part(&self) -> Option<&[u8]> {
        if self.not_before.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        let rest = &self.bytes[self.sent..];
        let mut end = 0;
        while let Some(&[high, low]) = rest.get(end + 2..end + 4) {
            let next = end + usize::from(u16::from_be_bytes([high, low])).max(4);
            if end > 0 && next > Self::PART {
                break;
            }
            end = next.min(rest.len());
        }
        (end > 0).then(|| &rest[..end])
    }

    pub fn wrote(&mut self, length: usize, took: Duration) {
        self.sent += length;
        // A write that had to wait means a full line. Leave room for the rest.
        self.not_before = Some(Instant::now() + took * 3);
        if self.sent == self.bytes.len() {
            self.bytes = Vec::new();
            self.sent = 0;
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod system {
    use super::*;
    pub use ironrdp_cliprdr_native::LinuxClipboard as Guard;

    pub fn start(proxy: Proxy) -> Result<(Guard, Box<dyn CliprdrBackend>)> {
        let clipboard = Guard::new(proxy)?;
        let backend = clipboard.backend_factory().build_cliprdr_backend();
        Ok((clipboard, backend))
    }
}

// Windows asks the owner of the clipboard for its data with a window message,
// and that window waits for the remote computer. It needs a thread of its own:
// the viewer's thread is the one that reads the answer from the network.
#[cfg(all(windows, not(test)))]
mod system {
    use super::*;
    use ironrdp_cliprdr_native::WinClipboard;
    use std::sync::mpsc;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetMessageW(message: *mut [u64; 6], window: isize, first: u32, last: u32) -> i32;
        fn DispatchMessageW(message: *const [u64; 6]) -> isize;
        fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    pub struct Guard(u32);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: posts WM_QUIT to a thread, or fails if that has ended.
            unsafe { PostThreadMessageW(self.0, 0x12, 0, 0) };
        }
    }

    pub fn start(proxy: Proxy) -> Result<(Guard, Box<dyn CliprdrBackend>)> {
        let (sender, ready) = mpsc::channel();
        std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let clipboard = match WinClipboard::new(proxy) {
                    Ok(clipboard) => clipboard,
                    Err(error) => {
                        let _ = sender.send(Err(error));
                        return;
                    }
                };
                // The viewer never copies anything itself, so every change
                // comes from another program.
                clipboard.set_announce_while_active(true);
                let backend = clipboard.backend_factory().build_cliprdr_backend();
                // SAFETY: plain message loop of this thread. MSG has 48 bytes
                // and is written before it is read. WM_QUIT ends the loop.
                unsafe {
                    let _ = sender.send(Ok((Guard(GetCurrentThreadId()), backend)));
                    let mut message = [0; 6];
                    while GetMessageW(&mut message, 0, 0, 0) > 0 {
                        DispatchMessageW(&message);
                    }
                }
            })?;
        Ok(ready.recv()??)
    }
}

#[cfg(not(any(windows, target_os = "linux", test)))]
mod system {
    use super::*;
    pub struct Guard;
    pub fn start(_: Proxy) -> Result<(Guard, Box<dyn CliprdrBackend>)> {
        anyhow::bail!("Not available on this system yet")
    }
}

// Tests must not touch the clipboard of the computer they run on.
#[cfg(test)]
mod system {
    use super::*;
    pub struct Guard;
    pub fn start(proxy: Proxy) -> Result<(Guard, Box<dyn CliprdrBackend>)> {
        let backend = tests::Fake::new(proxy);
        *tests::LAST.lock().unwrap() = Some(backend.clone());
        Ok((Guard, Box::new(backend)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Profile, auth, capture, client, layout::Layout};
    use ironrdp_cliprdr::backend::CliprdrBackendFactory;
    use ironrdp_server::{
        CliprdrServerFactory, Credentials, DesktopSize, KeyboardEvent, MouseEvent, RdpServer,
        RdpServerInputHandler, ServerEvent, ServerEventSender,
    };
    const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;

    /// A computer with a clipboard, on either side.
    #[derive(Clone, Debug)]
    pub struct Fake {
        proxy: Arc<Mutex<Box<dyn ClipboardMessageProxy>>>,
        text: Arc<Mutex<Vec<u8>>>,
        offers: Arc<Mutex<usize>>,
        asked: Arc<Mutex<usize>>,
        pasted: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
    }
    pub static LAST: Mutex<Option<Fake>> = Mutex::new(None);
    ironrdp_core::impl_as_any!(Fake);

    impl Fake {
        pub fn new(proxy: impl ClipboardMessageProxy + 'static) -> Self {
            Self {
                proxy: Arc::new(Mutex::new(Box::new(proxy))),
                text: Arc::default(),
                offers: Arc::default(),
                asked: Arc::default(),
                pasted: Arc::default(),
            }
        }
        fn send(&self, message: ClipboardMessage) {
            self.proxy.lock().unwrap().send_clipboard_message(message);
        }
        fn copy(&self, text: &[u8]) {
            *self.text.lock().unwrap() = text.to_vec();
            self.offer();
        }
        fn offer(&self) {
            let formats = vec![ClipboardFormat::new(TEXT)];
            self.send(ClipboardMessage::SendInitiateCopy(formats));
        }
        fn paste(&self) {
            self.send(ClipboardMessage::SendInitiatePaste(TEXT));
        }
        fn offers(&self) -> usize {
            *self.offers.lock().unwrap()
        }
        fn pasted(&self) -> Option<Option<Vec<u8>>> {
            self.pasted.lock().unwrap().pop()
        }
    }

    impl CliprdrBackend for Fake {
        fn temporary_directory(&self) -> &str {
            ".cliprdr"
        }
        fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
            ClipboardGeneralCapabilityFlags::empty()
        }
        fn on_ready(&mut self) {}
        fn on_request_format_list(&mut self) {
            self.offer();
        }
        fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
        fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
            assert_eq!(formats.len(), 1);
            *self.offers.lock().unwrap() += 1;
        }
        fn on_format_data_request(&mut self, request: FormatDataRequest) {
            assert_eq!(request.format, TEXT);
            *self.asked.lock().unwrap() += 1;
            let text = self.text.lock().unwrap().clone();
            self.send(ClipboardMessage::SendFormatData(
                FormatDataResponse::new_data(text),
            ));
        }
        fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
            let data = (!response.is_error()).then(|| response.data().to_vec());
            self.pasted.lock().unwrap().push(data);
        }
        fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
        fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
        fn on_lock(&mut self, _: LockDataId) {}
        fn on_unlock(&mut self, _: LockDataId) {}
    }

    #[test]
    fn copies_that_cross_do_not_wait_for_each_other() {
        let local = Fake::new(ToServer(None));
        let mut between = Between {
            channel: Arc::default(),
            system: Box::new(local.clone()),
            lists: Lists::default(),
        };
        let text = [ClipboardFormat::new(TEXT)];
        // Connecting: the server's list comes before ours has gone out.
        between.lists.asked = Some(Instant::now());
        between.on_remote_copy(&text);
        between.deliver();
        assert_eq!(local.offers(), 0);
        between.lists.local(&text);
        between.deliver();
        assert_eq!(local.offers(), 0);
        // And here it comes before the server has confirmed ours.
        between.on_remote_copy(&text);
        between.deliver();
        assert_eq!(local.offers(), 0);
        between.on_format_list_response(true);
        between.on_remote_copy(&text);
        between.deliver();
        assert_eq!(local.offers(), 1);
        // There is nothing on offer here, or the server never confirms.
        between.lists.asked = Some(Instant::now());
        between.on_remote_copy(&text);
        between.lists.local(&[]);
        between.deliver();
        assert_eq!(local.offers(), 2);
        let long_ago = Instant::now().checked_sub(Duration::from_secs(6));
        between.lists.offered.push_back(long_ago);
        between.on_remote_copy(&text);
        between.deliver();
        assert_eq!(local.offers(), 3);
    }

    #[derive(Debug)]
    struct ToServer(Option<UnboundedSender<ServerEvent>>);
    impl ClipboardMessageProxy for ToServer {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            if let Some(sender) = &self.0 {
                let _ = sender.send(ServerEvent::Clipboard(message));
            }
        }
    }
    struct Factory(Fake);
    impl CliprdrBackendFactory for Factory {
        fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
            Box::new(self.0.clone())
        }
    }
    impl ServerEventSender for Factory {
        fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
            *self.0.proxy.lock().unwrap() = Box::new(ToServer(Some(sender)));
        }
    }
    impl CliprdrServerFactory for Factory {}

    struct Keys(UnboundedSender<()>);
    impl RdpServerInputHandler for Keys {
        fn keyboard(&mut self, _: KeyboardEvent) {
            let _ = self.0.send(());
        }
        fn mouse(&mut self, _: MouseEvent) {}
    }

    async fn until(
        session: &mut client::Session,
        mut done: impl FnMut() -> bool,
    ) -> Vec<&'static str> {
        let mut notices = Vec::new();
        let run = async {
            while !done() {
                tokio::select! {
                    outputs = session.read() => {
                        let outputs = outputs.unwrap();
                        session.outputs(outputs).await.unwrap();
                    }
                    _ = tokio::time::sleep(Duration::from_millis(2)) => {}
                }
                notices.extend(session.clipboard().await.unwrap());
            }
        };
        tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .unwrap();
        notices
    }

    // One after the other: `LAST` is shared.
    #[tokio::test]
    async fn both_ways_over_the_wire() {
        Box::pin(on_the_old_path()).await;
        Box::pin(beside_the_graphics_channel()).await;
    }

    async fn on_the_old_path() {
        let id = auth::identity().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (width, height) = (640, 384);
        let (_frames, frames) =
            tokio::sync::watch::channel(Arc::new(vec![200; width * height * 4]));
        let size = DesktopSize {
            width: width as u16,
            height: height as u16,
        };
        let display = capture::Display {
            layout: Layout::new(size),
            max_kbps: None,
            source: capture::Source::Test(frames, (size.width, size.height)),
            profile: Profile::Native,
            bytes: Arc::default(),
            metrics: Arc::default(),
            started: Arc::default(),
            refresh: Arc::default(),
        };
        let remote = Fake::new(ToServer(None));
        let (typed, mut keys) = unbounded_channel();
        let mut server = RdpServer::builder()
            .with_addr(address)
            .with_hybrid(id.tls.clone(), id.key.clone())
            .with_input_handler(Keys(typed))
            .with_display_handler(display)
            .with_cliprdr_factory(Some(Box::new(Factory(remote.clone()))))
            .build();
        server.set_credentials(Some(Credentials {
            username: "alex".into(),
            password: "secret".into(),
            domain: None,
        }));
        let serve = async {
            let (tcp, _) = listener.accept().await.unwrap();
            let _ = server.run_connection(tcp).await;
        };
        let view = async {
            let options = client::Options {
                host: "127.0.0.1".into(),
                port: address.port(),
                user: "alex".into(),
                domain: None,
                pin: Some(id.pin),
                profile: Profile::Native,
                password: "secret".into(),
                clipboard: true,
                sound: false,
                udp: false,
            };
            let mut session = Box::pin(client::connect(options)).await.unwrap();
            let local = LAST.lock().unwrap().take().unwrap();
            let utf16 = |s: &str| -> Vec<u8> {
                let units = s.encode_utf16().chain([0]);
                units.flat_map(u16::to_le_bytes).collect()
            };
            // What was copied before the connection is on offer as well.
            until(&mut session, || remote.offers() > 0).await;
            // Copying alone sends no text.
            let text = utf16("سلام\r\nHello 🌊\r\n");
            local.copy(&text);
            until(&mut session, || remote.offers() > 1).await;
            assert!(remote.pasted().is_none());
            remote.paste();
            until(&mut session, || !remote.pasted.lock().unwrap().is_empty()).await;
            assert_eq!(remote.pasted(), Some(Some(text.clone())));

            remote.copy(&text);
            until(&mut session, || local.offers() > 0).await;
            local.paste();
            until(&mut session, || !local.pasted.lock().unwrap().is_empty()).await;
            let here = with_lines(units(&text), cfg!(windows));
            assert_eq!(local.pasted(), Some(Some(here)));

            // Large, both ways at once and with a copy in the middle. Keys do
            // not wait for the end.
            let mut large: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
            large.extend([0, 0]);
            *local.text.lock().unwrap() = large.clone();
            let before = *local.asked.lock().unwrap();
            remote.paste();
            until(&mut session, || *local.asked.lock().unwrap() > before).await;
            for _ in 0..3 {
                session.clipboard().await.unwrap();
            }
            use ironrdp_input::{Operation, Scancode};
            let key = Operation::KeyPressed(Scancode::from_u16(30));
            session.send(Some(vec![key])).await.unwrap();
            until(&mut session, || keys.try_recv().is_ok()).await;
            assert!(remote.pasted().is_none());
            let before = local.offers();
            remote.copy(&large);
            until(&mut session, || local.offers() > before).await;
            local.paste();
            until(&mut session, || {
                !remote.pasted.lock().unwrap().is_empty()
                    && !local.pasted.lock().unwrap().is_empty()
            })
            .await;
            assert!(remote.pasted() == Some(Some(large.clone())));
            assert!(local.pasted() == Some(Some(large)));

            // Too large: refused with a reason, and the session goes on.
            *local.text.lock().unwrap() = vec![7; LIMIT + 2];
            remote.paste();
            let notices = until(&mut session, || !remote.pasted.lock().unwrap().is_empty()).await;
            assert_eq!(notices, [TOO_BIG]);
            assert_eq!(remote.pasted(), Some(None));

            // A new desktop size keeps the channel.
            while !session.resize(400, 240).await.unwrap() {
                let outputs = session.read().await.unwrap();
                session.outputs(outputs).await.unwrap();
            }
            while session.image.width() != 400 {
                let outputs = session.read().await.unwrap();
                session.outputs(outputs).await.unwrap();
            }
            let text = utf16("after");
            *local.text.lock().unwrap() = text.clone();
            remote.paste();
            until(&mut session, || !remote.pasted.lock().unwrap().is_empty()).await;
            assert_eq!(remote.pasted(), Some(Some(text)));
        };
        tokio::select! {
            _ = serve => panic!("The server ended the session"),
            () = view => {}
        }
    }

    /// The same with the desktop on the graphics channel and on UDP.
    async fn beside_the_graphics_channel() {
        use crate::gfx_tests::{Desktop, arrived, options, server};
        let id = auth::identity().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let remote = Fake::new(ToServer(None));
        let clipboard = Box::new(Factory(remote.clone()));
        let mut server = server(at, at, &Desktop::default(), &id, Some(clipboard), None);
        let serve = async {
            let (tcp, _) = listener.accept().await.unwrap();
            let _ = server.run_connection(tcp).await;
        };
        let view = async {
            let mut options = options(at.port(), &id, true);
            options.clipboard = true;
            let mut session = Box::pin(client::connect(options)).await.unwrap();
            let local = LAST.lock().unwrap().take().unwrap();
            // Three megabytes each way while the picture arrives.
            let mut large: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
            large.extend([0, 0]);
            *local.text.lock().unwrap() = large.clone();
            until(&mut session, || remote.offers() > 0).await;
            remote.paste();
            until(&mut session, || !remote.pasted.lock().unwrap().is_empty()).await;
            assert!(remote.pasted() == Some(Some(large.clone())));
            remote.copy(&large);
            until(&mut session, || local.offers() > 0).await;
            local.paste();
            until(&mut session, || !local.pasted.lock().unwrap().is_empty()).await;
            assert!(local.pasted() == Some(Some(large)));
            let video = client::tested_h264().is_some();
            while !arrived(session.image.data(), video) {
                let outputs = session.read().await.unwrap();
                session.outputs(outputs).await.unwrap();
            }
            assert!(session.over_udp());
        };
        tokio::select! {
            _ = serve => panic!("The server ended the session"),
            done = tokio::time::timeout(Duration::from_secs(60), view) => done.unwrap(),
        }
    }

    #[test]
    fn large_data_is_refused_with_a_reason() {
        let data = |size| checked(FormatDataResponse::new_data(vec![65; size]), false, false);
        assert!(matches!(data(LIMIT), (d, None) if d.data().len() == LIMIT));
        assert!(matches!(data(LIMIT + 1), (d, Some(TOO_BIG)) if d.is_error()));
    }

    #[test]
    fn line_ends_and_emoji_on_both_sides() {
        let bytes = |s: &str| -> Vec<u8> {
            let units = s.encode_utf16().chain([0]);
            units.flat_map(u16::to_le_bytes).collect()
        };
        let mixed = "سلام\r\nb\nc\rd\n\n🌊";
        let crlf = "سلام\r\nb\r\nc\rd\r\n\r\n🌊";
        let lf = "سلام\nb\nc\rd\n\n🌊";
        assert_eq!(outgoing(&bytes(mixed), false), (bytes(crlf), false));
        assert_eq!(outgoing(&bytes("a\r\nb"), true), (bytes("a\nb"), false));
        let replaced = bytes(&lf.replace('🌊', "\u{fffd}"));
        assert_eq!(outgoing(&bytes(mixed), true), (replaced, true));
        let here = if cfg!(windows) { crlf } else { lf };
        assert_eq!(incoming(&bytes(mixed), false), bytes(here));
        // What xrdp 0.9 makes of emoji, with its zeros at the end.
        let mut cut: Vec<u8> = Vec::new();
        for c in "سلام 🌊🇵🇸🤝🏽 ﷲ".chars() {
            cut.extend((c as u32 as u16).to_le_bytes());
        }
        cut.extend([0; 6]);
        assert_eq!(incoming(&cut, true), bytes("سلام 🌊🇵🇸🤝🏽 ﷲ"));
        assert_eq!(incoming(&[], true), [0, 0]);
        assert_eq!(incoming(&[65], false), [0, 0]);
        // Pictures are not text.
        let picture = FormatDataResponse::new_data(vec![10, 0, 0, 0, 1]);
        assert_eq!(checked(picture.clone(), false, false).0, picture);
        // Room for the file header that an old xrdp counts wrongly.
        let (padded, notice) = checked(picture.clone(), false, true);
        assert_eq!(padded.data().len(), picture.data().len() + 14);
        assert!(padded.data().starts_with(picture.data()) && notice.is_none());
    }

    #[test]
    fn messages_go_out_in_order_and_in_whole_packets() {
        // TPKT, X.224 and MCS headers as they are on the wire.
        let packet = |channel: u16, size: usize, fill: u8| {
            let [high, low] = (size as u16).to_be_bytes();
            let mut packet = vec![3, 0, high, low, 2, 0xf0, 0x80, 0x64, 0, 6];
            packet.extend(channel.to_be_bytes());
            packet.resize(size, fill);
            packet
        };
        let mut queue = Queue {
            channel: Some(1005),
            ..Default::default()
        };
        // Nothing is under way: packets take the direct route.
        assert!(!queue.takes(&packet(1005, 50, 1)));
        assert!(queue.part().is_none());
        for i in 0..30 {
            queue.bytes.extend(packet(1005, 1600, i));
        }
        assert!(queue.takes(&packet(1005, 40, 99)));
        assert!(!queue.takes(&packet(1004, 50, 1)));
        assert!(!queue.takes(b"\x03"));
        let mut sizes = Vec::new();
        let mut all = Vec::new();
        while let Some(part) = queue.part().map(<[u8]>::to_vec) {
            sizes.push(part.len());
            queue.wrote(part.len(), Duration::ZERO);
            all.extend(part);
        }
        assert_eq!(sizes, [16000, 16000, 16040]);
        assert!(all.ends_with(&[99; 28]) && queue.bytes.is_empty());
        // One packet above the size of a part goes alone.
        queue.bytes = [packet(1005, 20000, 1), packet(1005, 30, 2)].concat();
        assert_eq!(queue.part().unwrap().len(), 20000);
        // After a slow write the others come first.
        queue.wrote(20000, Duration::from_secs(5));
        assert!(queue.part().is_none());
    }
}
