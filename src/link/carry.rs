//! Moves a session's bytes: between the program here and `Side`, and between
//! `Side` and whatever connection there is at the moment.
use super::resume::{HEAD, MOST, PIECE, Side};
use anyhow::{Result, bail};
use std::{
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Notify,
    time::sleep,
};

/// Unanswered for this long: the connection is given up. Slow lines get more.
const PATIENCE: Duration = Duration::from_millis(1500);
/// A quiet line is asked whether it is still there.
const QUIET: Duration = Duration::from_secs(2);
/// The least that may be under way, so that slow lines still start.
const LEAST: usize = 16 * 1024;

pub struct Session {
    side: Mutex<Side>,
    /// Something to send, room for more from here, something for here.
    send: Notify,
    room: Notify,
    fill: Notify,
    window: AtomicUsize,
    heard: Mutex<Instant>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            side: Mutex::new(Side::new()),
            send: Notify::new(),
            room: Notify::new(),
            fill: Notify::new(),
            window: LEAST.into(),
            heard: Mutex::new(Instant::now()),
        }
    }

    fn side(&self) -> MutexGuard<'_, Side> {
        self.side.lock().unwrap()
    }

    /// Only while no connection carries the session.
    pub fn got(&self) -> u64 {
        self.side().got()
    }

    pub fn resume(&self, far_got: u64) -> Result<()> {
        self.side().resume(far_got)?;
        *self.heard.lock().unwrap() = Instant::now();
        self.room.notify_one();
        Ok(())
    }

    pub fn over(&self) -> bool {
        self.side().over()
    }

    pub fn quiet_for(&self) -> Duration {
        self.heard.lock().unwrap().elapsed()
    }

    /// Serves the program here until both ends are done.
    pub async fn local(&self, from: impl AsyncRead + Unpin, to: impl AsyncWrite + Unpin) {
        tokio::join!(self.up(from), self.down(to));
        while !self.over() {
            sleep(Duration::from_millis(20)).await;
        }
    }

    async fn up(&self, mut from: impl AsyncRead + Unpin) {
        let mut b = vec![0; 2 * PIECE];
        loop {
            let room = self
                .window
                .load(Relaxed)
                .saturating_sub(self.side().waiting());
            if room == 0 {
                self.room.notified().await;
                continue;
            }
            let most = room.min(b.len());
            let n = tokio::select! {
                n = from.read(&mut b[..most]) => n.unwrap_or(0),
                // The far program is gone, so nobody will read this.
                () = self.far_done() => 0,
            };
            let mut side = self.side();
            match n {
                0 => side.end(),
                n => side.push(&b[..n]),
            }
            drop(side);
            self.send.notify_one();
            if n == 0 {
                return;
            }
        }
    }

    async fn far_done(&self) {
        while !self.side().drained() {
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn down(&self, mut to: impl AsyncWrite + Unpin) {
        let mut works = true;
        loop {
            let part = self.side().take(2 * PIECE);
            if !part.is_empty() {
                works = works && to.write_all(&part).await.is_ok();
                self.send.notify_one();
            } else if self.side().drained() {
                let _ = to.shutdown().await;
                return self.send.notify_one();
            } else {
                self.fill.notified().await;
            }
        }
    }

    /// Carries the session until it is over (Ok) or this connection fails.
    /// `line` says how much may be under way, and the time of one round trip.
    pub async fn carry(
        &self,
        tx: &mut (impl AsyncWrite + Unpin),
        rx: &mut (impl AsyncRead + Unpin),
        line: impl Fn() -> (usize, Duration),
        gives_up: bool,
    ) -> Result<()> {
        let end = tokio::select! {
            e = self.write(tx) => e,
            e = self.read(rx) => e,
            e = self.watch(line, gives_up) => e,
        };
        if self.over() { Ok(()) } else { end }
    }

    async fn write(&self, tx: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
        let mut out = Vec::new();
        loop {
            out.clear();
            {
                let mut side = self.side();
                while out.len() < 2 * PIECE && side.write(&mut out) {}
            }
            if !out.is_empty() {
                tx.write_all(&out).await?;
            } else if self.over() {
                return Ok(());
            } else {
                self.send.notified().await;
            }
        }
    }

    async fn read(&self, rx: &mut (impl AsyncRead + Unpin)) -> Result<()> {
        let (mut head, mut body) = ([0; HEAD], vec![0; PIECE]);
        loop {
            rx.read_exact(&mut head).await?;
            let n = Side::length(&head)?;
            rx.read_exact(&mut body[..n]).await?;
            self.side().read(&head, &body[..n])?;
            *self.heard.lock().unwrap() = Instant::now();
            for n in [&self.fill, &self.send, &self.room] {
                n.notify_one();
            }
        }
    }

    async fn watch(&self, line: impl Fn() -> (usize, Duration), gives_up: bool) -> Result<()> {
        let (mut asked, mut owed): (Option<Instant>, Option<Instant>) = (None, None);
        loop {
            let (window, trip) = line();
            self.window.store(window.clamp(LEAST, MOST), Relaxed);
            self.room.notify_one();
            let heard = *self.heard.lock().unwrap();
            asked = asked.filter(|a| *a > heard);
            if asked.is_none() && heard.elapsed() > QUIET {
                self.side().ask();
                self.send.notify_one();
                asked = Some(Instant::now());
            }
            let owes = self.side().owed();
            owed = owes.then(|| owed.unwrap_or_else(Instant::now));
            let since = owed.into_iter().chain(asked).min();
            if gives_up && since.is_some_and(|s| s.max(heard).elapsed() > PATIENCE.max(trip * 6)) {
                bail!("no answer for {} ms", heard.elapsed().as_millis());
            }
            sleep(Duration::from_millis(25)).await;
        }
    }
}
