//! The server's picture cache, kept on this computer between sessions, so that a
//! desktop seen before is there without being sent again. One file for each
//! user and computer, encrypted by Windows for the person signed in here.
//! The phone keeps less, unencrypted, in the app's private folder, which no
//! other app reads and no backup takes.
use crate::trust;
use anyhow::{Context, Result, ensure};
use ironrdp_egfx::{
    cache::{CachedBitmap, PersistentCacheEntry, PersistentCacheError, PersistentCacheStore},
    pdu::CacheEntryMetadata,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

/// For one computer. Our own server takes 750 tiles back, about 12 MB.
const LIMIT: usize = 32 << 20;
/// Computers. The one not used for longest goes first.
const FILES: usize = 8;
/// The phone: 64 MB in all.
const PHONE_LIMIT: usize = 16 << 20;
const PHONE_FILES: usize = 4;
const MARK: &[u8] = b"BreezeRDP pictures 1\n";

pub struct Pictures {
    path: PathBuf,
    /// In a folder of the phone's own: smaller, and as it is.
    phone: bool,
    waiting: HashMap<u64, PersistentCacheEntry>,
}

/// `entry`: from `vault::entry`. The name of the file does not tell it.
fn name(entry: &str) -> String {
    let name: String = Sha256::digest(entry)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    name + ".cache"
}

fn file(entry: &str) -> Result<PathBuf> {
    Ok(trust::local_folder()?.join("pictures").join(name(entry)))
}

/// A new session's store. What an earlier one left is read when it is needed.
/// `phone`: the phone's folder for them, instead of the user's.
pub fn open(entry: &str, phone: Option<&Path>) -> Result<Pictures> {
    Ok(Pictures {
        path: match phone {
            Some(folder) => folder.join(name(entry)),
            None => file(entry)?,
        },
        phone: phone.is_some(),
        waiting: HashMap::new(),
    })
}

pub fn exist(entry: &str) -> bool {
    file(entry).is_ok_and(|path| path.exists())
}

/// Fine if there are none.
pub fn forget(entry: &str) -> Result<()> {
    match fs::remove_file(file(entry)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("The kept pictures could not be deleted")
        }
        _ => Ok(()),
    }
}

/// The most recently used come first and stay when there are too many.
fn pack(entries: &[CachedBitmap<'_>], limit: usize) -> Vec<u8> {
    let mut all = MARK.to_vec();
    for entry in entries {
        if all.len() + entry.data.len() > limit {
            break;
        }
        all.extend(entry.cache_key.to_le_bytes());
        all.extend(entry.width.to_le_bytes());
        all.extend(entry.height.to_le_bytes());
        all.extend(entry.data);
    }
    all
}

fn unpack(all: &[u8]) -> Result<Vec<PersistentCacheEntry>> {
    let mut rest = all.strip_prefix(MARK).context("Not kept pictures")?;
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let (head, more) = rest.split_first_chunk::<12>().context("Cut off")?;
        let cache_key = u64::from_le_bytes(*head.first_chunk().context("Cut off")?);
        let width = u16::from_le_bytes([head[8], head[9]]);
        let height = u16::from_le_bytes([head[10], head[11]]);
        let size = usize::from(width) * usize::from(height) * 4;
        ensure!(size > 0 && size <= more.len(), "Cut off");
        let (data, more) = more.split_at(size);
        entries.push(PersistentCacheEntry {
            cache_key,
            width,
            height,
            data: data.to_vec(),
        });
        rest = more;
    }
    Ok(entries)
}

/// Delete the files that were not used for longest.
fn tidy(folder: &Path, keep: usize) -> Result<()> {
    let mut files = Vec::new();
    for file in fs::read_dir(folder)? {
        let file = file?;
        files.push((file.metadata()?.modified()?, file.path()));
    }
    files.sort();
    let extra = files.len().saturating_sub(keep);
    for (_, path) in &files[..extra] {
        fs::remove_file(path)?;
    }
    Ok(())
}

impl PersistentCacheStore for Pictures {
    fn entries(&mut self) -> Result<Vec<CacheEntryMetadata>, PersistentCacheError> {
        let kept = match fs::read(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            read => read?,
        };
        let entries = if self.phone {
            unpack(&kept)?
        } else {
            unpack(&seal::open(&kept)?)?
        };
        let list = entries
            .iter()
            .map(|e| CacheEntryMetadata {
                cache_key: e.cache_key,
                bitmap_len: e.data.len() as u32,
            })
            .collect();
        self.waiting = entries.into_iter().map(|e| (e.cache_key, e)).collect();
        Ok(list)
    }

    fn load(&mut self, key: u64) -> Result<Option<PersistentCacheEntry>, PersistentCacheError> {
        Ok(self.waiting.remove(&key))
    }

    fn import_finished(&mut self) {
        self.waiting = HashMap::new();
    }

    fn save(&mut self, entries: &[CachedBitmap<'_>]) -> Result<(), PersistentCacheError> {
        let folder = self.path.parent().unwrap_or(Path::new("."));
        if self.phone {
            trust::write(&self.path, pack(entries, PHONE_LIMIT))?;
            tidy(folder, PHONE_FILES)?;
        } else {
            trust::write(&self.path, seal::close(&pack(entries, LIMIT), false)?)?;
            tidy(folder, FILES)?;
        }
        Ok(())
    }
}

#[cfg(not(windows))]
pub mod seal {
    use anyhow::{Result, bail};
    pub fn close(_: &[u8], _: bool) -> Result<Vec<u8>> {
        bail!("Pictures are only kept on Windows")
    }
    pub fn open(_: &[u8]) -> Result<Vec<u8>> {
        bail!("Pictures are only kept on Windows")
    }
}

#[cfg(windows)]
pub mod seal {
    use anyhow::{Result, ensure};
    use std::{io::Error, ptr::null};

    #[repr(C)]
    struct Blob {
        size: u32,
        data: *mut u8,
    }
    type Protect = unsafe extern "system" fn(
        *const Blob,
        *const u16,
        *const Blob,
        *const u8,
        *const u8,
        u32,
        *mut Blob,
    ) -> i32;
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            data: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
        // The description comes back through a pointer that may be null.
        fn CryptUnprotectData(
            data: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut u8) -> *mut u8;
    }

    fn run(call: Protect, data: &[u8], flags: u32) -> Result<Vec<u8>> {
        let data = Blob {
            size: u32::try_from(data.len())?,
            data: data.as_ptr().cast_mut(),
        };
        let mut out = Blob {
            size: 0,
            data: std::ptr::null_mut(),
        };
        // SAFETY: the input is only read. On success `out` is a block of `size`
        // bytes, copied and freed here. 1 is CRYPTPROTECT_UI_FORBIDDEN.
        unsafe {
            let done = call(&data, null(), null(), null(), null(), 1 | flags, &mut out) != 0;
            ensure!(done, "Encryption by Windows: {}", Error::last_os_error());
            let copy = std::slice::from_raw_parts(out.data, out.size as usize).to_vec();
            LocalFree(out.data);
            Ok(copy)
        }
    }

    /// `machine`: any account of this computer can open it again.
    pub fn close(data: &[u8], machine: bool) -> Result<Vec<u8>> {
        run(CryptProtectData, data, if machine { 4 } else { 0 })
    }
    pub fn open(data: &[u8]) -> Result<Vec<u8>> {
        run(CryptUnprotectData, data, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(cache_key: u64, data: &[u8]) -> CachedBitmap<'_> {
        CachedBitmap {
            cache_key,
            width: 64,
            height: (data.len() / 256) as u16,
            data,
        }
    }

    #[test]
    fn tiles_survive_and_damage_is_noticed() {
        let data: Vec<u8> = (0..64 * 32 * 4).map(|i| i as u8).collect();
        let all = pack(&[tile(7, &data), tile(u64::MAX, &data[..256])], LIMIT);
        let back = unpack(&all).unwrap();
        assert_eq!((back[0].cache_key, back[0].height), (7, 32));
        assert!(back[0].data == data && back[1].data == data[..256]);
        assert!(unpack(&all[..all.len() - 1]).is_err());
        assert!(unpack(&all[1..]).is_err());
        // Bounded, and the most recent ones stay.
        let large = vec![1; 64 * 64 * 4];
        let many: Vec<_> = (0..3000).map(|key| tile(key, &large)).collect();
        let all = pack(&many, LIMIT);
        assert!(all.len() <= LIMIT + 12);
        let back = unpack(&all).unwrap();
        assert!(back.len() > 2000 && back[0].cache_key == 0);
    }

    #[test]
    fn only_the_latest_files_stay() {
        let folder = std::env::temp_dir().join(format!("breeze-pictures-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for i in 0..FILES + 2 {
            let file = fs::File::create(folder.join(i.to_string())).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 - i as u64);
            file.set_modified(at).unwrap();
        }
        tidy(&folder, FILES).unwrap();
        let left = fs::read_dir(&folder).unwrap().count();
        let first = folder.join("0").exists();
        fs::remove_dir_all(&folder).unwrap();
        assert!(left == FILES && first);
    }

    #[test]
    fn the_phone_keeps_less_and_damage_stops_nothing() {
        let folder =
            std::env::temp_dir().join(format!("breeze-phone-pictures-{}", std::process::id()));
        let large = vec![1; 64 * 64 * 4];
        let many: Vec<_> = (0..2000).map(|key| tile(key, &large)).collect();
        let mut store = open("desk", Some(&folder)).unwrap();
        assert!(store.entries().unwrap().is_empty());
        store.save(&many).unwrap();
        let mut store = open("desk", Some(&folder)).unwrap();
        let listed = store.entries().unwrap();
        assert!(listed.len() > 1000 && listed.len() * large.len() <= PHONE_LIMIT);
        assert!(store.load(0).unwrap().is_some());
        // Cut off and foreign files are errors the session only notes, and
        // the next save replaces them.
        for damage in [&b"BreezeRDP pictures 1\nshort"[..], b"something else"] {
            fs::write(&store.path, damage).unwrap();
            assert!(store.entries().is_err());
        }
        store.save(&many[..1]).unwrap();
        assert_eq!(store.entries().unwrap().len(), 1);
        // A folder that cannot be made: an error, nothing more.
        let mut nowhere = open("desk", Some(&store.path)).unwrap();
        assert!(nowhere.save(&many[..1]).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn sealed_for_this_person() {
        let sealed = seal::close(b"tile", false).unwrap();
        assert!(!sealed.windows(4).any(|w| w == b"tile"));
        assert_eq!(seal::open(&sealed).unwrap(), b"tile");
        assert!(seal::open(&sealed[1..]).is_err());
    }
}
