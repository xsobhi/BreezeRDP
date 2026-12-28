//! Signing in with the name and password of the Mac user who runs this program.
//!
//! The client sends the password inside TLS, macOS checks it, and the lock
//! screen gets it. Nothing of it is kept, unless NLA is wanted: see `first`.
//! Every connection has a server of its own and leaves the others alone until
//! its password was right.
use crate::{
    guests::{Guests, Place, Visitor, home},
    mac::{
        allow,
        first::{First, Keep},
    },
    trust,
};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_server::{
    CredentialDecision, CredentialOrigin, CredentialValidationError, CredentialValidator,
    Credentials,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    net::IpAddr,
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as Queue, Notify, oneshot};
use zeroize::Zeroizing;

/// After a wrong password from an address nobody signed in from, before the
/// next check for any such address: from outside, and from the own network.
/// Many addresses guess no faster than one.
const BRAKES: [Duration; 2] = [Duration::from_secs(1), Duration::from_millis(250)];
/// A shorter password opens only from the own network, unless this file is in
/// the settings folder. It is looked for at each sign-in, so it counts at once.
const SHORTEST: usize = 8;
const SHORT_TOO: &str = "short-password-outside.txt";
/// For macOS to answer.
const CHECK: Duration = Duration::from_secs(15);

#[repr(C)]
struct Talk {
    ask: extern "C" fn(c_int, *const *const c_void, *mut *mut c_void, *mut c_void) -> c_int,
    with: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        talk: *const Talk,
        out: *mut *mut c_void,
    ) -> c_int;
    fn pam_set_item(pam: *mut c_void, kind: c_int, value: *const c_void) -> c_int;
    fn pam_authenticate(pam: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pam: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pam: *mut c_void, status: c_int) -> c_int;
}

/// It has the password already and gets no other answers.
extern "C" fn silent(
    _: c_int,
    _: *const *const c_void,
    _: *mut *mut c_void,
    _: *mut c_void,
) -> c_int {
    const CONVERSATION_ERROR: c_int = 6;
    CONVERSATION_ERROR
}

/// The short name of the user who runs this program.
pub fn name() -> Result<String> {
    // SAFETY: nothing else in this program asks for users, and the text is
    // copied at once.
    let name = unsafe {
        let user = libc::getpwuid(libc::geteuid());
        ensure!(!user.is_null(), "This user has no name");
        CStr::from_ptr((*user).pw_name).to_owned()
    };
    Ok(name.into_string()?)
}

/// Blocks until macOS has an answer. Its service "checkpw" is there for
/// programs without special rights that look at a password.
fn check(user: &str, password: &str) -> Result<bool> {
    const PASSWORD: c_int = 6;
    const QUIET: c_int = c_int::MIN;
    /// Not allowed, too many, wrong, too weak, unknown, credentials, expired.
    const NO: [c_int; 7] = [7, 8, 9, 11, 13, 16, 17];
    let user = CString::new(user)?;
    let mut given = Zeroizing::new(Vec::with_capacity(password.len() + 1));
    given.extend(password.as_bytes());
    ensure!(
        !given.is_empty() && !given.contains(&0),
        "Unusable password"
    );
    given.push(0);
    let talk = Talk {
        ask: silent,
        with: null_mut(),
    };
    let mut pam = null_mut();
    // SAFETY: all texts end with a zero and live to the end, as does `talk`.
    let status = unsafe {
        let started = pam_start(c"checkpw".as_ptr(), user.as_ptr(), &talk, &mut pam);
        ensure!(
            started == 0 && !pam.is_null(),
            "PAM does not start: {started}"
        );
        let mut status = pam_set_item(pam, PASSWORD, given.as_ptr().cast());
        if status == 0 {
            status = pam_authenticate(pam, QUIET);
        }
        // Right, but perhaps the account is closed.
        if status == 0 {
            status = pam_acct_mgmt(pam, QUIET);
        }
        pam_set_item(pam, PASSWORD, null());
        pam_end(pam, status);
        status
    };
    match status {
        0 => Ok(true),
        no if NO.contains(&no) => Ok(false),
        other => bail!("PAM failed: {other}"),
    }
}

/// Knows whom to let in. One for all connections.
pub struct Guard {
    pub user: String,
    check: fn(&str, &str) -> Result<bool>,
    /// A short password is enough from outside as well.
    short_too: fn() -> bool,
    /// What to do with the right password before the desktop is shown.
    unlock: fn(&str),
    /// For clients that ask for the password before they connect.
    first: First,
    guests: Arc<Mutex<Guests>>,
    /// One check at a time for strangers from outside, for those from the own
    /// network, and for addresses that somebody signed in from. A crowd makes
    /// only its own kind wait.
    turns: [Queue<()>; 3],
    /// The connection that has signed in.
    present: Queue<Option<Session>>,
    salt: [u8; 32],
}

struct Session {
    cut: Arc<Notify>,
    /// Ends when nothing of the session is left.
    gone: oneshot::Receiver<()>,
}

/// Short passwords open from outside too.
pub fn short_too() -> bool {
    trust::config_file(SHORT_TOO).is_ok_and(|path| path.exists())
}

impl Guard {
    pub fn new(nla: bool) -> Result<Self> {
        let mut guard = Self::with(name()?, check, short_too);
        if nla {
            guard.first = First::new(&guard.user, Keep::Keychain);
        } else {
            First::clean(&guard.user);
        }
        guard.unlock = super::unlock::unlock;
        Ok(guard)
    }

    fn with(user: String, check: fn(&str, &str) -> Result<bool>, short_too: fn() -> bool) -> Self {
        Self {
            first: First::new(&user, Keep::No),
            user,
            check,
            short_too,
            unlock: |_| {},
            guests: Arc::default(),
            turns: Default::default(),
            present: Queue::default(),
            salt: rand::random(),
        }
    }

    /// See `First::restart`.
    pub fn restart(&self) -> std::io::Error {
        self.first.restart()
    }

    /// Too many wrong passwords came from there.
    pub fn closed(&self, from: IpAddr) -> bool {
        let from = Visitor::Address(home(from));
        self.guests.lock().unwrap().closed(from, Instant::now())
    }

    /// What NLA needs for a visitor, or None to do without.
    pub fn offer(&self, from: IpAddr, at: IpAddr) -> Option<Vec<Credentials>> {
        let from = Visitor::Address(home(from));
        let friend = self.guests.lock().unwrap().friend(from);
        let mut names = vec![at.to_canonical().to_string(), "WORKGROUP".into()];
        names.extend(super::hostname());
        self.first.offer(from, friend, &names)
    }

    /// NLA took neither the name nor the password.
    pub fn refused(&self, from: IpAddr) {
        let from = Visitor::Address(home(from));
        eprintln!("Sign-in from {from} failed before the desktop: wrong name or password");
        self.first.refused(from);
        let mut guests = self.guests.lock().unwrap();
        guests.result(from, rand::random(), false, Instant::now());
    }

    async fn admits(
        self: &Arc<Self>,
        from: IpAddr,
        credentials: &Credentials,
        origin: CredentialOrigin,
    ) -> bool {
        // Some clients look first and ask for the password then.
        if credentials.password.is_empty() {
            eprintln!("Sign-in without a password refused");
            return false;
        }
        let (guard, credentials) = (self.clone(), credentials.clone());
        let (tell, answer) = oneshot::channel();
        // On its own, so that a client that hangs up is counted all the same.
        tokio::spawn(async move {
            let near = usize::from(allow::near(from));
            let visitor = Visitor::Address(home(from));
            let friend = guard.guests.lock().unwrap().friend(visitor);
            let _turn = guard.turns[if friend { 2 } else { near }].lock().await;
            if tell.is_closed() {
                return;
            }
            let tried = guard.tries(visitor, near == 1, &credentials).await;
            if tried == Some(false) && origin == CredentialOrigin::CredSspDelegated {
                guard.first.forget();
            }
            let _ = tell.send(tried == Some(true));
            if tried == Some(false) && !friend {
                tokio::time::sleep(BRAKES[near]).await;
            }
        });
        answer.await.unwrap_or(false)
    }

    /// None if the password was not looked at.
    async fn tries(&self, from: Visitor, near: bool, credentials: &Credentials) -> Option<bool> {
        let mut hash = Sha256::new_with_prefix(self.salt);
        hash.update(&credentials.username);
        hash.update([0]);
        hash.update(&credentials.password);
        let hash: [u8; 32] = hash.finalize().into();
        {
            let guests = self.guests.lock().unwrap();
            if guests.closed(from, Instant::now()) {
                eprintln!("Sign-in from {from} refused, too many wrong passwords");
                return None;
            }
            if guests.repeats(from, &hash, Instant::now()) {
                eprintln!("Sign-in from {from} refused, the same wrong password again");
                return None;
            }
        }
        let password = Zeroizing::new(credentials.password.clone());
        let (check, user) = (self.check, self.user.clone());
        let checked = tokio::task::spawn_blocking(move || check(&user, &password));
        let checked = async { tokio::time::timeout(CHECK, checked).await?? };
        // A wrong name takes as long as a wrong password.
        let right = match checked.await.context("The password could not be checked") {
            Ok(right) => right && credentials.username.eq_ignore_ascii_case(&self.user),
            // No answer is not a wrong password.
            Err(e) => {
                eprintln!("{e:#}");
                return None;
            }
        };
        // Told apart only here, not to whoever guesses.
        let short = right
            && !near
            && credentials.password.chars().count() < SHORTEST
            && !(self.short_too)();
        if right {
            self.first.learn(&credentials.password);
        }
        let right = right && !short;
        let mut guests = self.guests.lock().unwrap();
        guests.result(from, hash, right, Instant::now());
        if short {
            eprintln!(
                "Sign-in from {from} refused: from outside the password needs {SHORTEST} characters"
            );
        } else if !right {
            eprintln!("Sign-in from {from} failed: wrong name or password");
        }
        Some(right)
    }
}

/// One connection at the door.
pub struct Entry {
    guard: Arc<Guard>,
    from: IpAddr,
    new: Mutex<Option<Session>>,
    /// A place among those at the door, given back by whoever signs in.
    place: Mutex<Option<Place>>,
}

impl Entry {
    /// `cut` is told when this connection has to end. What comes back has to be
    /// dropped last of all, for the next one waits for that.
    pub fn new(guard: Arc<Guard>, from: IpAddr, cut: &Arc<Notify>) -> (Self, oneshot::Sender<()>) {
        let (here, gone) = oneshot::channel();
        let place = Place::take(&guard.guests, Visitor::Address(home(from)), cut.clone());
        let cut = cut.clone();
        let new = Mutex::new(Some(Session { cut, gone }));
        let place = Mutex::new(Some(place));
        let entry = Self {
            guard,
            from,
            new,
            place,
        };
        (entry, here)
    }

    /// Take the place of the present session. Only once.
    async fn enter(&self) -> bool {
        let mut present = self.guard.present.lock().await;
        let Some(new) = self.new.lock().unwrap().take() else {
            return false;
        };
        self.place.lock().unwrap().take();
        if let Some(old) = present.replace(new) {
            old.cut.notify_one();
            let _ = old.gone.await;
        }
        true
    }
}

#[async_trait::async_trait]
impl CredentialValidator for Entry {
    async fn validate(
        &self,
        _: &Credentials,
    ) -> Result<CredentialDecision, CredentialValidationError> {
        Ok(CredentialDecision::Reject)
    }

    async fn validate_received(
        &self,
        credentials: &Credentials,
        origin: CredentialOrigin,
    ) -> Result<CredentialDecision, CredentialValidationError> {
        let right = self.guard.admits(self.from, credentials, origin).await;
        Ok(if right && self.enter().await {
            let password = Zeroizing::new(credentials.password.clone());
            let unlock = self.guard.unlock;
            let _ = tokio::task::spawn_blocking(move || unlock(&password)).await;
            CredentialDecision::Accept
        } else {
            CredentialDecision::Reject
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Lets "me" in with "right one", and with "short".
    pub fn guard() -> Arc<Guard> {
        guard_with(|| false)
    }

    /// Keeps what NLA needs, but not in the keychain.
    pub fn guard_with_nla() -> Arc<Guard> {
        let mut guard = Arc::into_inner(guard()).unwrap();
        guard.first = First::new("me", Keep::Here);
        Arc::new(guard)
    }

    fn guard_with(short_too: fn() -> bool) -> Arc<Guard> {
        let check = |user: &str, password: &str| {
            ensure!(password != "broken", "no answer");
            Ok(user == "me" && ["right one", "short"].contains(&password))
        };
        Arc::new(Guard::with("me".into(), check, short_too))
    }

    #[tokio::test]
    async fn the_owner_may_let_short_ones_in() {
        let credentials = |password: &str| Credentials {
            username: "me".into(),
            password: password.into(),
            domain: None,
        };
        let sent = CredentialOrigin::ClientInfo;
        for (guard, opens) in [(guard(), false), (guard_with(|| true), true)] {
            let from = [203, 0, 113, 3].into();
            assert_eq!(guard.admits(from, &credentials("short"), sent).await, opens);
            let from = [203, 0, 113, 4].into();
            assert!(!guard.admits(from, &credentials("wrong"), sent).await);
        }
    }

    #[test]
    fn macos_answers() {
        assert!(!name().unwrap().is_empty());
        // Nobody real, so no account counts a wrong try.
        assert!(!check("breezerdp-nobody", "wrong").unwrap());
        assert!(check("breezerdp-nobody", "").is_err());
        assert!(check("breezerdp-nobody", "a\0b").is_err());
    }

    #[tokio::test]
    async fn only_the_right_password_opens() {
        let guard = guard();
        let at = |n| std::net::Ipv4Addr::new(10, 0, 0, n).into();
        let ask = async |n: u8, user: &str, password: &str, origin| {
            let credentials = Credentials {
                username: user.into(),
                password: password.into(),
                domain: None,
            };
            guard.admits(at(n), &credentials, origin).await
        };
        let sent = CredentialOrigin::ClientInfo;
        assert!(ask(1, "me", "right one", sent).await);
        assert!(!ask(1, "you", "right one", sent).await);
        assert!(!ask(1, "me", "", sent).await);
        // Trouble with the check lets nobody in and locks nobody out.
        for _ in 0..8 {
            assert!(!ask(2, "me", "broken", sent).await);
        }
        assert!(ask(2, "me", "right one", sent).await);
        for n in 0..5 {
            assert!(!ask(3, "me", &format!("wrong {n}"), sent).await);
        }
        assert!(!ask(3, "me", "right one", sent).await, "not closed");
        assert!(ask(1, "me", "right one", sent).await, "closed for others");
    }

    #[tokio::test]
    async fn only_the_right_password_reaches_the_lock_screen() {
        static TYPED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut guard = Arc::into_inner(guard()).unwrap();
        guard.unlock = |password| TYPED.lock().unwrap().push(password.into());
        let guard = Arc::new(guard);
        for password in ["wrong", "", "broken", "right one"] {
            let from = [10, 0, 0, 1].into();
            let (entry, _here) = Entry::new(guard.clone(), from, &Arc::default());
            let credentials = Credentials {
                username: "me".into(),
                password: password.into(),
                domain: None,
            };
            let sent = CredentialOrigin::ClientInfo;
            let _ = entry.validate_received(&credentials, sent).await;
        }
        assert_eq!(*TYPED.lock().unwrap(), ["right one"]);
    }

    #[tokio::test]
    async fn a_crowd_outside_guesses_no_faster_than_one() {
        let guard = guard();
        let ask = async |address: [u8; 4], password: &str| {
            let credentials = Credentials {
                username: "me".into(),
                password: password.into(),
                domain: None,
            };
            let origin = CredentialOrigin::ClientInfo;
            guard.admits(address.into(), &credentials, origin).await
        };
        let start = Instant::now();
        assert!(!ask([203, 0, 113, 1], "wrong").await);
        // The own network does not wait for them.
        assert!(ask([10, 0, 0, 1], "short").await);
        assert!(start.elapsed() < BRAKES[0]);
        assert!(ask([203, 0, 113, 2], "right one").await);
        assert!(start.elapsed() >= BRAKES[0]);
        // Too short for outside, and counted there like a wrong one.
        assert!(!ask([203, 0, 113, 3], "short").await);
        let start = Instant::now();
        assert!(ask([203, 0, 113, 2], "right one").await, "a friend");
        assert!(start.elapsed() < BRAKES[0]);
        for n in 0..5 {
            ask([10, 0, 0, 9], &format!("wrong {n}")).await;
        }
        assert!(guard.closed([10, 0, 0, 9].into()));
        assert!(!guard.closed([10, 0, 0, 1].into()));
    }
}
