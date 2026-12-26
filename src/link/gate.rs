//! The far computer's door. Everything a stranger can reach is in this file:
//! a first message of fixed length, whose signature shows the device's key.
//! Only a device on the list gets a session. Only a right link gets on the list.
use super::{
    array,
    hello::{HELLO, Kind, STRANGER, WRONG, who},
    home::Sessions,
    keys, list,
    net::{self, AGAIN, Net},
    now, pair,
    pass::{Pass, Token},
    target::Target,
};
use anyhow::{Context, Result, bail};
use iroh::{
    Endpoint,
    endpoint::{Connection, Incoming, RecvStream, SendStream},
};
use iroh_base::{PublicKey, SecretKey};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Semaphore, watch},
    time::{sleep, timeout},
};

/// Connections that have not shown yet who they are.
const UNPROVEN: usize = 16;
/// How this computer is reached, and what its visitors get.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub server: String,
    pub udp: bool,
    /// What the owner of the meeting server gave to this computer.
    pub word: String,
    pub to: Target,
    /// The name that devices see.
    pub name: String,
}

struct Gate {
    folder: PathBuf,
    name: String,
    key: SecretKey,
    sessions: Sessions,
    unproven: Arc<Semaphore>,
    /// Who may come in at this moment.
    list: watch::Sender<HashSet<PublicKey>>,
}

/// Serves until it is stopped.
pub async fn run(folder: PathBuf, settings: Settings) -> Result<()> {
    let key = keys::key(&folder.join("computer.key"))?;
    let net = Net::new(&settings.server, settings.udp)?;
    let gate = Arc::new(Gate {
        folder,
        name: settings.name,
        key: key.clone(),
        sessions: Sessions::new(settings.to),
        unproven: Arc::new(Semaphore::new(UNPROVEN)),
        list: watch::Sender::default(),
    });
    gate.look();
    let word = settings.word;
    let serve = async {
        loop {
            let who = || (key.clone(), Token::Home(word.clone()));
            let every = || {
                if gate.sessions.quiet().is_some() {
                    AGAIN
                } else {
                    Duration::from_secs(10)
                }
            };
            let e = net.meet(every, who).await;
            tokio::select! {
                () = gate.clone().accept(&e) => {}
                () = gate.silence(&e) => {}
            }
            net::close(e);
        }
    };
    let watching = async {
        loop {
            sleep(Duration::from_millis(500)).await;
            gate.look();
        }
    };
    tokio::join!(serve, watching).0
}

impl Gate {
    /// Reads the list again: another program changes it. Without a readable
    /// list nobody comes in.
    fn look(&self) {
        let list = list::load(&self.folder).unwrap_or_else(|e| {
            eprintln!("{e:#}");
            Vec::new()
        });
        let keys: HashSet<_> = list.iter().map(|d| d.key).collect();
        if self.list.send_if_modified(|old| {
            *old != keys && {
                *old = keys;
                true
            }
        }) {
            self.sessions.keep_only(&self.list.borrow());
        }
    }

    async fn accept(self: Arc<Self>, e: &Endpoint) {
        while let Some(incoming) = e.accept().await {
            let Ok(place) = self.unproven.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let gate = self.clone();
            tokio::spawn(async move {
                let end = timeout(Duration::from_secs(10), gate.meet(incoming)).await;
                drop(place);
                let (c, tx, rx, kind, device) = end.ok()?.ok()?;
                let end = match kind {
                    Kind::Session => gate.serve(&c, tx, rx, device).await,
                    Kind::Pair => gate.pair(&c, tx, rx, device).await,
                };
                end.map_err(|e| eprintln!("Device {}: {e:#}", device.fmt_short()))
                    .ok()
            });
        }
    }

    /// The first message, and whether it holds.
    async fn meet(
        &self,
        incoming: Incoming,
    ) -> Result<(Connection, SendStream, RecvStream, Kind, PublicKey)> {
        let c = incoming.await?;
        let (tx, mut rx) = c.accept_bi().await?;
        let mut first = [0; HELLO];
        rx.read_exact(&mut first).await?;
        let known = who(&first, &c.remote_id(), &self.key.public());
        let Some((kind, device)) =
            known.filter(|k| k.0 == Kind::Pair || self.list.borrow().contains(&k.1))
        else {
            c.close(STRANGER.into(), b"");
            bail!("A stranger");
        };
        Ok((c, tx, rx, kind, device))
    }

    async fn serve(
        &self,
        c: &Connection,
        tx: SendStream,
        rx: RecvStream,
        device: PublicKey,
    ) -> Result<()> {
        let mut list = self.list.subscribe();
        let pass = Pass::sign(&self.key, Some(&device), now());
        tokio::select! {
            end = self.sessions.serve(c, tx, rx, device, pass) => end,
            _ = list.wait_for(|l| !l.contains(&device)) => {
                c.close(STRANGER.into(), b"");
                // Perhaps it was let in while the list changed.
                self.sessions.keep_only(&self.list.borrow());
                Ok(())
            }
        }
    }

    async fn pair(
        &self,
        c: &Connection,
        mut tx: SendStream,
        mut rx: RecvStream,
        device: PublicKey,
    ) -> Result<()> {
        let mut more = [0; pair::SECRET + 1];
        let name = async {
            rx.read_exact(&mut more).await?;
            let mut name = vec![0; more[pair::SECRET].into()];
            rx.read_exact(&mut name).await?;
            anyhow::Ok(name)
        };
        let name = timeout(Duration::from_secs(5), name)
            .await
            .context("Too slow")??;
        if !pair::redeem(&self.folder, &array(&more[..pair::SECRET])?)? {
            c.close(WRONG.into(), b"");
            bail!("A wrong or used pairing link");
        }
        let name = list::add(&self.folder, device, &String::from_utf8_lossy(&name))?;
        self.look();
        println!("Paired: {name}");
        tx.write_all(&Pass::sign(&self.key, Some(&device), now()).bytes())
            .await?;
        tx.write_all(self.name.as_bytes()).await?;
        tx.finish()?;
        let _ = timeout(Duration::from_secs(5), c.closed()).await;
        Ok(())
    }

    /// Returns when the endpoint is no good any more. iroh waits longer and
    /// longer before it dials the meeting server again. While somebody waits
    /// for us, a fresh start is quicker.
    async fn silence(&self, e: &Endpoint) {
        let begin = Instant::now();
        loop {
            sleep(Duration::from_millis(100)).await;
            // Without a session iroh's own patience is right.
            let Some(quiet) = self.sessions.quiet() else {
                continue;
            };
            // Met, but nobody came yet: they may have no line themselves.
            let wait = quiet >= begin.elapsed()
                && net::met(e)
                && begin.elapsed() < Duration::from_secs(30);
            if quiet > Duration::from_secs(4) && !wait {
                return;
            }
        }
    }
}
