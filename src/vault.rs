//! Saved passwords, in Windows' own Credential Manager. Windows encrypts them
//! for this user on this computer, and they do not roam to others.

/// What the entry is called there. A password belongs to a user on one address.
pub fn entry(address: &str, user: &str) -> String {
    format!(
        "BreezeRDP:{}@{}",
        user.to_lowercase(),
        address.to_lowercase()
    )
}

#[cfg(not(windows))]
pub use elsewhere::{HERE, exists, forget, load, save};
#[cfg(windows)]
pub use windows::{HERE, exists, forget, load, save};

#[cfg(not(windows))]
mod elsewhere {
    use anyhow::{Result, bail};
    use zeroize::Zeroizing;
    pub const HERE: bool = false;
    pub fn exists(_: &str) -> bool {
        false
    }
    pub fn load(_: &str) -> Result<Zeroizing<String>> {
        bail!("Passwords are only saved on Windows")
    }
    pub fn save(_: &str, _: &str) -> Result<()> {
        bail!("Passwords are only saved on Windows")
    }
    pub fn forget(_: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use anyhow::{Context, Result, ensure};
    use std::io::Error;
    use zeroize::{Zeroize, Zeroizing};

    pub const HERE: bool = true;
    const GENERIC: u32 = 1;
    /// CRED_PERSIST_LOCAL_MACHINE: this user, this computer.
    const LOCAL: u32 = 2;
    const NOT_FOUND: i32 = 1168;

    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        name: *const u16,
        comment: *const u16,
        written: u64,
        size: u32,
        blob: *mut u8,
        persist: u32,
        attributes: u32,
        list: *const u8,
        alias: *const u16,
        user: *const u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredReadW(name: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
        fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
        fn CredDeleteW(name: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut Credential);
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn exists(entry: &str) -> bool {
        load(entry).is_ok()
    }

    pub fn load(entry: &str) -> Result<Zeroizing<String>> {
        let mut found = std::ptr::null_mut();
        // SAFETY: on success `found` is one credential whose blob has `size`
        // bytes. It is wiped, freed once and not used afterwards.
        let bytes = unsafe {
            if CredReadW(wide(entry).as_ptr(), GENERIC, 0, &mut found) == 0 {
                return Err(Error::last_os_error()).context("Windows has no saved password");
            }
            let credential = &*found;
            let mut bytes = Zeroizing::new(Vec::new());
            if credential.size > 0 {
                let blob =
                    std::slice::from_raw_parts_mut(credential.blob, credential.size as usize);
                bytes.extend_from_slice(blob);
                blob.zeroize();
            }
            CredFree(found);
            bytes
        };
        let text = std::str::from_utf8(&bytes).context("The saved password is damaged")?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    pub fn save(entry: &str, password: &str) -> Result<()> {
        let name = wide(entry);
        let mut blob = Zeroizing::new(password.as_bytes().to_vec());
        let credential = Credential {
            flags: 0,
            kind: GENERIC,
            name: name.as_ptr(),
            comment: std::ptr::null(),
            written: 0,
            size: blob.len() as u32,
            blob: blob.as_mut_ptr(),
            persist: LOCAL,
            attributes: 0,
            list: std::ptr::null(),
            alias: std::ptr::null(),
            user: std::ptr::null(),
        };
        // SAFETY: everything the credential points to outlives the call.
        ensure!(
            unsafe { CredWriteW(&credential, 0) } != 0,
            "Windows did not save the password: {}",
            Error::last_os_error()
        );
        Ok(())
    }

    /// Fine if there is none.
    pub fn forget(entry: &str) -> Result<()> {
        // SAFETY: the name ends with a zero.
        if unsafe { CredDeleteW(wide(entry).as_ptr(), GENERIC, 0) } == 0 {
            let error = Error::last_os_error();
            ensure!(
                error.raw_os_error() == Some(NOT_FOUND),
                "Windows did not remove the password: {error}"
            );
        }
        Ok(())
    }
}
