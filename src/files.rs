//! Files over the shared clipboard, both ways, with no parts of any system: the
//! viewer, the phone and the host each open the files their own way. A
//! clipboard backend offers `CAPABILITIES` and passes on the file list and the
//! two file content events. Names and contents are never logged.
use ironrdp_cliprdr::{
    backend::ClipboardMessage,
    is_windows_device_name,
    pdu::{
        ClipboardFileAttributes, ClipboardGeneralCapabilityFlags, FileContentsFlags,
        FileContentsRequest, FileContentsResponse, FileDescriptor,
    },
};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    time::{Duration, Instant},
};

/// Without these the other side neither offers nor hands out files.
pub const CAPABILITIES: ClipboardGeneralCapabilityFlags =
    ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
        .union(ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS)
        .union(ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED);

/// The most handed out at once.
const PIECE: u32 = 1 << 20;
/// Asked for at first and at least. A piece on its way holds up everything
/// behind it, on a slow line also the keys, so it grows only while it is quick.
const FIRST: u32 = 64 << 10;
const LEAST: u32 = 16 << 10;
/// Quicker than this, the next piece is larger; slower than that, smaller.
const QUICK: Duration = Duration::from_millis(250);
const SLOW: Duration = Duration::from_millis(800);
/// A path in the list, in UTF-16 units.
const PATH: usize = 259;

/// A name from the other computer (or from an app here) that is only a name:
/// no folders, nothing a file system or Windows reads as something else.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        // Controls, and the marks that make a name read in another order.
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        return "file".into();
    }
    let (stem, ending) = split(clean);
    // Linux and Android take 255 bytes; leave room for a number and more.
    let ending = cut(ending, 20);
    let stem = cut(stem, 180 - ending.len());
    let device = if is_windows_device_name(clean) {
        "_"
    } else {
        ""
    };
    format!("{device}{stem}{ending}")
}

/// For names inside a copied folder, where hidden files belong to the whole.
fn inner_name(name: &str) -> String {
    let dot = if name.starts_with('.') { "." } else { "" };
    format!("{dot}{}", safe_name(name))
}

/// Before the last dot, and from it on.
fn split(name: &str) -> (&str, &str) {
    name.split_at(name.rfind('.').filter(|at| *at > 0).unwrap_or(name.len()))
}

fn cut(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes)]
}

/// Two files of one folder must not end up as one.
fn unique(folder: &str, name: String, taken: &mut HashSet<String>) -> String {
    let (stem, ending) = split(&name);
    let mut next = name.clone();
    let mut number = 1;
    while !taken.insert(format!("{folder}\\{next}").to_lowercase()) {
        number += 1;
        next = format!("{stem} ({number}){ending}");
    }
    next
}

type Open = Box<dyn Fn() -> io::Result<File> + Send>;

/// A file or folder for `Outgoing::offer_tree`.
pub struct Entry {
    /// From the folder it was copied in, that one left out.
    pub path: Vec<String>,
    /// Its size and how to open it. `None`: a folder.
    pub file: Option<(u64, Open)>,
}

/// The files this side has on the clipboard. Read piece by piece when asked.
#[derive(Default)]
pub struct Outgoing(Vec<Option<(Open, u64)>>);

impl Outgoing {
    /// Replaces what was offered before. Send the message to the channel.
    pub fn offer(&mut self, files: Vec<(String, File)>) -> io::Result<ClipboardMessage> {
        self.0.clear();
        let mut entries = Vec::new();
        for (name, file) in files {
            let size = file.metadata()?.len();
            entries.push(Entry {
                path: vec![safe_name(&name)],
                file: Some((size, Box::new(move || file.try_clone()))),
            });
        }
        Ok(self.offer_tree(entries))
    }

    /// The same with folders, each before what is in it. A file is opened only
    /// while a piece of it is read. Paths too long for the list are left out.
    pub fn offer_tree(&mut self, entries: Vec<Entry>) -> ClipboardMessage {
        let mut taken = HashSet::new();
        let mut list = Vec::new();
        self.0.clear();
        for Entry { path, file } in entries {
            let Some((last, above)) = path.split_last() else {
                continue;
            };
            let above: Vec<String> = above.iter().map(|n| inner_name(n)).collect();
            let above = above.join("\\");
            let mut name = inner_name(last);
            if file.is_some() {
                name = unique(&above, name, &mut taken);
            } else if !taken.insert(format!("{above}\\{name}").to_lowercase()) {
                continue;
            }
            if above.encode_utf16().count() + 1 + name.encode_utf16().count() > PATH {
                continue;
            }
            let mut entry = FileDescriptor::new(name);
            if !above.is_empty() {
                entry = entry.with_relative_path(above);
            }
            list.push(match &file {
                None => entry.with_attributes(ClipboardFileAttributes::DIRECTORY),
                Some((size, _)) => entry
                    .with_attributes(ClipboardFileAttributes::NORMAL)
                    .with_file_size(*size),
            });
            self.0.push(file.map(|(size, open)| (open, size)));
        }
        ClipboardMessage::SendInitiateFileCopy(list)
    }

    /// For `on_file_contents_request`.
    pub fn answer(&self, request: &FileContentsRequest) -> ClipboardMessage {
        let id = request.stream_id;
        let response = self
            .read(request)
            .unwrap_or_else(|_| FileContentsResponse::new_error(id));
        ClipboardMessage::SendFileContentsResponse(response)
    }

    fn read(&self, request: &FileContentsRequest) -> io::Result<FileContentsResponse<'static>> {
        let index = usize::try_from(request.index).map_err(io::Error::other)?;
        let known = self.0.get(index).and_then(Option::as_ref);
        let (open, size) = known.ok_or(io::ErrorKind::NotFound)?;
        let size = *size;
        if request.flags.contains(FileContentsFlags::SIZE) {
            return Ok(FileContentsResponse::new_size_response(
                request.stream_id,
                size,
            ));
        }
        let left = size.saturating_sub(request.position);
        let length = u64::from(request.requested_size.min(PIECE)).min(left);
        let mut data = Vec::with_capacity(length as usize);
        let mut file = open()?;
        file.seek(SeekFrom::Start(request.position))?;
        file.take(length).read_to_end(&mut data)?;
        Ok(FileContentsResponse::new_data_response(
            request.stream_id,
            data,
        ))
    }
}

/// One file the other computer has on its clipboard.
#[derive(Debug, Clone, PartialEq)]
pub struct Offered {
    pub name: String,
    pub size: Option<u64>,
    index: i32,
}

/// For `on_remote_file_list`. Folders are left out, the files in them stay and
/// arrive side by side: for a place without folders. Else `offered_tree`.
pub fn offered(list: &[FileDescriptor]) -> Vec<Offered> {
    let mut taken = HashSet::new();
    let folder = ClipboardFileAttributes::DIRECTORY;
    (0..)
        .zip(list)
        .filter(|(_, f)| !f.attributes.is_some_and(|a| a.contains(folder)))
        .map(|(index, f)| Offered {
            name: unique("", safe_name(&f.name), &mut taken),
            size: f.file_size,
            index,
        })
        .collect()
}

/// The same with its folders: safe paths, `None` for a folder. The folders a
/// file is in may be missing from the list.
pub fn offered_tree(list: &[FileDescriptor]) -> Vec<(Vec<String>, Option<Offered>)> {
    let mut taken = HashSet::new();
    let folder = ClipboardFileAttributes::DIRECTORY;
    (0..)
        .zip(list)
        .map(|(index, f)| {
            let above = f.relative_path.as_deref().unwrap_or_default();
            let mut path: Vec<String> = Vec::new();
            for name in above.split(['/', '\\']).filter(|n| !n.is_empty()) {
                let first = path.is_empty();
                path.push(if first { safe_name } else { inner_name }(name));
            }
            let name = if path.is_empty() {
                safe_name
            } else {
                inner_name
            }(&f.name);
            let above = path.join("\\");
            if f.attributes.is_some_and(|a| a.contains(folder)) {
                taken.insert(format!("{above}\\{name}").to_lowercase());
                path.push(name);
                return (path, None);
            }
            let name = unique(&above, name, &mut taken);
            path.push(name.clone());
            let size = f.file_size;
            (path, Some(Offered { name, size, index }))
        })
        .collect()
}

/// Fetching one offered file into `out`.
pub struct Download<W> {
    out: W,
    index: i32,
    stream: u32,
    at: u64,
    size: Option<u64>,
    piece: u32,
    since: Instant,
}

impl<W: Write> Download<W> {
    /// `stream` must differ from that of the download before.
    pub fn new(file: &Offered, stream: u32, out: W) -> Self {
        Self {
            out,
            index: file.index,
            stream,
            at: 0,
            size: file.size,
            piece: FIRST,
            since: Instant::now(),
        }
    }

    /// Bytes written so far.
    pub fn done(&self) -> u64 {
        self.at
    }

    /// What to send next. `None`: all of it is in `out`.
    pub fn request(&self) -> Option<ClipboardMessage> {
        let (flags, requested_size) = match self.size {
            None => (FileContentsFlags::SIZE, 8),
            Some(size) if self.at >= size => return None,
            Some(size) => {
                let length = (size - self.at).min(self.piece.into());
                (FileContentsFlags::RANGE, length as u32)
            }
        };
        Some(ClipboardMessage::SendFileContentsRequest(
            FileContentsRequest {
                stream_id: self.stream,
                index: self.index,
                flags,
                position: self.at,
                requested_size,
                data_id: None,
            },
        ))
    }

    /// For `on_file_contents_response`. False: it answers something else.
    /// After an error the file is incomplete and the download over.
    pub fn take(&mut self, response: &FileContentsResponse<'_>) -> io::Result<bool> {
        if response.stream_id() != self.stream {
            return Ok(false);
        }
        if response.is_error() {
            return Err(io::Error::other(
                "the other computer did not hand out the file",
            ));
        }
        let took = self.since.elapsed();
        self.since = Instant::now();
        let Some(size) = self.size else {
            self.size = Some(response.data_as_size().map_err(io::Error::other)?);
            return Ok(true);
        };
        let data = response.data();
        // More than asked for, or nothing before the end: not the file.
        if data.is_empty() || data.len() as u64 > (size - self.at).min(self.piece.into()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a piece of the wrong size",
            ));
        }
        self.out.write_all(data)?;
        self.at += data.len() as u64;
        if took < QUICK {
            self.piece = (self.piece * 2).min(PIECE);
        } else if took > SLOW {
            self.piece = (self.piece / 2).max(LEAST);
        }
        Ok(true)
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_outside_are_only_names() {
        for (given, safe) in [
            ("..\\..\\Windows\\a.txt", "a.txt"),
            ("/etc/passwd", "passwd"),
            ("..", "file"),
            (".profile", "profile"),
            ("a:b?.txt. ", "a_b_.txt"),
            ("photo\u{202e}gpj.exe\n", "photogpj.exe"),
            ("CON.txt", "_CON.txt"),
        ] {
            assert_eq!(safe_name(given), safe, "{given:?}");
        }
        let long = safe_name(&format!("{}.jpeg", "ع".repeat(300)));
        assert!(long.len() <= 180 && long.ends_with("ع.jpeg"));
        let mut taken = HashSet::new();
        assert_eq!(unique("", "a.txt".into(), &mut taken), "a.txt");
        assert_eq!(unique("", "A.txt".into(), &mut taken), "A (2).txt");
    }

    #[test]
    fn folders_keep_their_shape_and_stay_inside() {
        let entry = |path: &str, file: bool| Entry {
            path: path.split('/').map(Into::into).collect(),
            file: file.then(|| (3, Box::new(|| Err(io::ErrorKind::NotFound.into())) as Open)),
        };
        let mut here = Outgoing::default();
        let long = ["x".repeat(170), "y".repeat(170)].join("/");
        let message = here.offer_tree(vec![
            entry("My.App", false),
            entry("My.App/.git", false),
            entry("My.App/.git/config", true),
            entry(&long, true),
            entry("My.App/a:b", true),
            entry("My.App/a?b", true),
        ]);
        let ClipboardMessage::SendInitiateFileCopy(mut list) = message else {
            panic!("no list")
        };
        let hostile = FileDescriptor::new("..").with_relative_path("..\\..\\/.ssh");
        list.push(hostile);
        let got: Vec<_> = offered_tree(&list)
            .into_iter()
            .map(|(path, file)| (path.join("/"), file.map(|f| f.index)))
            .collect();
        let expected = [
            ("My.App", None),
            ("My.App/.git", None),
            ("My.App/.git/config", Some(2)),
            ("My.App/a_b", Some(3)),
            ("My.App/a_b (2)", Some(4)),
            ("file/.file/.ssh/.file", Some(5)),
        ];
        assert_eq!(got, expected.map(|(p, i)| (p.to_owned(), i)));
        assert_eq!(here.0.len(), 5);
    }

    #[test]
    fn a_file_arrives_in_pieces_and_wrong_ones_are_refused() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!("breeze-files-{}", std::process::id()));
        let content: Vec<u8> = (0..PIECE * 2 + 5).map(|i| (i / 7) as u8).collect();
        std::fs::write(&path, &content)?;
        let mut here = Outgoing::default();
        let ClipboardMessage::SendInitiateFileCopy(list) =
            here.offer(vec![("x/y.bin".into(), File::open(&path)?)])?
        else {
            panic!("no list")
        };
        std::fs::remove_file(&path)?;
        let mut file = offered(&list).remove(0);
        assert_eq!(
            (file.name.as_str(), file.size),
            ("y.bin", Some(content.len() as u64))
        );
        // As if the list had no size: it is asked for first.
        file.size = None;

        let mut download = Download::new(&file, 7, Vec::new());
        while let Some(ClipboardMessage::SendFileContentsRequest(request)) = download.request() {
            let ClipboardMessage::SendFileContentsResponse(response) = here.answer(&request) else {
                panic!("no answer")
            };
            assert!(download.take(&response)?);
        }
        assert_eq!(download.into_inner(), content);

        let mut download = Download::new(
            &Offered {
                size: Some(3),
                ..file
            },
            8,
            Vec::new(),
        );
        assert!(!download.take(&FileContentsResponse::new_data_response(7, vec![0]))?);
        assert!(
            download
                .take(&FileContentsResponse::new_data_response(8, vec![0; 4]))
                .is_err()
        );
        assert!(download.take(&FileContentsResponse::new_error(8)).is_err());
        Ok(())
    }
}

/// Both ends of a real clipboard channel, in one process.
#[cfg(test)]
mod channel_tests {
    use super::*;
    use ironrdp_cliprdr::{
        CliprdrClient, CliprdrServer,
        backend::CliprdrBackend,
        pdu::{
            ClipboardFormat, ClipboardFormatId, ClipboardFormatName, FormatDataRequest,
            FormatDataResponse, LockDataId,
        },
    };
    use ironrdp_svc::{SvcMessage, SvcProcessor};
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    enum Seen {
        WantsList,
        Copy(Option<ClipboardFormatId>),
        List(Vec<FileDescriptor>),
        Request(FileContentsRequest),
        Response(FileContentsResponse<'static>),
    }

    #[derive(Debug, Default, Clone)]
    struct End(Arc<Mutex<Vec<Seen>>>);
    ironrdp_core::impl_as_any!(End);

    impl End {
        fn saw(&self, what: Seen) {
            self.0.lock().unwrap().push(what);
        }
    }

    impl CliprdrBackend for End {
        fn temporary_directory(&self) -> &str {
            ".cliprdr"
        }
        fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
            CAPABILITIES
        }
        fn on_ready(&mut self) {}
        fn on_request_format_list(&mut self) {
            self.saw(Seen::WantsList);
        }
        fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
        fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
            let list = |f: &&ClipboardFormat| {
                f.name
                    .as_ref()
                    .is_some_and(|n| n.value() == ClipboardFormatName::FILE_LIST.value())
            };
            self.saw(Seen::Copy(formats.iter().find(list).map(|f| f.id)));
        }
        fn on_format_data_request(&mut self, _: FormatDataRequest) {}
        fn on_format_data_response(&mut self, _: FormatDataResponse<'_>) {}
        fn on_remote_file_list(&mut self, files: &[FileDescriptor], _: Option<u32>) {
            self.saw(Seen::List(files.to_vec()));
        }
        fn on_file_contents_request(&mut self, request: FileContentsRequest) {
            self.saw(Seen::Request(request));
        }
        fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
            let id = response.stream_id();
            self.saw(Seen::Response(if response.is_error() {
                FileContentsResponse::new_error(id)
            } else {
                FileContentsResponse::new_data_response(id, response.data().to_vec())
            }));
        }
        fn on_lock(&mut self, _: LockDataId) {}
        fn on_unlock(&mut self, _: LockDataId) {}
    }

    struct Pair {
        client: CliprdrClient,
        server: CliprdrServer,
        here: End,
        there: End,
    }

    impl Pair {
        /// Hands packets over until both sides are quiet.
        fn deliver(&mut self, mut packets: Vec<SvcMessage>, mut to_server: bool) {
            while !packets.is_empty() {
                let mut back = Vec::new();
                for packet in packets {
                    let bytes = packet.encode_unframed_pdu().unwrap();
                    back.extend(if to_server {
                        self.server.process(&bytes).unwrap()
                    } else {
                        self.client.process(&bytes).unwrap()
                    });
                }
                packets = back;
                to_server = !to_server;
            }
        }
    }

    fn seen(end: &End) -> Vec<Seen> {
        std::mem::take(&mut end.0.lock().unwrap())
    }

    /// `from_client`: which way the file goes.
    fn copy(pair: &mut Pair, from_client: bool, content: &[u8]) {
        let path = std::env::temp_dir().join(format!(
            "breeze-channel-{}-{from_client}",
            std::process::id()
        ));
        std::fs::write(&path, content).unwrap();
        let mut outgoing = Outgoing::default();
        let file = File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let Ok(ClipboardMessage::SendInitiateFileCopy(list)) =
            outgoing.offer(vec![("Ünï 📷.bin".into(), file)])
        else {
            panic!("no list")
        };
        let packets = if from_client {
            pair.client.initiate_file_copy(list).unwrap().into()
        } else {
            pair.server.initiate_file_copy(list).unwrap().into()
        };
        pair.deliver(packets, from_client);

        let (source, taker) = if from_client {
            (pair.here.clone(), pair.there.clone())
        } else {
            (pair.there.clone(), pair.here.clone())
        };
        let Some(Seen::Copy(Some(format))) = seen(&taker).pop() else {
            panic!("no file list on offer")
        };
        let packets = if from_client {
            pair.server.initiate_paste(format).unwrap().into()
        } else {
            pair.client.initiate_paste(format).unwrap().into()
        };
        pair.deliver(packets, !from_client);
        let Some(Seen::List(list)) = seen(&taker).pop() else {
            panic!("no list arrived")
        };
        let files = offered(&list);
        assert_eq!(files[0].name, "Ünï 📷.bin");

        let mut download = Download::new(&files[0], 1, Vec::new());
        while let Some(ClipboardMessage::SendFileContentsRequest(request)) = download.request() {
            let packets = if from_client {
                pair.server.request_file_contents(request).unwrap().into()
            } else {
                pair.client.request_file_contents(request).unwrap().into()
            };
            pair.deliver(packets, !from_client);
            let Some(Seen::Request(request)) = seen(&source).pop() else {
                panic!("not asked for")
            };
            let ClipboardMessage::SendFileContentsResponse(response) = outgoing.answer(&request)
            else {
                panic!("no answer")
            };
            let packets = if from_client {
                pair.client.submit_file_contents(response).unwrap().into()
            } else {
                pair.server.submit_file_contents(response).unwrap().into()
            };
            pair.deliver(packets, from_client);
            let Some(Seen::Response(response)) = seen(&taker).pop() else {
                panic!("nothing came back")
            };
            assert!(download.take(&response).unwrap());
        }
        assert!(download.into_inner() == content);
    }

    #[test]
    fn files_cross_the_channel_both_ways() {
        let (here, there) = (End::default(), End::default());
        let mut pair = Pair {
            client: CliprdrClient::new(Box::new(here.clone())),
            server: CliprdrServer::new(Box::new(there.clone())),
            here,
            there,
        };
        let start = pair.server.start().unwrap();
        pair.deliver(start, false);
        assert!(matches!(seen(&pair.here)[..], [Seen::WantsList]));
        let first = pair.client.initiate_copy(&[]).unwrap().into();
        pair.deliver(first, true);
        seen(&pair.there);
        let content: Vec<u8> = (0..PIECE + 77).map(|i| (i % 251) as u8).collect();
        copy(&mut pair, true, &content);
        copy(&mut pair, false, &content[..1000]);
        copy(&mut pair, true, b"");
    }
}
