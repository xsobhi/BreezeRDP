//! The X displays of this user: which there are, how to open them and what
//! they show. Only sockets and cookies that belong to the user are used.
use crate::x11;
use anyhow::{Context, Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use x11rb::rust_connection::{DefaultStream, RustConnection};

const SOCKETS: &str = "/tmp/.X11-unix";
const COOKIE: &[u8] = b"MIT-MAGIC-COOKIE-1";
/// A server that does not answer within this time is left out.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone, Default, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// 0x..RRGGBB, row after row.
    pub pixels: Vec<u32>,
}

#[derive(Clone, PartialEq)]
pub struct Found {
    pub number: u32,
    /// Started by `breezerdp session`, so ours to resize and set up.
    pub own: bool,
    pub kind: &'static str,
    pub size: (usize, usize),
    /// Has a window manager, so somebody works there.
    pub managed: bool,
    /// Of the active window.
    pub title: String,
    pub picture: Picture,
}

/// A record of an Xauthority file, for any host name.
pub fn record(number: u32, secret: &[u8]) -> Vec<u8> {
    let mut record = vec![0xff, 0xff, 0, 0];
    for part in [number.to_string().as_bytes(), COOKIE, secret] {
        record.extend((part.len() as u16).to_be_bytes());
        record.extend(part);
    }
    record
}

/// Cookies for one display in an Xauthority file.
fn cookies(file: &[u8], number: u32) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let mut rest = file;
    while rest.len() > 2 {
        rest = &rest[2..];
        let mut parts = [&[][..]; 4];
        for part in &mut parts {
            let Some((length, tail)) = rest.split_first_chunk::<2>() else {
                return found;
            };
            let length = usize::from(u16::from_be_bytes(*length));
            let Some((value, tail)) = tail.split_at_checked(length) else {
                return found;
            };
            (*part, rest) = (value, tail);
        }
        let [_, display, name, secret] = parts;
        if (display.is_empty() || display == number.to_string().as_bytes()) && name == COOKIE {
            found.push(secret.to_vec());
        }
    }
    found
}

struct Server {
    command: Vec<String>,
    folder: PathBuf,
}

/// The processes of this user that serve a display, by its number.
fn servers() -> BTreeMap<u32, Server> {
    let mut found = BTreeMap::new();
    // SAFETY: geteuid only reads.
    let me = unsafe { libc::geteuid() };
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let place = entry.path();
        if entry.metadata().map_or(true, |m| m.uid() != me) {
            continue;
        }
        let Ok(line) = fs::read(place.join("cmdline")) else {
            continue;
        };
        let command: Vec<String> = line
            .split(|b| *b == 0)
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect();
        let name = Path::new(&command[0]).file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        if !(name.starts_with('X') || name.starts_with("nx")) {
            continue;
        }
        let number = |word: &String| word.strip_prefix(':')?.parse().ok();
        if let Some(number) = command.iter().skip(1).find_map(number) {
            let folder = fs::read_link(place.join("cwd")).unwrap_or_default();
            found.insert(number, Server { command, folder });
        }
    }
    found
}

fn kind(own: bool, server: Option<&Server>) -> &'static str {
    let Some(server) = server.filter(|_| !own) else {
        return if own { "BreezeRDP desktop" } else { "Display" };
    };
    let program = &server.command[0];
    let program = program.rsplit('/').next().unwrap_or(program);
    match program {
        _ if server.command.iter().any(|w| w.contains("xrdp")) => "xrdp desktop",
        _ if program.starts_with("nx") => "NoMachine desktop",
        "Xvnc" | "Xtigervnc" => "VNC desktop",
        "Xvfb" => "Virtual display",
        "Xwayland" => "Wayland desktop",
        _ => "Desktop of this computer",
    }
}

/// Connect with the first cookie that fits. Returns it as well.
fn open(number: u32, files: &[PathBuf]) -> Result<(RustConnection, Vec<u8>)> {
    let mut tries: Vec<Vec<u8>> = Vec::new();
    for file in files {
        for cookie in cookies(&fs::read(file).unwrap_or_default(), number) {
            if !tries.contains(&cookie) {
                tries.push(cookie);
            }
        }
    }
    // Some servers let their own user in without one.
    tries.push(Vec::new());
    for cookie in tries {
        let stream = std::os::unix::net::UnixStream::connect(format!("{SOCKETS}/X{number}"))?;
        let (stream, _) = DefaultStream::from_unix_stream(stream)?;
        let name = if cookie.is_empty() { &[][..] } else { COOKIE };
        let opened = RustConnection::connect_to_stream_with_auth_info(
            stream,
            0,
            name.to_vec(),
            cookie.clone(),
        );
        if let Ok(conn) = opened {
            return Ok((conn, cookie));
        }
    }
    bail!("No cookie opens display :{number}")
}

type Seen = (Found, Vec<u8>);
/// From which display, and what if it can be opened.
type Answer = (u32, Option<Seen>);

fn look(number: u32, own: bool, server: Option<Server>, folder: &Path) -> Result<Seen> {
    let mut files = Vec::new();
    if own {
        files.push(folder.join("Xauthority"));
    }
    if let Some(server) = &server
        && let Some(at) = server.command.iter().position(|word| word == "-auth")
        && let Some(file) = server.command.get(at + 1)
    {
        files.push(server.folder.join(file));
    }
    if let Some(home) = std::env::home_dir() {
        files.push(home.join(".Xauthority"));
    }
    let (conn, cookie) = open(number, &files)?;
    let (managed, title) = x11::describe(&conn, 0)?;
    let (size, picture) = x11::thumbnail(&conn, 0)?;
    let found = Found {
        number,
        own,
        kind: kind(own, server.as_ref()),
        size,
        managed,
        title,
        picture,
    };
    Ok((found, cookie))
}

/// The display of our own desktop service, if it runs.
pub fn own(folder: &Path) -> Option<u32> {
    let text = fs::read_to_string(folder.join("display")).ok()?;
    text.trim().strip_prefix(':')?.parse().ok()
}

/// Looks for displays again and again.
pub struct Finder {
    /// Servers that did not answer yet. Asking again would only pile up, and
    /// what they say in the end counts for the next look.
    waiting: BTreeSet<u32>,
    answers: (mpsc::Sender<Answer>, mpsc::Receiver<Answer>),
    /// The last look did not see all: one was too slow, or it was ours.
    pub missed: bool,
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            waiting: BTreeSet::new(),
            answers: mpsc::channel(),
            missed: false,
        }
    }
}

impl Finder {
    /// All displays that open, and a file with their cookies next to ours.
    pub fn find(&mut self, folder: &Path) -> Result<Vec<Found>> {
        let own = own(folder);
        let mut servers = servers();
        // SAFETY: geteuid only reads.
        let me = unsafe { libc::geteuid() };
        for entry in fs::read_dir(SOCKETS).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let number = name
                .to_str()
                .and_then(|n| n.strip_prefix('X')?.parse().ok());
            let (Some(number), Ok(info)) = (number, fs::symlink_metadata(entry.path())) else {
                continue;
            };
            if !info.file_type().is_socket() || info.uid() != me || self.waiting.contains(&number) {
                continue;
            }
            let (tx, server) = (self.answers.0.clone(), servers.remove(&number));
            let folder = folder.to_owned();
            std::thread::spawn(move || {
                let own = own == Some(number);
                let seen = look(number, own, server, &folder);
                if let (true, Err(e)) = (own, &seen) {
                    eprintln!("Display :{number}: {e:#}");
                }
                let _ = tx.send((number, seen.ok()));
            });
            self.waiting.insert(number);
        }
        let end = Instant::now() + PATIENCE;
        let mut seen: Vec<Seen> = Vec::new();
        while !self.waiting.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            let Ok((number, one)) = self.answers.1.recv_timeout(left) else {
                for number in &self.waiting {
                    eprintln!("Display :{number} does not answer");
                }
                break;
            };
            self.waiting.remove(&number);
            seen.extend(one);
        }
        let ours = |n| seen.iter().any(|(found, _)| found.number == n);
        self.missed = !self.waiting.is_empty() || own.is_some_and(|n| !ours(n));
        seen.sort_by_key(|(found, _)| found.number);
        let known: Vec<u8> = seen
            .iter()
            .filter(|(_, cookie)| !cookie.is_empty())
            .flat_map(|(found, cookie)| record(found.number, cookie))
            .collect();
        crate::session::write_private(&folder.join("cookies"), &known)
            .context("Cannot keep the cookies")?;
        Ok(seen.into_iter().map(|(found, _)| found).collect())
    }
}

#[test]
fn reads_only_the_cookies_of_one_display() {
    let mut file = record(10, b"ten");
    file.extend(record(1, b"one"));
    // Family, address, any display.
    file.extend([1, 0, 0, 1, b'h', 0, 0, 0, 18]);
    file.extend(COOKIE);
    file.extend([0, 3, b'a', b'n', b'y']);
    assert_eq!(cookies(&file, 10), [b"ten".to_vec(), b"any".to_vec()]);
    assert_eq!(cookies(&file, 1), [b"one".to_vec(), b"any".to_vec()]);
    for cut in 0..file.len() {
        cookies(&file[..cut], 10);
    }
}
