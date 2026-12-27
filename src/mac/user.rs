//! Signing in with the name and password of the Mac user who runs this program.
//!
//! NLA needs the password itself on this side. Here the client sends it inside
//! TLS, macOS checks it, and nothing of it is kept.
use crate::guests::{Guests, Visitor, home};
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
use zeroize::Zeroizing;

/// After a wrong password, before the answer.
const BRAKE: Duration = Duration::from_millis(500);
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
    guests: Mutex<Guests>,
    salt: [u8; 32],
}

impl Guard {
    pub fn new() -> Result<Self> {
        Ok(Self::with(name()?, check))
    }

    fn with(user: String, check: fn(&str, &str) -> Result<bool>) -> Self {
        Self {
            user,
            check,
            guests: Mutex::default(),
            salt: rand::random(),
        }
    }

    async fn admits(
        &self,
        from: Visitor,
        credentials: &Credentials,
        origin: CredentialOrigin,
    ) -> bool {
        // Some clients look first and ask for the password then.
        if origin != CredentialOrigin::ClientInfo || credentials.password.is_empty() {
            eprintln!("Sign-in without a password refused");
            return false;
        }
        let mut hash = Sha256::new_with_prefix(self.salt);
        hash.update(&credentials.username);
        hash.update([0]);
        hash.update(&credentials.password);
        let hash: [u8; 32] = hash.finalize().into();
        {
            let guests = self.guests.lock().unwrap();
            if guests.closed(from, Instant::now()) {
                eprintln!("Sign-in from {from} refused, too many wrong passwords");
                return false;
            }
            if guests.repeats(from, &hash, Instant::now()) {
                eprintln!("Sign-in from {from} refused, the same wrong password again");
                return false;
            }
        }
        let right = credentials.username == self.user && {
            let password = Zeroizing::new(credentials.password.clone());
            let (check, user) = (self.check, self.user.clone());
            let checked = tokio::task::spawn_blocking(move || check(&user, &password));
            let checked = async { tokio::time::timeout(CHECK, checked).await?? };
            match checked.await.context("The password could not be checked") {
                Ok(right) => right,
                // No answer is not a wrong password.
                Err(e) => {
                    eprintln!("{e:#}");
                    return false;
                }
            }
        };
        self.guests
            .lock()
            .unwrap()
            .result(from, hash, right, Instant::now());
        if !right {
            eprintln!("Sign-in from {from} failed: wrong name or password");
            tokio::time::sleep(BRAKE).await;
        }
        right
    }
}

/// One connection at the door.
pub struct Entry {
    guard: Arc<Guard>,
    from: Visitor,
}

impl Entry {
    pub fn new(guard: Arc<Guard>, from: IpAddr) -> Self {
        let from = Visitor::Address(home(from));
        Self { guard, from }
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
        Ok(if self.guard.admits(self.from, credentials, origin).await {
            CredentialDecision::Accept
        } else {
            CredentialDecision::Reject
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Lets "me" in with "right one".
    pub fn guard() -> Arc<Guard> {
        Arc::new(Guard::with("me".into(), |user, password| {
            ensure!(password != "broken", "no answer");
            Ok(user == "me" && password == "right one")
        }))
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
        let at = |n| Visitor::Address(std::net::Ipv4Addr::new(10, 0, 0, n).into());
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
}
