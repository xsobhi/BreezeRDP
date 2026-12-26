//! The viewer's end: one local connection, and new ways to the far computer
//! for as long as it lasts.
use super::{
    array,
    carry::Session,
    hello::{Kind, hello},
    net::{self, Net},
    way::{self, FIRST, No},
};
use anyhow::{Context, Result, bail};
use iroh::Endpoint;
use iroh_base::{PublicKey, SecretKey};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    time::{sleep, timeout},
};

/// Without any connection for this long, the session is lost.
pub const LOST: Duration = Duration::from_secs(120);
/// It may be starting, so this one is worth another try later.
pub const BUSY: &str =
    "The remote desktop on the other computer does not answer, or too many are open.";
pub const OK: u8 = 0;
pub const UNKNOWN: u8 = 1;
pub const REFUSED: u8 = 2;
/// again, id, attempt, got
pub const OPENING: usize = 29;
/// status, got
pub const ANSWER: usize = 9;

/// What a person may want to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Opening,
    Direct,
    /// Through the meeting server.
    Server,
    /// The line is gone, the session is kept.
    Away,
}

impl State {
    pub const ALL: [Self; 4] = [Self::Opening, Self::Direct, Self::Server, Self::Away];

    pub fn words(self) -> &'static str {
        match self {
            Self::Opening => "Connecting…",
            Self::Direct => "Connected directly",
            Self::Server => "Connected through the server",
            Self::Away => "Back in a moment",
        }
    }
}

/// A paired computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Far {
    pub home: PublicKey,
    pub server: String,
    pub udp: bool,
}

struct Dial<'a> {
    net: Net,
    far: Far,
    device: &'a SecretKey,
    id: [u8; 16],
    session: Arc<Session>,
    attempt: u32,
    started: bool,
    worked: Instant,
    patience: Duration,
    tell: &'a watch::Sender<State>,
}

/// Carries one connection of the program here, until one end is done or the
/// session is lost.
pub async fn run(
    far: Far,
    device: &SecretKey,
    from: impl AsyncRead + Send + Unpin + 'static,
    to: impl AsyncWrite + Send + Unpin + 'static,
    tell: &watch::Sender<State>,
) -> Result<()> {
    let session = Arc::new(Session::new());
    let here = session.clone();
    let program = tokio::spawn(async move { here.local(from, to).await });
    let mut d = Dial {
        net: Net::new(&far.server, far.udp)?,
        far,
        device,
        id: rand::random(),
        session,
        attempt: 0,
        started: false,
        worked: Instant::now(),
        patience: Duration::ZERO,
        tell,
    };
    let end = loop {
        let begin = Instant::now();
        match d.once().await {
            Ok(()) => break Ok(()),
            Err(e) if e.is::<No>() || d.worked.elapsed() > d.limit() => break Err(e),
            Err(_) => sleep(Duration::from_millis(100).saturating_sub(begin.elapsed())).await,
        }
    };
    program.abort();
    end
}

impl Dial<'_> {
    fn limit(&self) -> Duration {
        if self.started { LOST } else { FIRST }
    }

    async fn once(&mut self) -> Result<()> {
        let begin = Instant::now();
        let left = self.limit().saturating_sub(self.worked.elapsed());
        let (e, key) = way::meet(&self.net, &self.far, self.device, left).await?;
        // How long that took also says how slow the line is.
        self.patience = Duration::from_millis(2200).max(begin.elapsed() * 2);
        let end = self.over(&e, key).await;
        net::close(e);
        end
    }

    async fn over(&mut self, e: &Endpoint, key: PublicKey) -> Result<()> {
        let c = way::connect(e, &self.net, self.far.home, self.patience).await?;
        self.attempt += 1;
        let mut opening = vec![u8::from(self.started)];
        opening.extend(self.id);
        opening.extend(self.attempt.to_be_bytes());
        opening.extend(self.session.got().to_be_bytes());
        let hello = hello(Kind::Session, self.device, &key, &self.far.home, &opening);
        let (mut tx, mut rx, answer) = timeout(self.patience, way::ask::<ANSWER>(&c, &hello))
            .await
            .context("The other computer does not answer.")??;
        match answer[0] {
            OK => self
                .session
                .resume(u64::from_be_bytes(array(&answer[1..])?))?,
            UNKNOWN => bail!(No("The other computer has ended the session.")),
            _ => bail!(No(BUSY)),
        }
        self.started = true;
        let end = tokio::select! {
            end = self.session.carry(&mut tx, &mut rx, || net::line(&c), true) => end,
            () = way::look(&c, self.tell) => Err(anyhow::anyhow!("The direct way is gone")),
        };
        self.worked = Instant::now();
        if end.is_ok() {
            let _ = tx.finish();
            let _ = timeout(Duration::from_secs(1), tx.stopped()).await;
            return Ok(());
        }
        self.tell.send_replace(State::Away);
        way::refused(&c)?;
        end
    }
}
