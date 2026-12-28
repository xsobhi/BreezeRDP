//! Remote Desktop asks for the name and the password before it connects, if the
//! computer checks them with NLA. That needs a hash of the password here. macOS
//! gives none away, so it is made when somebody signs in, and kept in the
//! keychain. macOS still has the last word on every password.
use super::toolbox::{Owned, Ref, dictionary, text, yes_no};
use crate::guests::Visitor;
use ironrdp_server::Credentials;
use md4::{Digest, Md4};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    process::Command,
    ptr::null,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// After a refusal the next try from there goes without NLA. The password may
/// be new, or the name came in a form that NLA does not take.
const PAUSE: Duration = Duration::from_secs(300);
/// So many refusals in that time, and strangers do without it too: there they
/// wait for each other, and guess no faster than one.
const MOST: usize = 20;
const SERVICE: &str = "BreezeRDP sharing";

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: Ref;
    static kSecClassGenericPassword: Ref;
    static kSecAttrService: Ref;
    static kSecAttrAccount: Ref;
    static kSecValueData: Ref;
    static kSecReturnData: Ref;
    static kSecReturnRef: Ref;
    fn SecItemAdd(item: Ref, out: *mut Ref) -> i32;
    fn SecItemCopyMatching(query: Ref, out: *mut Ref) -> i32;
    fn SecKeychainItemDelete(item: Ref) -> i32;
    fn SecKeychainSetUserInteractionAllowed(yes: u8) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(space: Ref, at: *const u8, len: isize) -> Ref;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> isize;
}

type Hash = Zeroizing<String>;

fn hash(password: &str) -> Hash {
    let mut bytes = Zeroizing::new(Vec::with_capacity(password.len() * 2));
    bytes.extend(password.encode_utf16().flat_map(u16::to_le_bytes));
    let hash = Md4::digest(&*bytes);
    Zeroizing::new(hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Do something with the entry of this user, and what else belongs to it.
fn entry<T>(user: &str, more: &[(Ref, Ref)], act: impl FnOnce(Ref) -> T) -> T {
    let (service, account) = (text(SERVICE), text(user));
    // SAFETY: constants of the system.
    let mut all = unsafe {
        vec![
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, service.get()),
            (kSecAttrAccount, account.get()),
        ]
    };
    all.extend(more);
    // An updated BreezeRDP is another program for the keychain, which would ask
    // the user, while nobody may be there. Without an answer the hash is made
    // again at the next sign-in.
    // SAFETY: a setting of this process.
    unsafe { SecKeychainSetUserInteractionAllowed(0) };
    act(dictionary(&all).get())
}

fn load(user: &str) -> Option<Hash> {
    let mut found = null();
    // SAFETY: on success `found` is data that belongs to us.
    unsafe {
        let status = entry(user, &[(kSecReturnData, yes_no(true))], |query| {
            SecItemCopyMatching(query, &mut found)
        });
        let found = Owned::new(found).filter(|_| status == 0)?;
        let len = usize::try_from(CFDataGetLength(found.get())).ok()?;
        if len != 32 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(found.get()), len);
        let hash = std::str::from_utf8(bytes).ok()?;
        let hex = hash.bytes().all(|b| b.is_ascii_hexdigit());
        hex.then(|| Zeroizing::new(hash.to_owned()))
    }
}

fn delete(user: &str) {
    let mut found = null();
    // SAFETY: what is found belongs to us. SecItemDelete would leave what an
    // earlier version put there, and this takes it away.
    unsafe {
        entry(user, &[(kSecReturnRef, yes_no(true))], |query| {
            SecItemCopyMatching(query, &mut found)
        });
        if let Some(found) = Owned::new(found) {
            SecKeychainItemDelete(found.get());
        }
    }
}

fn save(user: &str, hash: &str) {
    delete(user);
    // SAFETY: the bytes are copied, and everything lives through the calls.
    let status = unsafe {
        let data = CFDataCreate(null(), hash.as_ptr(), hash.len() as isize);
        let Some(data) = Owned::new(data) else { return };
        entry(user, &[(kSecValueData, data.get())], |item| {
            SecItemAdd(item, std::ptr::null_mut())
        })
    };
    if status != 0 {
        eprintln!("The keychain did not take the hash of the password: {status}");
    }
}

/// Names the pipe with the hash to a BreezeRDP that takes the place of this one.
const PASSED: &str = "BREEZERDP_PASSED";

/// The end of a pipe that has the hash in it. It stays open for the next
/// program, and only for that one.
fn pass(hash: &str) -> std::io::Result<OwnedFd> {
    let (read, mut write) = std::io::pipe()?;
    // Fits into the pipe, so nobody has to read yet.
    write.write_all(hash.as_bytes())?;
    // SAFETY: a setting of an open pipe.
    if unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFD, 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(read.into())
}

fn passed(pipe: OwnedFd) -> Option<Hash> {
    let mut hash = Zeroizing::new(String::with_capacity(32));
    let read = std::fs::File::from(pipe).take(33).read_to_string(&mut hash);
    let whole = hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    (read.is_ok() && whole).then_some(hash)
}

/// What the BreezeRDP before this one knew. Only for the first who asks.
fn inherited() -> Option<Hash> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let pipe: i32 = std::env::var(PASSED).ok()?.parse().ok()?;
    if pipe < 3 || ASKED.swap(true, Ordering::AcqRel) {
        return None;
    }
    // SAFETY: `restart` left it open for this, and nobody else uses it.
    let open = unsafe { libc::fcntl(pipe, libc::F_GETFD) } != -1;
    open.then(|| passed(unsafe { OwnedFd::from_raw_fd(pipe) }))?
}

/// Off, for this run only, or in the keychain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    No,
    #[cfg(test)]
    Here,
    Keychain,
}

pub struct First {
    user: String,
    keep: Keep,
    hash: Mutex<Option<Hash>>,
    refused: Mutex<HashMap<Visitor, Instant>>,
}

impl First {
    pub fn new(user: &str, keep: Keep) -> Self {
        let hash = (keep == Keep::Keychain).then(|| {
            let hash = inherited().inspect(|hash| save(user, hash));
            hash.or_else(|| load(user))
        });
        let hash = hash.flatten();
        Self {
            user: user.into(),
            keep,
            hash: Mutex::new(hash),
            refused: Mutex::default(),
        }
    }

    /// Become the program that lies in our place now. The keychain would not
    /// give an updated one the hash, and Remote Desktop, which sends no
    /// password without NLA, could not sign in. Returns only if that fails.
    pub fn restart(&self) -> std::io::Error {
        let program = match std::env::current_exe() {
            Ok(program) => program,
            Err(e) => return e,
        };
        let mut next = Command::new(program);
        next.args(std::env::args_os().skip(1)).env_remove(PASSED);
        let hash = self.hash.lock().unwrap().clone();
        let pipe = match hash.map(|hash| pass(&hash)).transpose() {
            Ok(pipe) => pipe,
            Err(e) => return e,
        };
        if let Some(pipe) = &pipe {
            next.env(PASSED, pipe.as_raw_fd().to_string());
        }
        next.exec()
    }

    /// Not wanted any more, so nothing stays behind.
    pub fn clean(user: &str) {
        delete(user);
    }

    /// What NLA needs for this visitor, or None to do without.
    pub fn offer(&self, from: Visitor, friend: bool, names: &[String]) -> Option<Vec<Credentials>> {
        let hash = self.hash.lock().unwrap().clone()?;
        let mut refused = self.refused.lock().unwrap();
        refused.retain(|_, at| at.elapsed() < PAUSE);
        if refused.contains_key(&from) || !friend && refused.len() >= MOST {
            return None;
        }
        // The name has to come exactly as it is here, with what is in front of
        // it. Clients put there nothing, the computer they go to, or a dot.
        let mut domains = vec![None, Some(".".to_string())];
        domains.extend(names.iter().cloned().map(Some));
        let password = format!("{}{}", ironrdp_connector::sspi::NTLM_HASH_PREFIX, *hash);
        let with = |domain| Credentials {
            username: self.user.clone(),
            password: password.clone().into(),
            domain,
        };
        Some(domains.into_iter().map(with).collect())
    }

    pub fn refused(&self, from: Visitor) {
        self.refused.lock().unwrap().insert(from, Instant::now());
    }

    /// This password is right.
    pub fn learn(&self, password: &str) {
        if self.keep == Keep::No {
            return;
        }
        let new = hash(password);
        let mut hash = self.hash.lock().unwrap();
        if hash.as_ref() != Some(&new) {
            if self.keep == Keep::Keychain {
                save(&self.user, &new);
            }
            *hash = Some(new);
        }
    }

    /// NLA took a password that macOS does not take any more.
    pub fn forget(&self) {
        if self.hash.lock().unwrap().take().is_some() && self.keep == Keep::Keychain {
            delete(&self.user);
        }
    }
}

#[test]
fn hashes_as_windows_does() {
    // From MS-NLMP 4.2.2.1.2.
    assert_eq!(*hash("Password"), "a4f49c406510bdcab6824ee7c30fd852");
}

#[test]
fn the_next_program_gets_it_and_no_other() {
    let known = hash("right one");
    let pipe = pass(&known).unwrap();
    // As a program that is started with it sees it.
    let said = Command::new("/bin/sh")
        .args(["-c", &format!("cat <&{}", pipe.as_raw_fd())])
        .output()
        .unwrap();
    assert_eq!(said.stdout, known.as_bytes());
    assert_eq!(passed(pass(&known).unwrap()), Some(known));
    for wrong in ["", "short", &"x".repeat(32), &"a".repeat(33)] {
        assert_eq!(passed(pass(wrong).unwrap()), None);
    }
}

#[test]
fn after_a_refusal_it_goes_without() {
    let at = |n: u8| Visitor::Address([203, 0, 113, n].into());
    let first = First::new("me", Keep::Here);
    assert!(first.offer(at(1), true, &[]).is_none(), "nothing known yet");
    first.learn("right one");
    let names = ["MAC".to_string()];
    assert_eq!(first.offer(at(1), false, &names).unwrap().len(), 3);
    first.refused(at(1));
    assert!(first.offer(at(1), true, &[]).is_none());
    assert!(first.offer(at(2), false, &[]).is_some());
    for n in 10..30 {
        first.refused(at(n));
    }
    assert!(first.offer(at(2), false, &[]).is_none(), "a crowd");
    assert!(first.offer(at(2), true, &[]).is_some(), "a friend");
    first.forget();
    assert!(first.offer(at(2), true, &[]).is_none());
    let off = First::new("me", Keep::No);
    off.learn("right one");
    assert!(off.offer(at(1), true, &[]).is_none());
}

/// Writes to the real keychain, so only when asked for.
#[test]
#[ignore]
fn the_keychain_keeps_it() {
    let user = "breezerdp-test";
    First::new(user, Keep::Keychain).learn("right one");
    let again = First::new(user, Keep::Keychain);
    let kept = again.hash.lock().unwrap().clone();
    again.forget();
    assert_eq!(kept, Some(hash("right one")));
    assert!(load(user).is_none());
    // What another program put there can be replaced, but not read. Nobody is
    // asked, so it does not take long.
    let start = Instant::now();
    let put = std::process::Command::new("security")
        .args(["add-generic-password", "-s", SERVICE, "-a", user])
        .args(["-w", &hash("another")])
        .status();
    assert!(put.unwrap().success());
    assert!(load(user).is_none());
    save(user, &hash("right one"));
    assert_eq!(load(user), Some(hash("right one")));
    delete(user);
    assert!(start.elapsed() < Duration::from_secs(5));
}
