//! The files behind the shared clipboard on the Linux side: which ones a
//! program here has copied, and the folder for those that come from the client.
use crate::files::{Download, Entry, Offered, offered_tree};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_cliprdr::{
    backend::ClipboardMessage,
    pdu::{FileContentsResponse, FileDescriptor},
};
use std::{
    fs::{self, File},
    io,
    os::unix::{
        ffi::{OsStrExt as _, OsStringExt as _},
        fs::{DirBuilderExt as _, OpenOptionsExt as _},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Files and folders in one copy. The list crosses the line in one piece.
// shortcut: more than this is not offered at all; pack them into an archive.
const MOST: usize = 1000;
/// Left free on the disk.
const SPARE: u64 = 512 << 20;
/// A client that sends nothing for this long has given up.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// Something may still be copied out of the folder when the client goes.
const GRACE: Duration = Duration::from_secs(60);

/// The files of this computer in a text/uri-list.
pub fn listed(list: &[u8]) -> Vec<PathBuf> {
    list.split(|b| *b == b'\n')
        .filter_map(|line| {
            let path = line.trim_ascii().strip_prefix(b"file://")?;
            let path = path.strip_prefix(b"localhost").unwrap_or(path);
            path.starts_with(b"/").then(|| {
                let path = std::ffi::OsString::from_vec(plain(path));
                PathBuf::from(path)
            })
        })
        .collect()
}

/// Undoes %20 and the like.
fn plain(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(byte) = text.get(at) {
        let code = text.get(at + 1..at + 3).filter(|_| *byte == b'%');
        let code = code.and_then(|c| std::str::from_utf8(c).ok());
        match code.and_then(|c| u8::from_str_radix(c, 16).ok()) {
            Some(code) => {
                out.push(code);
                at += 3;
            }
            None => {
                out.push(*byte);
                at += 1;
            }
        }
    }
    out
}

/// One line of a text/uri-list.
fn address(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b.into());
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What to offer when these were copied: regular files and folders that can be
/// read. A link that was copied itself is followed, one inside a folder never.
pub fn walk(tops: Vec<PathBuf>) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for top in tops {
        let name = top.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        // The copied one may be a link; from here on none is.
        if let Ok(real) = top.canonicalize() {
            add(&real, vec![name], &mut entries)?;
        }
    }
    Ok(entries)
}

fn add(path: &Path, name: Vec<String>, entries: &mut Vec<Entry>) -> Result<()> {
    let Ok(info) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    ensure!(entries.len() < MOST, "more than {MOST} files and folders");
    if info.is_file() && open(path).is_ok() {
        let path = path.to_owned();
        entries.push(Entry {
            path: name,
            file: Some((info.len(), Box::new(move || open(&path)))),
        });
    } else if info.is_dir()
        && let Ok(inside) = fs::read_dir(path)
    {
        entries.push(Entry {
            path: name.clone(),
            file: None,
        });
        for next in inside.flatten() {
            let mut name = name.clone();
            name.push(next.file_name().to_string_lossy().into_owned());
            add(&next.path(), name, entries)?;
        }
    }
    Ok(())
}

/// It may have been replaced since it was copied: by a link, or by a pipe,
/// which would keep us waiting.
fn open(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

/// What the client copied, on its way into a folder of its own.
pub struct Fetch {
    /// The next one last.
    todo: Vec<(PathBuf, Offered)>,
    now: Option<Download<File>>,
    stream: u32,
    /// Bytes the disk can still take.
    room: u64,
    last: Instant,
    /// Bytes: here, and all together as far as the client said.
    pub done: u64,
    pub total: u64,
    /// The addresses of what was copied, for the program that pastes.
    pub uris: Vec<String>,
}

impl Fetch {
    /// `stream`: larger than any before.
    pub fn new(list: &[FileDescriptor], folder: &Path, stream: u32) -> Result<Self> {
        ensure!(!list.is_empty(), "nothing in the list");
        let mut fetch = Self {
            todo: Vec::new(),
            now: None,
            stream,
            room: free(folder)?.saturating_sub(SPARE),
            last: Instant::now(),
            done: 0,
            total: 0,
            uris: Vec::new(),
        };
        for (path, file) in offered_tree(list) {
            let uri = address(&folder.join(&path[0]));
            if !fetch.uris.contains(&uri) {
                fetch.uris.push(uri);
            }
            let path = folder.join(path.iter().collect::<PathBuf>());
            private(if file.is_some() {
                path.parent().context("no folder")?
            } else {
                &path
            })?;
            if let Some(file) = file {
                fetch.total = fetch.total.saturating_add(file.size.unwrap_or(0));
                fetch.todo.push((path, file));
            }
        }
        ensure!(fetch.total <= fetch.room, "not enough room on the disk");
        fetch.todo.reverse();
        Ok(fetch)
    }

    /// The next question for the client. `None`: everything is here.
    pub fn next(&mut self) -> Result<Option<ClipboardMessage>> {
        loop {
            if let Some(question) = self.now.as_ref().and_then(Download::request) {
                return Ok(Some(question));
            }
            let Some((path, file)) = self.todo.pop() else {
                return Ok(None);
            };
            self.stream += 1;
            let out = File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            self.now = Some(Download::new(&file, self.stream, out));
        }
    }

    /// False: an answer to something else.
    pub fn take(&mut self, answer: &FileContentsResponse<'_>) -> Result<bool> {
        let Some(now) = &mut self.now else {
            return Ok(false);
        };
        let before = now.done();
        if !now.take(answer)? {
            return Ok(false);
        }
        let new = now.done() - before;
        self.done += new;
        let Some(room) = self.room.checked_sub(new) else {
            bail!("not enough room on the disk");
        };
        (self.room, self.last) = (room, Instant::now());
        Ok(true)
    }

    pub fn stream(&self) -> u32 {
        self.stream
    }

    pub fn stalled(&self) -> bool {
        self.last.elapsed() > PATIENCE
    }
}

fn free(folder: &Path) -> Result<u64> {
    let name = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statvfs(name.as_ptr(), &mut info) };
    ensure!(done == 0, io::Error::last_os_error());
    Ok(info.f_bavail.saturating_mul(info.f_frsize))
}

fn private(folder: &Path) -> io::Result<()> {
    let mut make = fs::DirBuilder::new();
    make.recursive(true).mode(0o700).create(folder)
}

fn home() -> Result<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let cache = cache.filter(|p| p.is_absolute());
    let cache = cache.or_else(|| Some(std::env::home_dir()?.join(".cache")));
    Ok(cache.context("no home folder")?.join("breezerdp/pasted"))
}

/// The folders for what one client pastes, one for each copy.
#[derive(Default)]
pub struct Folders(Vec<PathBuf>);

impl Folders {
    pub fn next(&mut self) -> Result<PathBuf> {
        let home = home()?;
        private(&home)?;
        let name = format!("{}-{:08x}", std::process::id(), rand::random::<u32>());
        let folder = home.join(name);
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        self.0.push(folder.clone());
        Ok(folder)
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let old = std::mem::take(&mut self.0);
        if !old.is_empty() {
            std::thread::spawn(move || {
                std::thread::sleep(GRACE);
                for folder in old {
                    let _ = fs::remove_dir_all(folder);
                }
            });
        }
    }
}

/// Removes what a host that is gone has left behind.
pub fn tidy() {
    let Ok(list) = home().and_then(|h| Ok(fs::read_dir(h)?)) else {
        return;
    };
    for old in list.flatten() {
        let name = old.file_name();
        let number = name.to_str().and_then(|n| n.split_once('-'));
        let number = number.and_then(|(n, _)| n.parse::<u32>().ok());
        let ours = |n| n != std::process::id() && !Path::new(&format!("/proc/{n}")).exists();
        if number.is_some_and(ours) {
            let _ = fs::remove_dir_all(old.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Outgoing;

    #[test]
    fn a_copied_folder_arrives_whole_and_without_its_links() -> Result<()> {
        let root = std::env::temp_dir().join(format!("breeze-pasted-{}", std::process::id()));
        let from = root.join("from/صور 100%");
        fs::create_dir_all(from.join("empty"))?;
        fs::write(from.join("a b.txt"), "hello")?;
        fs::write(from.join("empty.txt"), "")?;
        fs::write(root.join("secret"), "secret")?;
        std::os::unix::fs::symlink(root.join("secret"), from.join("link"))?;
        std::os::unix::fs::symlink(&root, from.join("up"))?;
        let list = format!(
            "# copied\r\n{}\r\nhttp://x/y\r\nfile://other/z\r\n",
            address(&from)
        );
        assert_eq!(listed(list.as_bytes()), std::slice::from_ref(&from));

        let mut here = Outgoing::default();
        let entries = walk(listed(list.as_bytes()))?;
        assert_eq!(entries.len(), 4);
        let ClipboardMessage::SendInitiateFileCopy(list) = here.offer_tree(entries) else {
            panic!("no list")
        };
        let to = root.join("to");
        private(&to)?;
        let mut fetch = Fetch::new(&list, &to, 0)?;
        while let Some(ClipboardMessage::SendFileContentsRequest(question)) = fetch.next()? {
            let ClipboardMessage::SendFileContentsResponse(answer) = here.answer(&question) else {
                panic!("no answer")
            };
            assert!(fetch.take(&answer)?);
        }
        let new = to.join("صور 100%");
        assert_eq!(fetch.uris, [address(&new)]);
        assert_eq!(fs::read_to_string(new.join("a b.txt"))?, "hello");
        assert_eq!(fs::read(new.join("empty.txt"))?, b"");
        assert_eq!(fs::read_dir(new)?.count(), 3);
        // Nothing is written over.
        let mut again = Fetch::new(&list, &to, 9)?;
        assert!(again.next().is_err());
        // Swapped for a link after it was copied.
        fs::remove_file(from.join("a b.txt"))?;
        std::os::unix::fs::symlink(root.join("secret"), from.join("a b.txt"))?;
        assert!(open(&from.join("a b.txt")).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
