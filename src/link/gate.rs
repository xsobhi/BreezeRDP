//! The far computer's door. Everything a stranger can reach is in this file:
//! a first message of fixed length, whose signature shows the device's key.
//! Only a device on the list gets a session. Only a right link gets on the list.
use super::{
    array,
    hello::{HELLO, Kind, STRANGER, WRONG, who},
    home::Sessions,
    keys, list,
    net::{self, AGAIN, Net},
    pair,
    pass::Token,
    settings::Settings,
};
use anyhow::{Context, Result, bail};
use iroh::{
    Endpoint,
    endpoint::{Connection, Incoming, IncomingAddr, RecvStream, SendStream},
};
use iroh_base::{PublicKey, SecretKey};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex as Turn, watch},
    time::{sleep, timeout},
};

/// Connections that have not shown yet who they are, and how many of them one
/// visitor of the meeting server may have: a slow one tries again meanwhile.
pub const UNPROVEN: usize = 16;
pub const EACH: usize = 3;
/// How long a wrong link has to wait for the answer.
const SLOW: Duration = Duration::from_secs(2);

type Places = Arc<Mutex<Vec<PublicKey>>>;

struct Place(Places, PublicKey);

impl Place {
    fn take(all: &Places, who: PublicKey) -> Option<Self> {
        let mut now = all.lock().unwrap();
        let his = now.iter().filter(|w| **w == who).count();
        (now.len() < UNPROVEN && his < EACH).then(|| {
            now.push(who);
            Self(all.clone(), who)
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut now = self.0.lock().unwrap();
        if let Some(i) = now.iter().position(|w| *w == self.1) {
            now.swap_remove(i);
        }
    }
}

struct Gate {
    folder: PathBuf,
    name: String,
    key: SecretKey,
    sessions: Sessions,
    unproven: Places,
    /// Held while a new device gets its answer.
    pairing: Turn<()>,
    /// Who may come in at this moment, and the end of the last link used.
    list: watch::Sender<(HashSet<PublicKey>, u64)>,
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
        unproven: Places::default(),
        pairing: Turn::default(),
        list: watch::Sender::default(),
    });
    gate.look();
    let word = settings.word;
    let serve = async {
        let mut list = gate.list.subscribe();
        loop {
            let (devices, used) = list.borrow_and_update().clone();
            let who = || {
                let token = Token::Home {
                    word: word.clone(),
                    devices: devices.iter().copied().collect(),
                    used,
                };
                (key.clone(), token)
            };
            let every = || {
                if gate.sessions.quiet().is_some() {
                    AGAIN
                } else {
                    Duration::from_secs(10)
                }
            };
            // The meeting server learns the list with a new connection only.
            let e = tokio::select! {
                e = net.meet(every, who) => e,
                _ = list.changed() => continue,
            };
            tokio::select! {
                () = gate.clone().accept(&e) => {}
                () = gate.silence(&e) => {}
                _ = list.changed() => {
                    drop(gate.pairing.lock().await);
                    // Whoever was removed is told so before this connection ends.
                    sleep(Duration::from_millis(200)).await;
                }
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
        // Without a readable one no link is good.
        let used = pair::used(&self.folder).unwrap_or(u64::MAX);
        let now = (list.iter().map(|d| d.key).collect(), used);
        if self.list.send_if_modified(|old| {
            *old != now && {
                *old = now;
                true
            }
        }) {
            self.sessions.keep_only(&self.list.borrow().0);
        }
    }

    async fn accept(self: Arc<Self>, e: &Endpoint) {
        while let Some(incoming) = e.accept().await {
            // Every device dials through the meeting server, which lets only
            // paired ones and guests in. Nobody else gets an answer.
            let IncomingAddr::Relay { endpoint_id, .. } = incoming.remote_addr() else {
                incoming.ignore();
                continue;
            };
            let Some(place) = Place::take(&self.unproven, endpoint_id) else {
                incoming.refuse();
                continue;
            };
            let gate = self.clone();
            tokio::spawn(async move {
                let end = timeout(Duration::from_secs(10), gate.meet(incoming)).await;
                let (c, tx, rx, kind, device) = end.ok()?.ok()?;
                let end = match kind {
                    Kind::Session => {
                        drop(place);
                        net::known(&c);
                        gate.serve(&c, tx, rx, device).await
                    }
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
            known.filter(|k| k.0 == Kind::Pair || self.list.borrow().0.contains(&k.1))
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
        tokio::select! {
            end = self.sessions.serve(c, tx, rx, device) => end,
            _ = list.wait_for(|l| !l.0.contains(&device)) => {
                c.close(STRANGER.into(), b"");
                // Perhaps it was let in while the list changed.
                self.sessions.keep_only(&self.list.borrow().0);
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
        // From here on the meeting server hears nothing new until the device
        // has its answer: the link it came with is over then.
        let turn = self.pairing.lock().await;
        if !pair::redeem(&self.folder, &array(&more[..pair::SECRET])?)? {
            drop(turn);
            sleep(SLOW).await;
            c.close(WRONG.into(), b"");
            bail!("A wrong or used pairing link");
        }
        let name = list::add(&self.folder, device, &String::from_utf8_lossy(&name))?;
        self.look();
        println!("Paired: {name}");
        tx.write_all(&[1]).await?;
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
