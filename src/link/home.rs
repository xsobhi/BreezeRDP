//! The far computer's sessions of known devices.
use super::{
    array,
    carry::Session,
    dial::{ANSWER, LOST, OK, OPENING, REFUSED, UNKNOWN},
    net,
    pass::Pass,
    target::Target,
};
use anyhow::{Result, ensure};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh_base::PublicKey;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex as Turn, Notify, watch},
    time::{sleep, timeout},
};

/// Sessions of one device at a time.
const EACH: usize = 4;
/// New sessions of one device within `WHILE`: each is a chance to try passwords.
const NEW: usize = 20;
const WHILE: Duration = Duration::from_secs(300);

struct Held {
    device: PublicKey,
    session: Session,
    /// The newest connection. An older one ends when this grows.
    newest: watch::Sender<u32>,
    /// Held by the connection that carries the session.
    turn: Turn<()>,
    /// The device may not come in any more.
    out: Notify,
}

type All = Arc<Mutex<HashMap<[u8; 16], Arc<Held>>>>;

pub struct Sessions {
    to: Target,
    all: All,
    /// When each device began its last sessions.
    begun: Mutex<HashMap<PublicKey, VecDeque<Instant>>>,
}

impl Sessions {
    pub fn new(to: Target) -> Self {
        Self {
            to,
            all: All::default(),
            begun: Mutex::default(),
        }
    }

    /// The shortest silence of any session.
    pub fn quiet(&self) -> Option<Duration> {
        self.all
            .lock()
            .unwrap()
            .values()
            .map(|h| h.session.quiet_for())
            .min()
    }

    /// Ends the sessions of everybody else.
    pub fn keep_only(&self, list: &HashSet<PublicKey>) {
        self.all.lock().unwrap().retain(|_, held| {
            let stays = list.contains(&held.device);
            if !stays {
                held.out.notify_one();
            }
            stays
        });
        self.begun
            .lock()
            .unwrap()
            .retain(|device, _| list.contains(device));
    }

    /// One connection, until it fails or the session is over.
    pub async fn serve(
        &self,
        c: &Connection,
        mut tx: SendStream,
        mut rx: RecvStream,
        device: PublicKey,
        pass: Pass,
    ) -> Result<()> {
        let mut h = [0; OPENING];
        timeout(Duration::from_secs(5), rx.read_exact(&mut h)).await??;
        let (again, id) = (h[0] == 1, array(&h[1..17])?);
        let attempt = u32::from_be_bytes(array(&h[17..21])?);
        let far_got = u64::from_be_bytes(array(&h[21..])?);
        let answer = |status: u8, got: u64| -> [u8; ANSWER] {
            let parts = [&[status][..], &got.to_be_bytes(), &pass.bytes()];
            parts.concat().try_into().unwrap()
        };
        let held = match self.find(id, device, again).await {
            Ok(held) => held,
            Err(status) => {
                tx.write_all(&answer(status, 0)).await?;
                tx.finish()?;
                let _ = timeout(Duration::from_secs(1), tx.stopped()).await;
                return Ok(());
            }
        };
        let newer = held.newest.send_if_modified(|n| {
            attempt > *n && {
                *n = attempt;
                true
            }
        });
        ensure!(newer, "An old connection came late");
        let mut newest = held.newest.subscribe();
        // The one before has to stop first: until then more could arrive.
        let _turn = held.turn.lock().await;
        ensure!(*newest.borrow_and_update() == attempt, "Overtaken");
        held.session.resume(far_got)?;
        tx.write_all(&answer(OK, held.session.got())).await?;
        tokio::select! {
            end = held.session.carry(&mut tx, &mut rx, || net::line(c), false) => end?,
            _ = newest.changed() => return Ok(()),
        }
        let _ = tx.finish();
        let _ = timeout(Duration::from_secs(1), tx.stopped()).await;
        Ok(())
    }

    /// The session with this id, or a new one if it is the device's first word.
    async fn find(&self, id: [u8; 16], device: PublicKey, again: bool) -> Result<Arc<Held>, u8> {
        let look = || {
            let all = self.all.lock().unwrap();
            match all.get(&id) {
                Some(h) if h.device == device => Ok(Some(h.clone())),
                Some(_) => Err(UNKNOWN),
                None if again => Err(UNKNOWN),
                None if all.values().filter(|h| h.device == device).count() >= EACH => Err(REFUSED),
                None => Ok(None),
            }
        };
        if let Some(held) = look()? {
            return Ok(held);
        }
        if !self.may_begin(device) {
            return Err(REFUSED);
        }
        let opened = self.to.open(&device).await;
        let (from, to) = opened.map_err(|e| {
            eprintln!("{e:#}");
            REFUSED
        })?;
        // Another connection of the same device may have been quicker.
        if let Some(held) = look()? {
            return Ok(held);
        }
        let held = Arc::new(Held {
            device,
            session: Session::new(),
            newest: watch::Sender::new(0),
            turn: Turn::default(),
            out: Notify::new(),
        });
        self.all.lock().unwrap().insert(id, held.clone());
        let (all, mine) = (self.all.clone(), held.clone());
        tokio::spawn(async move {
            let lost = async {
                while mine.session.quiet_for() < LOST {
                    sleep(Duration::from_secs(1)).await;
                }
            };
            tokio::select! {
                () = mine.session.local(from, to) => {}
                () = lost => {}
                () = mine.out.notified() => {}
            }
            all.lock().unwrap().remove(&id);
        });
        Ok(held)
    }

    fn may_begin(&self, device: PublicKey) -> bool {
        let mut begun = self.begun.lock().unwrap();
        let times = begun.entry(device).or_default();
        times.retain(|t| t.elapsed() < WHILE);
        let few = times.len() < NEW;
        if few {
            times.push_back(Instant::now());
        }
        few
    }
}
