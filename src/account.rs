//! Signing in with the password of the Linux user who runs this program.
//!
//! NLA needs the password itself on this side. Here the client sends it inside
//! TLS and the system checks it. The library would end the present session for
//! anybody who gets through TLS, so every connection has a server and a seat
//! of its own here, and leaves the others alone until its password was right.
use crate::{
    code::Codes,
    door,
    guests::{Guests, Place, Visitor, home},
    seat::Seat,
    session::{self, Host},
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
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UnixListener},
    sync::{Mutex as Queue, Notify, mpsc, oneshot},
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
/// More time for whoever has to find a phone.
const CODE_TIME: Duration = Duration::from_secs(120);
/// After a wrong password from an address nobody signed in from, before the
/// next check for any such address. Many addresses guess no faster than one.
const BRAKE: Duration = Duration::from_millis(250);
/// The same after a wrong code. There are only a million of them.
const CODE_BRAKE: Duration = Duration::from_secs(2);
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    No,
    /// The password was right, a code has to follow.
    Code,
    Yes,
}

/// Knows whom to let in. One for all connections.
struct Guard {
    /// Where the key for codes is, if there is one.
    folder: PathBuf,
    program: PathBuf,
    user: String,
    guests: Arc<Mutex<Guests>>,
    /// One check at a time for strangers, and one for addresses that somebody
    /// signed in from: a crowd makes only strangers wait.
    turns: [Arc<Queue<()>>; 2],
    /// One code at a time from strangers.
    codes: Arc<Queue<()>>,
    salt: [u8; 32],
}

impl Guard {
    fn new(folder: PathBuf, program: PathBuf, user: String) -> Self {
        Self {
            folder,
            program,
            user,
            guests: Arc::default(),
            turns: Default::default(),
            codes: Arc::default(),
            salt: rand::random(),
        }
    }

    async fn admits(
        self: &Arc<Self>,
        from: Visitor,
        credentials: &Credentials,
        origin: CredentialOrigin,
    ) -> Answer {
        // Some clients look first and ask for the password then.
        if origin != CredentialOrigin::ClientInfo || credentials.password.is_empty() {
            eprintln!("Sign-in without a password refused");
            return Answer::No;
        }
        let (guard, credentials) = (self.clone(), credentials.clone());
        let (tell, answer) = oneshot::channel();
        // On its own, so that a client that hangs up is counted all the same.
        tokio::spawn(async move {
            let friend = guard.guests.lock().unwrap().friend(from);
            let _turn = guard.turns[usize::from(friend)].lock().await;
            if tell.is_closed() {
                return;
            }
            let tried = guard.tries(from, &credentials).await;
            let _ = tell.send(tried.unwrap_or(Answer::No));
            if tried == Some(Answer::No) && !friend {
                sleep(BRAKE).await;
            }
        });
        answer.await.unwrap_or(Answer::No)
    }

    /// None if that was the last try from there for a while.
    async fn code(&self, from: Visitor, code: &str) -> Option<bool> {
        let friend = self.guests.lock().unwrap().friend(from);
        let turn = if friend {
            None
        } else {
            Some(self.codes.clone().lock_owned().await)
        };
        // From here to the end without a pause, so nobody can leave halfway.
        let mut guests = self.guests.lock().unwrap();
        if guests.closed(from, Instant::now()) {
            return None;
        }
        let right = Codes::load(&self.folder)
            .and_then(|codes| {
                let codes = codes.context("There is no key any more")?;
                let right = codes.accepts(code, SystemTime::now())?;
                Ok(right.then(|| codes.mark()))
            })
            .unwrap_or_else(|e| {
                eprintln!("The code could not be checked: {e:#}");
                None
            });
        guests.result(from, [0; 32], right.is_some(), Instant::now());
        if let Some(key) = right {
            guests.coded(from, key, SystemTime::now());
            return Some(true);
        }
        eprintln!("Sign-in from {from}: wrong code");
        if turn.is_some() {
            tokio::spawn(async move {
                let _turn = turn;
                sleep(CODE_BRAKE).await;
            });
        }
        (!guests.closed(from, Instant::now())).then_some(false)
    }

    /// None if the password was not looked at.
    async fn tries(&self, from: Visitor, credentials: &Credentials) -> Option<Answer> {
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
        let code = match Codes::load(&self.folder) {
            Ok(codes) => codes.is_some_and(|c| {
                let last = self.guests.lock().unwrap().code(from);
                c.asks(from) && !last.is_some_and(|last| c.spares(last, SystemTime::now()))
            }),
            Err(e) => {
                eprintln!("Sign-in refused: {e:#}");
                return None;
            }
        };
        if right && code {
            // Not signed in yet, so the wrong tries before this still count.
            return Some(Answer::Code);
        }
        let mut guests = self.guests.lock().unwrap();
        guests.result(from, hash, right, Instant::now());
        if !right {
            eprintln!("Sign-in from {from} failed: wrong name or password");
        }
        Some(if right { Answer::Yes } else { Answer::No })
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
    from: Visitor,
    /// A place among those at the door, given back by whoever signs in.
    stranger: Mutex<Option<Place>>,
    seat: Arc<Seat>,
    /// Codes from the page.
    codes: mpsc::UnboundedSender<String>,
}

impl Entry {
    /// Take the place of the present session. Only once.
    async fn enter(&self) -> bool {
        let mut present = self.present.lock().await;
        let Some(new) = self.new.lock().unwrap().take() else {
            return false;
        };
        self.stranger.lock().unwrap().take();
        if let Some(old) = present.replace(new) {
            old.leave().await;
        }
        true
    }

    /// Ends when this connection has to.
    async fn check_codes(&self, mut codes: mpsc::UnboundedReceiver<String>) {
        while let Some(code) = codes.recv().await {
            match self.guard.code(self.from, &code).await {
                Some(true) if self.enter().await => {
                    println!("Signed in with a code");
                    self.seat.unlock();
                }
                Some(false) => self.seat.wrong_code(),
                _ => return,
            }
        }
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
        let accept = match self.guard.admits(self.from, credentials, origin).await {
            Answer::No => false,
            Answer::Yes => self.enter().await,
            Answer::Code => {
                self.seat.lock(self.codes.clone());
                true
            }
        };
        Ok(if accept {
            CredentialDecision::Accept
        } else {
            CredentialDecision::Reject
        })
    }
}

/// Runs only after the validator said yes.
struct Welcome(Arc<Seat>);

impl ConnectionHandler for Welcome {
    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        let what = if self.0.locked() {
            "Code needed"
        } else {
            "Signed in"
        };
        println!("{what}: {}", info.client_name.escape_debug());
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

pub async fn serve(host: Host, folder: PathBuf, listener: TcpListener) -> Result<()> {
    // SAFETY: only reads a flag of this process.
    ensure!(
        unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) } == 0,
        "Passwords cannot be checked under NoNewPrivileges. Run breezerdp session setup again."
    );
    let guard = Arc::new(Guard::new(folder, CHECKER.into(), name()?));
    let host = Arc::new(host);
    let present = Arc::new(Queue::new(None));
    let door = host.link.then(|| door::open(&host.folder)).transpose()?;
    tokio::task::LocalSet::new()
        .run_until(async {
            if let Some(door) = door {
                let (host, guard, present) = (host.clone(), guard.clone(), present.clone());
                tokio::task::spawn_local(devices(door, host, guard, present));
            }
            loop {
                let (stream, peer) = match session::accept(&listener).await {
                    Ok(new) => new,
                    Err(e) => {
                        eprintln!("A connection failed: {e}");
                        continue;
                    }
                };
                let (host, guard, present) = (host.clone(), guard.clone(), present.clone());
                tokio::task::spawn_local(async move {
                    let from = Visitor::Address(home(peer.ip()));
                    connection(&host, guard, present, stream, from, peer.to_string()).await;
                });
            }
        })
        .await
}

/// Those who come through our tunnel.
async fn devices(
    door: UnixListener,
    host: Arc<Host>,
    guard: Arc<Guard>,
    present: Arc<Queue<Option<Session>>>,
) {
    loop {
        let mut stream = match door.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                eprintln!("A connection failed: {e}");
                sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let (host, guard, present) = (host.clone(), guard.clone(), present.clone());
        tokio::task::spawn_local(async move {
            match door::meet(&mut stream).await {
                Ok(key) => {
                    let from = Visitor::Device(key);
                    connection(&host, guard, present, stream, from, from.to_string()).await;
                }
                Err(e) => eprintln!("Turned away at the door for devices: {e:#}"),
            }
        });
    }
}

async fn connection<S>(
    host: &Host,
    guard: Arc<Guard>,
    present: Arc<Queue<Option<Session>>>,
    stream: S,
    from: Visitor,
    name: String,
) where
    S: AsyncRead + AsyncWrite + AsFd + Send + Sync + Unpin,
{
    // These go in the opposite order: the server, the seat, then the news.
    let (_here, gone) = oneshot::channel::<()>();
    let start = Instant::now();
    // Only a visitor with an address has one that UDP can go to.
    let udp = matches!(from, Visitor::Address(_));
    let seat = host.seat(udp);
    let mut leaving = Leaving(seat.seat.clone(), true);
    let mut server = host.server(&seat, false, udp, Box::new(Welcome(seat.seat.clone())));
    let cut = Arc::new(Notify::new());
    let place = Place::take(&guard.guests, from, cut.clone());
    let (codes, entered) = mpsc::unbounded_channel();
    let entry = Arc::new(Entry {
        guard,
        present,
        new: Mutex::new(Some(Session {
            seat: seat.seat.clone(),
            sender: server.event_sender().clone(),
            cut: cut.clone(),
            gone,
        })),
        from,
        stranger: Mutex::new(Some(place)),
        seat: seat.seat.clone(),
        codes,
    });
    server.set_credential_validator(Some(entry.clone()));
    let stranger = || entry.stranger.lock().unwrap().is_some();
    let line = stream.as_fd().try_clone_to_owned();
    let late = async {
        sleep(PATIENCE).await;
        if stranger() && entry.seat.locked() {
            sleep(CODE_TIME).await;
        }
        if !stranger() {
            std::future::pending::<()>().await;
        }
    };
    let end = tokio::select! {
        end = Box::pin(server.run_connection(stream)) => end.map_err(anyhow::Error::from),
        () = cut.notified() => {
            // Either somebody signed in, or too many are at the door.
            let why = if stranger() { "Its place was needed" } else { "Another client took over" };
            Err(anyhow::anyhow!(why))
        }
        () = late => Err(anyhow::anyhow!("No sign-in")),
        () = entry.check_codes(entered) => Err(anyhow::anyhow!("Too many wrong codes")),
    };
    leaving.1 = end.is_err();
    let why = end.err().map(|e| format!(": {e:#}")).unwrap_or_default();
    eprintln!("{name} left after {} s{why}", start.elapsed().as_secs());
    if stranger()
        && let Ok(line) = line
    {
        let _ = timeout(GOODBYE, last_words(line.into())).await;
    }
}

/// The server has dropped its end. Closing with something unread would throw
/// away the refusal before the client sees it.
/// All this does with it works for a Unix socket as well.
async fn last_words(line: std::net::TcpStream) -> std::io::Result<()> {
    let mut line = TcpStream::from_std(line)?;
    line.shutdown().await?;
    while line.read(&mut [0; 4096]).await? > 0 {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::IpAddr, os::unix::fs::PermissionsExt};

    /// Stands in for the program of the system. It wants "right one" and a
    /// zero byte, writes down each call, and hangs for "slow".
    fn guard(test: &str) -> (Arc<Guard>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("breeze-{test}-{}", std::process::id()));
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
        let guard = Arc::new(Guard::new(dir.clone(), program, "me".into()));
        (guard, dir)
    }

    const MINE: Visitor = at([10, 0, 0, 1]);

    const fn at([a, b, c, d]: [u8; 4]) -> Visitor {
        Visitor::Address(IpAddr::V4(std::net::Ipv4Addr::new(a, b, c, d)))
    }

    async fn ask(guard: &Arc<Guard>, user: &str, password: &str) -> bool {
        ask_from(MINE, guard, user, password).await
    }

    async fn ask_from(from: Visitor, guard: &Arc<Guard>, user: &str, password: &str) -> bool {
        answer(from, guard, user, password).await == Answer::Yes
    }

    async fn answer(from: Visitor, guard: &Arc<Guard>, user: &str, password: &str) -> Answer {
        let credentials = Credentials {
            username: user.into(),
            password: password.into(),
            domain: None,
        };
        guard
            .admits(from, &credentials, CredentialOrigin::ClientInfo)
            .await
    }

    #[tokio::test]
    async fn the_system_decides_about_passwords() {
        let (guard, dir) = guard("checker");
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
        assert_eq!(guard.admits(MINE, &delegated, origin).await, Answer::No);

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
        // Only that address: the owner still gets in from another one.
        let other = at([10, 0, 0, 2]);
        assert!(ask_from(other, &guard, "me", "right one").await);
        assert!(!ask(&guard, "me", "right one").await, "still closed");

        // With codes the password is only the first half, and does not make
        // up for wrong ones before.
        let other = at([10, 0, 0, 3]);
        let home = at([192, 168, 0, 1]);
        let key = b"JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP\n192.168.0.0/16";
        session::write_private(&dir.join("code"), key).unwrap();
        assert!(ask_from(home, &guard, "me", "right one").await);
        for i in 0..4 {
            assert_eq!(answer(other, &guard, "me", "right one").await, Answer::Code);
            assert_eq!(guard.code(other, "").await, Some(false), "{i}");
        }
        assert!(!guard.guests.lock().unwrap().friend(other));
        assert_eq!(answer(other, &guard, "me", "right one").await, Answer::Code);
        assert_eq!(guard.code(other, "12345").await, None, "the fifth");
        assert_eq!(answer(other, &guard, "me", "right one").await, Answer::No);
        assert!(ask_from(home, &guard, "me", "right one").await);
        // A damaged key lets nobody in, not even from home.
        session::write_private(&dir.join("code"), b"?").unwrap();
        assert!(!ask_from(home, &guard, "me", "right one").await);

        // A checker that hangs or is missing admits nobody.
        let start = Instant::now();
        assert!(check(&guard.program, "me", "slow").is_err());
        assert!(start.elapsed() < CHECK * 2);
        assert!(check(&dir.join("none"), "me", "right one").is_err());
        assert!(check(&guard.program, "me", "broken").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_device_locks_only_itself_and_is_always_asked_for_a_code() {
        let (guard, dir) = guard("devices");
        let [one, two] = [Visitor::Device([1; 32]), Visitor::Device([2; 32])];
        let here = at([127, 0, 0, 1]);
        for wrong in ["1", "2", "3", "4", "5"] {
            assert!(!ask_from(one, &guard, "me", wrong).await);
        }
        assert!(!ask_from(one, &guard, "me", "right one").await, "closed");
        assert!(ask_from(two, &guard, "me", "right one").await);
        assert!(ask_from(here, &guard, "me", "right one").await);

        let key = b"JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP\n127.0.0.0/8\n0.0.0.0/0\n::/0";
        session::write_private(&dir.join("code"), key).unwrap();
        assert!(ask_from(here, &guard, "me", "right one").await);
        assert_eq!(answer(two, &guard, "me", "right one").await, Answer::Code);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
