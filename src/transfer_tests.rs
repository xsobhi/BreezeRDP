//! A computer with real files, to try the viewer against by hand:
//! `FILES=<folder> cargo test serve_files -- --ignored --nocapture`.
//! It hands out what is in `<folder>/give` each time a file `<folder>/offer`
//! appears, and puts what the viewer copies into `<folder>/got`.
use crate::{
    auth,
    files::{CAPABILITIES, Download, Offered, Outgoing, offered},
    gfx_tests::{Desktop, server},
};
use ironrdp_cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory},
    pdu::*,
};
use ironrdp_server::{CliprdrServerFactory, ServerEvent, ServerEventSender};
use std::{
    collections::VecDeque,
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Default)]
struct State {
    sender: Option<UnboundedSender<ServerEvent>>,
    give: Outgoing,
    wanted: VecDeque<Offered>,
    now: Option<Download<File>>,
    stream: u32,
}

#[derive(Clone)]
struct Files(PathBuf, Arc<Mutex<State>>);
ironrdp_core::impl_as_any!(Files);

impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Files")
    }
}

impl State {
    fn send(&self, message: ClipboardMessage) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(ServerEvent::Clipboard(message));
        }
    }
    fn go_on(&mut self, folder: &std::path::Path) {
        loop {
            if let Some(request) = self.now.as_ref().and_then(Download::request) {
                return self.send(request);
            }
            if self.now.take().is_some() {
                println!("GOT");
            }
            let Some(file) = self.wanted.pop_front() else {
                return;
            };
            let to = File::create(folder.join("got").join(&file.name)).unwrap();
            self.stream += 1;
            self.now = Some(Download::new(&file, self.stream, to));
        }
    }
}

impl Files {
    fn offer(&self) {
        let paths = std::fs::read_dir(self.0.join("give")).unwrap();
        let mut paths: Vec<_> = paths.map(|e| e.unwrap().path()).collect();
        paths.sort();
        let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        let files = paths
            .iter()
            .map(|p| (name(p), File::open(p).unwrap()))
            .collect();
        let mut state = self.1.lock().unwrap();
        let mut message = state.give.offer(files).unwrap();
        // As a careless or hostile computer would name them.
        if let ClipboardMessage::SendInitiateFileCopy(list) = &mut message {
            for (file, path) in list.iter_mut().zip(&paths) {
                file.name = name(path);
            }
        }
        state.send(message);
        println!("OFFERED {}", paths.len());
    }
}

impl CliprdrBackend for Files {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        CAPABILITIES
    }
    fn on_ready(&mut self) {
        println!("READY");
    }
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        println!("COPIED {} formats", formats.len());
        let name = ClipboardFormatName::FILE_LIST;
        let files = formats.iter().find(|f| f.name.as_ref() == Some(&name));
        if let Some(files) = files {
            let paste = ClipboardMessage::SendInitiatePaste(files.id);
            self.1.lock().unwrap().send(paste);
        }
    }
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], _: Option<u32>) {
        println!("LIST {}", files.len());
        let mut state = self.1.lock().unwrap();
        state.wanted = offered(files).into();
        state.now = None;
        state.go_on(&self.0);
    }
    fn on_format_data_request(&mut self, _: FormatDataRequest) {}
    fn on_format_data_response(&mut self, _: FormatDataResponse<'_>) {}
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let state = self.1.lock().unwrap();
        state.send(state.give.answer(&request));
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let mut state = self.1.lock().unwrap();
        let taken = state.now.as_mut().map(|now| now.take(&response));
        if matches!(taken, Some(Err(_))) {
            println!("REFUSED");
            state.now = None;
            state.wanted.clear();
        }
        state.go_on(&self.0);
    }
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

impl CliprdrBackendFactory for Files {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(self.clone())
    }
}
impl ServerEventSender for Files {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        self.1.lock().unwrap().sender = Some(sender);
    }
}
impl CliprdrServerFactory for Files {}

#[tokio::test]
#[ignore = "a server to try the viewer against by hand"]
async fn serve_files() {
    let folder = PathBuf::from(std::env::var("FILES").unwrap());
    let id = auth::identity().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let files = Files(folder.clone(), Arc::default());
    let clipboard = Box::new(files.clone());
    let mut server = server(at, at, &Desktop::default(), &id, Some(clipboard), None);
    let pin: String = id.pin.iter().map(|b| format!("{b:02x}")).collect();
    println!("PORT {} PIN {pin}", at.port());
    let watch = async {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if std::fs::remove_file(folder.join("offer")).is_ok() {
                files.offer();
            }
        }
    };
    let serve = async {
        let (tcp, _) = listener.accept().await.unwrap();
        let _ = server.run_connection(tcp).await;
        println!("ENDED");
    };
    tokio::select! {
        () = watch => {}
        () = serve => {}
    }
}
