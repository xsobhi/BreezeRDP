//! Signing in with the password of the Linux user who runs this program.
//!
//! NLA needs the password itself on this side. Here the client sends it inside
//! TLS and the system checks it. The library would end the present session for
//! anybody who gets through TLS, so every connection has a server and a seat
//! of its own here, and leaves the others alone until its password was right.
use crate::{
    seat::Seat,
    session::{self, Host, Tries},
};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode};
use ironrdp_server::{
    ConnectionHandler, ConnectionInfo, CredentialDecision, CredentialOrigin,
    CredentialValidationError, CredentialValidator, Credentials, ServerEvent,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::CStr,
    io::Write,
    net::SocketAddr,
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex as Queue, Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

/// Belongs to PAM. It may read the shadow file, and checks the password of the
/// user who calls it.
pub const CHECKER: &str = "/usr/sbin/unix_chkpwd";
const CHECK: Duration = Duration::from_secs(5);
/// PAM takes no longer ones.
const LONGEST: usize = 511;
/// From the first byte to the right password. Some clients ask for it meanwhile.
const PATIENCE: Duration = Duration::from_secs(30);
/// Clients that are refused try the same password again by themselves.
const AGAIN: Duration = Duration::from_secs(10);
/// Connections at a time that have not signed in.
const STRANGERS: usize = 8;
/// For the present session to say goodbye.
const GOODBYE: Duration = Duration::from_millis(750);

/// The name of the user who runs this program.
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

/// Blocks until the system has an answer.
fn check(program: &Path, user: &str, password: &str) -> Result<bool> {
    ensure!(
        password.len() <= LONGEST && !password.contains('\0'),
        "Unusable password"
    );
    let mut given = Zeroizing::new(Vec::with_capacity(LONGEST + 1));
    given.extend(password.as_bytes());
    given.push(0);
    let mut checker = Command::new(program)
        .args([user, "nonull"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Cannot run {}", program.display()))?;
    // It fits into the pipe. Whether it was read shows in the answer.
    let _ = checker.stdin.take().expect("piped").write_all(&given);
    let end = Instant::now() + CHECK;
    loop {
        if let Some(status) = checker.try_wait()? {
            return match status.code() {
                Some(0) => Ok(true),
                // PAM_AUTH_ERR. Anything else is trouble, not an answer.
                Some(7) => Ok(false),
                _ => bail!("{} failed: {status}", program.display()),
            };
        }
        if Instant::now() > end {
            let _ = checker.kill();
            let _ = checker.wait();
            bail!("{} does not answer", program.display());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Knows whom to let in. One for all connections.
struct Guard {
    program: PathBuf,
    user: String,
    /// Held during a check, so that many connections get no more tries.
    tries: Queue<Tries>,
    /// The last wrong name and password, as a hash that means nothing elsewhere.
    wrong: Mutex<Option<([u8; 32], Instant)>>,
    salt: [u8; 32],
}

impl Guard {
    async fn admits(&self, credentials: &Credentials, origin: CredentialOrigin) -> bool {
        // Some clients look first and ask for the password then.
        if origin != CredentialOrigin::ClientInfo || credentials.password.is_empty() {
            eprintln!("Sign-in without a password refused");
            return false;
        }
        let mut tries = self.tries.lock().await;
        if tries.closed(Instant::now()) {
            eprintln!("Sign-in refused, too many wrong passwords");
            return false;
        }
        let mut hash = Sha256::new_with_prefix(self.salt);
        hash.update(&credentials.username);
        hash.update([0]);
        hash.update(&credentials.password);
        let hash: [u8; 32] = hash.finalize().into();
        let same = |(wrong, at): ([u8; 32], Instant)| wrong == hash && at.elapsed() < AGAIN;
        if self.wrong.lock().unwrap().is_some_and(same) {
            eprintln!("Sign-in refused, the same wrong password again");
            return false;
        }
        let right = if credentials.username == self.user {
            let password = Zeroizing::new(credentials.password.clone());
            let (program, user) = (self.program.clone(), self.user.clone());
            let checked =
                tokio::task::spawn_blocking(move || check(&program, &user, &password)).await;
            match checked.map_err(anyhow::Error::from).flatten() {
                Ok(right) => right,
                Err(e) => {
                    eprintln!("The password could not be checked: {e:#}");
                    false
                }
            }
        } else {
            false
        };
        tries.result(right, Instant::now());
        if !right {
            *self.wrong.lock().unwrap() = Some((hash, Instant::now()));
            eprintln!("Sign-in failed: wrong name or password");
        }
        right
    }
}

/// The session that somebody has signed in to.
struct Session {
    seat: Arc<Seat>,
    sender: mpsc::UnboundedSender<ServerEvent>,
    cut: Arc<Notify>,
    /// Ends when nothing of the session is left.
    gone: oneshot::Receiver<()>,
}

impl Session {
    async fn leave(mut self) {
        self.seat.admitted();
        let _ = self
            .sender
            .send(ServerEvent::Disconnect(ErrorInfo::ProtocolIndependentCode(
                ProtocolIndependentCode::DisconnectedByOtherconnection,
            )));
        if timeout(GOODBYE, &mut self.gone).await.is_err() {
            self.cut.notify_one();
            let _ = self.gone.await;
        }
    }
}

/// One connection at the door.
struct Entry {
    guard: Arc<Guard>,
    present: Arc<Queue<Option<Session>>>,
    new: Mutex<Option<Session>>,
    /// A place among the strangers, given back by whoever signs in.
    stranger: Arc<Mutex<Option<OwnedSemaphorePermit>>>,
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
        if !self.guard.admits(credentials, origin).await {
            return Ok(CredentialDecision::Reject);
        }
        let mut present = self.present.lock().await;
        let Some(new) = self.new.lock().unwrap().take() else {
            return Ok(CredentialDecision::Reject);
        };
        self.stranger.lock().unwrap().take();
        if let Some(old) = present.replace(new) {
            old.leave().await;
        }
        Ok(CredentialDecision::Accept)
    }
}

/// Runs only after the validator said yes.
struct Welcome(Arc<Seat>);

impl ConnectionHandler for Welcome {
    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        println!("Signed in: {}", info.client_name.escape_debug());
        self.0.connected(info);
    }
}

/// Clears the seat, however the connection ends.
struct Leaving(Arc<Seat>, bool);

impl Drop for Leaving {
    fn drop(&mut self) {
        self.0.disconnected(self.1);
    }
}

pub async fn serve(host: Host, listener: TcpListener) -> Result<()> {
    // SAFETY: only reads a flag of this process.
    ensure!(
        unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) } == 0,
        "Passwords cannot be checked under NoNewPrivileges. Run breezerdp session setup again."
    );
    let guard = Arc::new(Guard {
        program: CHECKER.into(),
        user: name()?,
        tries: Queue::default(),
        wrong: Mutex::default(),
        salt: rand::random(),
    });
    let host = Arc::new(host);
    let present = Arc::new(Queue::new(None));
    let strangers = Arc::new(Semaphore::new(STRANGERS));
    tokio::task::LocalSet::new()
        .run_until(async {
            loop {
                let place = strangers.clone().acquire_owned().await?;
                let (stream, peer) = match session::accept(&listener).await {
                    Ok(new) => new,
                    Err(e) => {
                        eprintln!("A connection failed: {e}");
                        continue;
                    }
                };
                let (host, guard, present) = (host.clone(), guard.clone(), present.clone());
                tokio::task::spawn_local(async move {
                    connection(&host, guard, present, place, stream, peer).await;
                });
            }
        })
        .await
}

async fn connection(
    host: &Host,
    guard: Arc<Guard>,
    present: Arc<Queue<Option<Session>>>,
    place: OwnedSemaphorePermit,
    stream: TcpStream,
    peer: SocketAddr,
) {
    // These go in the opposite order: the server, the seat, then the news.
    let (_here, gone) = oneshot::channel::<()>();
    let start = Instant::now();
    let seat = host.seat();
    let mut leaving = Leaving(seat.seat.clone(), true);
    let mut server = host.server(&seat, false, Box::new(Welcome(seat.seat.clone())));
    let cut = Arc::new(Notify::new());
    let stranger = Arc::new(Mutex::new(Some(place)));
    let entry = Entry {
        guard,
        present,
        new: Mutex::new(Some(Session {
            seat: seat.seat.clone(),
            sender: server.event_sender().clone(),
            cut: cut.clone(),
            gone,
        })),
        stranger: stranger.clone(),
    };
    server.set_credential_validator(Some(Arc::new(entry)));
    let line = stream.as_fd().try_clone_to_owned();
    let late = async {
        sleep(PATIENCE).await;
        if stranger.lock().unwrap().is_none() {
            std::future::pending::<()>().await;
        }
    };
    let end = tokio::select! {
        end = Box::pin(server.run_connection(stream)) => end.map_err(anyhow::Error::from),
        () = cut.notified() => Err(anyhow::anyhow!("Another client took over")),
        () = late => Err(anyhow::anyhow!("No sign-in")),
    };
    leaving.1 = end.is_err();
    let why = end.err().map(|e| format!(": {e:#}")).unwrap_or_default();
    eprintln!("{peer} left after {} s{why}", start.elapsed().as_secs());
    if stranger.lock().unwrap().is_some()
        && let Ok(line) = line
    {
        let _ = timeout(GOODBYE, last_words(line.into())).await;
    }
}

/// The server has dropped its end. Closing with something unread would throw
/// away the refusal before the client sees it.
async fn last_words(line: std::net::TcpStream) -> std::io::Result<()> {
    let mut line = TcpStream::from_std(line)?;
    line.shutdown().await?;
    while line.read(&mut [0; 4096]).await? > 0 {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for the program of the system. It wants "right one" and a
    /// zero byte, writes down each call, and hangs for "slow".
    fn guard() -> (Guard, PathBuf) {
        let dir = std::env::temp_dir().join(format!("breeze-checker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("checker");
        let text = "#!/bin/sh
echo \"$@\" >> \"${0%/*}/calls\"
given=$(/usr/bin/od -An -c | /usr/bin/tr -d ' \\n')
[ \"$given\" = 'slow\\0' ] && exec /bin/sleep 60
[ \"$given\" = 'broken\\0' ] && exit 4
[ \"$given\" = 'rightone\\0' ] || exit 7
";
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let guard = Guard {
            program,
            user: "me".into(),
            tries: Queue::default(),
            wrong: Mutex::default(),
            salt: [1; 32],
        };
        (guard, dir)
    }

    async fn ask(guard: &Guard, user: &str, password: &str) -> bool {
        let credentials = Credentials {
            username: user.into(),
            password: password.into(),
            domain: None,
        };
        guard
            .admits(&credentials, CredentialOrigin::ClientInfo)
            .await
    }

    #[tokio::test]
    async fn the_system_decides_about_passwords() {
        let (guard, dir) = guard();
        let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        assert!(!ask(&guard, "me", "").await);
        assert!(!ask(&guard, "root", "right one").await);
        assert!(!ask(&guard, "me", "right one\0").await);
        assert_eq!(calls(), "", "asked without need");
        assert!(ask(&guard, "me", "right one").await);
        assert_eq!(calls(), "me nonull\n");
        let delegated = Credentials {
            username: "me".into(),
            password: "right one".into(),
            domain: None,
        };
        let origin = CredentialOrigin::CredSspDelegated;
        assert!(!guard.admits(&delegated, origin).await);

        // The same one again is no new try.
        for _ in 0..9 {
            assert!(!ask(&guard, "me", "wrong").await);
        }
        assert!(ask(&guard, "me", "right one").await);
        assert_eq!(calls().lines().count(), 3);
        for wrong in ["1", "2", "3", "4", "5"] {
            assert!(!ask(&guard, "me", wrong).await);
        }
        let before = calls();
        assert!(!ask(&guard, "me", "right one").await, "closed by now");
        assert_eq!(calls(), before);

        // A checker that hangs or is missing admits nobody.
        let start = Instant::now();
        assert!(check(&guard.program, "me", "slow").is_err());
        assert!(start.elapsed() < CHECK * 2);
        assert!(check(&dir.join("none"), "me", "right one").is_err());
        assert!(check(&guard.program, "me", "broken").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
