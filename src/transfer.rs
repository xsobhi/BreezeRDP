//! Files on their way through the shared clipboard of the viewer. Windows reads
//! and writes them; this decides how much of the line they get, keeps count for
//! the person and makes the names from the other computer safe.
use crate::files::safe_name;
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, FileContentsFlags, FileContentsRequest, FileContentsResponse,
    FileDescriptor,
};
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};

const SMALLEST: u32 = 16 << 10;
const LARGEST: u32 = 1 << 20;
/// A reader does not wait forever. It takes what there is and asks again.
const PATIENCE: Duration = Duration::from_secs(20);

/// Something a program here wants to read from a file over there.
struct Wanted {
    request: FileContentsRequest,
    got: Vec<u8>,
    since: Option<Instant>,
}

#[derive(Default)]
pub struct Transfers {
    wanted: VecDeque<Wanted>,
    /// When the first of them was sent, or its latest part.
    asked: Option<Instant>,
    /// Size of a part: what the line carries in a fraction of a second.
    part: u32,
    /// Shortest time that a part took, mostly the way there and back.
    way: Option<Duration>,
    /// The person has stopped everything until the next copy.
    stopped: bool,
    say_stopped: bool,
    total: u64,
    sent: u64,
    told: Option<(Instant, u64)>,
}

impl std::fmt::Debug for Transfers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Transfers")
    }
}

impl Transfers {
    /// Another program reads one large piece after the other. They are fetched in small
    /// parts, one at a time, so that pictures and keys get through in between.
    /// Returns an error for the program if the person wants no more files.
    pub fn want(&mut self, request: FileContentsRequest) -> Option<FileContentsResponse<'static>> {
        if self.stopped {
            return Some(FileContentsResponse::new_error(request.stream_id));
        }
        self.wanted.push_back(Wanted {
            request,
            got: Vec::new(),
            since: None,
        });
        None
    }

    /// What to ask the other computer now.
    pub fn next(&mut self) -> Option<FileContentsRequest> {
        if self.asked.is_some() || self.stopped {
            return None;
        }
        let first = self.wanted.front_mut()?;
        let now = Instant::now();
        self.asked = Some(now);
        first.since.get_or_insert(now);
        let mut request = first.request.clone();
        if request.flags.contains(FileContentsFlags::RANGE) {
            let done = first.got.len() as u32;
            request.position += u64::from(done);
            self.part = self.part.clamp(SMALLEST, LARGEST);
            request.requested_size = (request.requested_size - done).min(self.part);
        }
        Some(request)
    }

    /// An answer came. Returns what the waiting programs get.
    pub fn answer(
        &mut self,
        response: FileContentsResponse<'static>,
    ) -> Vec<FileContentsResponse<'static>> {
        let id = response.stream_id();
        if self
            .wanted
            .front()
            .is_none_or(|w| w.request.stream_id != id)
        {
            return Vec::new();
        }
        let took = self.asked.take().map(|at| at.elapsed()).unwrap_or_default();
        let Some(mut first) = self.wanted.pop_front() else {
            return Vec::new();
        };
        if response.is_error() || first.request.flags.contains(FileContentsFlags::SIZE) {
            return vec![response];
        }
        let whole = first.request.requested_size as usize;
        let asked = (whole - first.got.len()).min(self.part as usize);
        if response.data().len() > asked {
            return vec![FileContentsResponse::new_error(id)];
        }
        self.pace(took, response.data().len());
        first.got.extend(response.data());
        let short = response.data().len() < asked;
        let late = first.since.is_some_and(|at| at.elapsed() > PATIENCE);
        if first.got.len() < whole && !short && !late {
            self.wanted.push_front(first);
            return Vec::new();
        }
        let short = first.got.len() < whole;
        let mut answers = vec![FileContentsResponse::new_data_response(id, first.got)];
        if short {
            // The reader starts again behind what it got. It has forgotten these.
            let file = (first.request.index, first.request.data_id);
            self.wanted.retain(|w| {
                let same = (w.request.index, w.request.data_id) == file;
                if same {
                    answers.push(FileContentsResponse::new_error(w.request.stream_id));
                }
                !same
            });
        }
        answers
    }

    fn pace(&mut self, took: Duration, size: usize) {
        let way = self.way.map_or(took, |way| way.min(took));
        self.way = Some(way);
        if size < self.part as usize {
            return;
        }
        match (took - way).as_millis() {
            0..100 => self.part = (self.part * 2).min(LARGEST),
            300.. => self.part = (self.part / 2).max(SMALLEST),
            _ => {}
        }
    }

    /// Other files are on the clipboard, here or there.
    pub fn renewed(&mut self) {
        self.stopped = false;
    }

    /// Files from here are on offer.
    pub fn offered(&mut self, files: &[FileDescriptor]) {
        self.renewed();
        self.total = files.iter().filter_map(|f| f.file_size).sum();
        self.sent = 0;
        self.told = None;
    }

    /// Part of a file goes out, unless the person has stopped that.
    pub fn sends(
        &mut self,
        response: FileContentsResponse<'static>,
    ) -> FileContentsResponse<'static> {
        if self.stopped {
            return FileContentsResponse::new_error(response.stream_id());
        }
        // Eight bytes are the size of a file, or nearly nothing.
        if response.data().len() != 8 {
            self.sent += response.data().len() as u64;
        }
        response
    }

    /// Give up what is under way, in both directions.
    pub fn stop(&mut self) -> Vec<FileContentsResponse<'static>> {
        // Nothing to say if nothing was under way.
        self.say_stopped = !self.wanted.is_empty() || (self.sent > 0 && self.sent < self.total);
        self.stopped = true;
        self.asked = None;
        let wanted = self.wanted.drain(..);
        wanted
            .map(|w| FileContentsResponse::new_error(w.request.stream_id))
            .collect()
    }

    /// Once a second, how far sending is. `waiting`: bytes not on the line yet.
    /// What arrives here is shown by the program that pastes it.
    pub fn progress(&mut self, waiting: usize) -> Option<String> {
        if std::mem::take(&mut self.say_stopped) {
            return Some("Copying files was stopped".into());
        }
        let gone = self.sent.saturating_sub(waiting as u64);
        let due = self
            .told
            .is_none_or(|(at, before)| gone != before && at.elapsed() >= Duration::from_secs(1));
        if gone == 0 || !due || self.stopped {
            return None;
        }
        self.told = Some((Instant::now(), gone));
        // Pasted a second time, or folders that grew: no percentage then.
        Some(match gone.cmp(&self.total) {
            std::cmp::Ordering::Less => {
                format!("Sending files: {} %", gone * 100 / self.total)
            }
            std::cmp::Ordering::Equal => "Files sent".into(),
            std::cmp::Ordering::Greater => format!("Sending files: {} MB", gone >> 20),
        })
    }
}

/// One part of a path. A leading dot belongs to the name, on Windows as well.
fn part(name: &str) -> String {
    let hidden = name.starts_with('.') && !name.starts_with("..") && name.len() > 1;
    let safe = safe_name(name);
    if hidden { format!(".{safe}") } else { safe }
}

/// The list as Windows may see it: no reserved names or characters, no way out
/// of the folder it is pasted into, no two files with one name. The order stays, because
/// files are asked for by their place in it.
pub fn safe_list(files: &[FileDescriptor]) -> Vec<FileDescriptor> {
    let mut taken = HashSet::new();
    let list = files.iter().map(|file| {
        let mut safe = file.clone();
        let folders = file.relative_path.iter().flat_map(|p| p.split(['\\', '/']));
        let folders: Vec<_> = folders
            .filter(|f| !f.is_empty() && *f != "." && *f != "..")
            .map(part)
            .collect();
        safe.relative_path = (!folders.is_empty()).then(|| folders.join("\\"));
        let folder = safe
            .relative_path
            .clone()
            .unwrap_or_default()
            .to_lowercase();
        let name = part(&file.name);
        let is_folder = file
            .attributes
            .is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY));
        safe.name = name.clone();
        let mut number = 1;
        while !taken.insert((folder.clone(), safe.name.to_lowercase())) && !is_folder {
            number += 1;
            let dot = name.rfind('.').filter(|at| *at > 0).unwrap_or(name.len());
            safe.name = format!("{} ({number}){}", &name[..dot], &name[dot..]);
        }
        safe
    });
    list.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(stream_id: u32, position: u64, requested_size: u32) -> FileContentsRequest {
        FileContentsRequest {
            stream_id,
            index: 0,
            flags: FileContentsFlags::RANGE,
            position,
            requested_size,
            data_id: None,
        }
    }

    fn data(request: &FileContentsRequest, size: u32) -> FileContentsResponse<'static> {
        let from = request.position;
        let bytes: Vec<u8> = (from..from + u64::from(size)).map(|i| i as u8).collect();
        FileContentsResponse::new_data_response(request.stream_id, bytes)
    }

    #[test]
    fn large_pieces_are_fetched_in_parts_and_arrive_whole() {
        let mut t = Transfers::default();
        t.want(range(1, 5, LARGEST));
        t.want(range(2, 5 + u64::from(LARGEST), 100));
        let mut sizes = Vec::new();
        let mut done = Vec::new();
        while let Some(request) = t.next() {
            assert!(t.next().is_none(), "one at a time");
            sizes.push(request.requested_size);
            done.extend(t.answer(data(&request, request.requested_size)));
        }
        // It takes more at once because the line is quick.
        assert!(sizes[0] == SMALLEST && sizes[1] == 2 * SMALLEST && sizes.len() < 10);
        assert_eq!(done.len(), 2);
        assert_eq!(done[0], data(&range(1, 5, 0), LARGEST));
        assert_eq!(done[1].data().len(), 100);
    }

    #[test]
    fn short_wrong_and_stopped_answers() {
        let mut t = Transfers::default();
        for id in 1..4 {
            t.want(range(id, u64::from(id - 1) * 100, 100));
        }
        // Less than asked: that is all there is, and the ones behind it are void.
        let request = t.next().unwrap();
        let done = t.answer(data(&request, 40));
        assert_eq!(done[0].data().len(), 40);
        assert!(done.len() == 3 && done[1].is_error() && done[2].is_error());
        // More than asked for is not taken. Neither is an answer to nothing.
        t.want(range(7, 0, 100));
        let request = t.next().unwrap();
        assert!(t.answer(data(&range(6, 0, 0), 1)).is_empty());
        assert!(t.answer(data(&request, 101))[0].is_error());

        t.want(range(8, 0, 100));
        assert!(t.next().is_some());
        assert!(t.stop()[0].is_error());
        assert!(t.progress(0).is_some() && t.progress(0).is_none());
        assert!(t.sends(data(&request, 100)).is_error());
        assert!(t.want(range(9, 0, 100)).unwrap().is_error());
        assert!(t.next().is_none());
        t.offered(&[FileDescriptor::new("a").with_file_size(200)]);
        assert!(!t.sends(data(&request, 100)).is_error());
        assert_eq!(t.progress(50).unwrap(), "Sending files: 25 %");
        assert!(t.progress(0).is_none(), "once a second");
        assert!(t.want(range(10, 0, 100)).is_none() && t.next().is_some());
    }

    #[test]
    fn a_slow_line_gets_small_parts() {
        let mut t = Transfers {
            part: 256 << 10,
            ..Default::default()
        };
        t.pace(Duration::from_millis(80), 1);
        t.pace(Duration::from_millis(900), 256 << 10);
        assert_eq!(t.part, 128 << 10);
        t.pace(Duration::from_millis(280), 128 << 10);
        assert_eq!(t.part, 128 << 10);
        t.pace(Duration::from_millis(100), 128 << 10);
        assert_eq!(t.part, 256 << 10);
    }

    #[test]
    fn a_list_cannot_leave_its_folder_or_hide_a_file() {
        let folder = |name: &str| {
            FileDescriptor::new(name).with_attributes(ClipboardFileAttributes::DIRECTORY)
        };
        let list = safe_list(&[
            folder("Work"),
            FileDescriptor::new("a.txt").with_relative_path("Work"),
            FileDescriptor::new("A.TXT").with_relative_path("work"),
            FileDescriptor::new("..\\..\\evil.exe").with_relative_path("..\\..\\Windows"),
            FileDescriptor::new("NUL.txt"),
            FileDescriptor::new("notes.txt:hidden"),
            FileDescriptor::new(".gitignore"),
            FileDescriptor::new(".."),
            folder("Work"),
        ]);
        let paths: Vec<String> = list
            .iter()
            .map(|f| match &f.relative_path {
                Some(folder) => format!("{folder}\\{}", f.name),
                None => f.name.clone(),
            })
            .collect();
        assert_eq!(
            paths,
            [
                "Work",
                "Work\\a.txt",
                "work\\A (2).TXT",
                "Windows\\evil.exe",
                "_NUL.txt",
                "notes.txt_hidden",
                ".gitignore",
                "file",
                "Work"
            ]
        );
    }
}
