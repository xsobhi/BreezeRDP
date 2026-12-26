//! Secrets in files that only this user can read. On Windows they are also
//! encrypted by Windows for this user on this computer.
use anyhow::{Context, Result};
use iroh_base::SecretKey;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};
use zeroize::Zeroizing;

/// The key at `path`. Made on first use; a damaged one is an error, because a
/// new one would be a stranger to everybody.
pub fn key(path: &Path) -> Result<SecretKey> {
    if let Some(bytes) = read(path)? {
        let bytes = super::array(&bytes).context("The key of this device is damaged")?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    write(path, &*Zeroizing::new(key.to_bytes()), true)?;
    // Another process may have been quicker: its key is the one.
    let bytes = read(path)?.context("The key of this device was not saved")?;
    Ok(SecretKey::from_bytes(&super::array(&bytes)?))
}

pub fn read(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let what = || format!("Cannot read {}", path.display());
    let mut file = match fs::File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        file => file.with_context(what)?,
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = file.metadata()?;
        anyhow::ensure!(
            info.is_file() && info.mode() & 0o077 == 0,
            "Others can read {}. Run chmod 600 on it",
            path.display()
        );
    }
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::Read::read_to_end(&mut file, &mut bytes).with_context(what)?;
    #[cfg(windows)]
    let bytes = Zeroizing::new(crate::pictures::seal::open(&bytes)?);
    Ok(Some(bytes))
}

fn private(folder: &Path) -> std::io::Result<()> {
    let mut make = fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(folder)
}

/// In one step. `first`: fine if there is one already, which then stays.
pub fn write(path: &Path, bytes: &[u8], first: bool) -> Result<()> {
    #[cfg(windows)]
    let bytes = {
        // The service and the person who set it up both read these. Who else
        // may, the folder says.
        let shared = super::service::folder().is_some_and(|f| path.starts_with(f));
        &crate::pictures::seal::close(bytes, shared)?[..]
    };
    let save = || {
        let folder = path.parent().unwrap_or(Path::new("."));
        let mut open = fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        private(folder)?;
        let draft = path.with_extension(format!("{:x}.new", rand::random::<u64>()));
        let done = open.open(&draft).and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()?;
            if first {
                return match fs::hard_link(&draft, path) {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
                    _ => fs::remove_file(&draft),
                };
            }
            fs::rename(&draft, path)
        });
        if done.is_err() {
            let _ = fs::remove_file(&draft);
        }
        done
    };
    save().with_context(|| format!("Cannot save {}", path.display()))
}

/// Held while something in the folder is read, changed and written back.
pub fn lock(folder: &Path) -> Result<fs::File> {
    private(folder)?;
    let file = fs::File::create(folder.join("lock"))?;
    file.lock().context("Cannot lock the settings of Link")?;
    Ok(file)
}
