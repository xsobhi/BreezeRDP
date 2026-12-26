//! Game mode from the viewer's connection: asks for the ticket, opens the second
//! connection and keeps the first one quiet meanwhile.
use super::{decoders, pane::Pane, together::play};
use crate::{
    client::Session,
    game::{Answer, Codec, FULL, auto::Auto, camera::Again, ticket_for, trace},
};
use anyhow::Result;
use std::{
    future::pending,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::Receiver, task::JoinHandle};

/// How long the other computer may take to answer.
const PATIENCE: Duration = Duration::from_secs(8);
/// How often it is asked whether a program fills its screen.
const LOOK: Duration = Duration::from_secs(1);

/// What the viewer's window should do.
pub enum Wish {
    Tell(String),
    /// Switch game mode by itself.
    Switch(bool),
}

#[derive(Default)]
pub struct Visit {
    auto: Auto,
    looked: Option<Instant>,
    /// Since when it is wanted.
    pane: Option<(Arc<Pane>, Instant)>,
    /// When the other computer was asked for a ticket, or should be again.
    asked: bool,
    /// Finding out which formats this computer knows takes a moment the first time.
    formats: Option<JoinHandle<u8>>,
    not_before: Option<Instant>,
    /// The second connection. Ends when this is dropped.
    task: Option<JoinHandle<Result<()>>>,
    /// What it says, if it runs through the first one.
    packets: Option<Receiver<Vec<u8>>>,
    /// Windows' own picture stays away meanwhile.
    quiet: bool,
}

impl Visit {
    /// Game mode is wanted in this window, or none any more. `chosen` by the person.
    pub async fn order(
        &mut self,
        session: &mut Session,
        pane: Option<Arc<Pane>>,
        chosen: bool,
    ) -> Result<()> {
        if chosen {
            self.auto.chosen(pane.is_some());
        }
        self.leave(session).await?;
        self.pane = pane.map(|pane| (pane, Instant::now()));
        self.asked = false;
        Ok(())
    }

    /// The next packet of game mode for the first connection.
    pub async fn packet(&mut self) -> Vec<u8> {
        if let Some(packets) = &mut self.packets
            && let Some(packet) = packets.recv().await
        {
            return packet;
        }
        // `leave` or the next ticket wakes the caller's loop anyway.
        pending().await
    }

    /// Call often.
    pub async fn step(&mut self, session: &mut Session) -> Result<Option<Wish>> {
        let answer = session.game_answer();
        if let Some(Ok(Answer::Full(full))) = answer {
            return Ok(self.auto.heard(full).map(Wish::Switch));
        }
        if self.looked.is_none_or(|at| at.elapsed() > LOOK) {
            self.looked = Some(Instant::now());
            session.say_game(FULL).await?;
        }
        let Some((pane, since)) = &mut self.pane else {
            return Ok(None);
        };
        // Right after signing in the channel is not open yet.
        if !self.asked && self.not_before.is_none_or(|at| at <= Instant::now()) {
            let find = || tokio::task::spawn_blocking(decoders::formats);
            let formats = self.formats.get_or_insert_with(find);
            if formats.is_finished() {
                let formats = formats.await.unwrap_or(Codec::H264 as u8);
                self.formats = None;
                self.asked = session.say_game(ticket_for(formats)).await?;
            }
        }
        // The desktop shows itself meanwhile.
        let mut again = |wait| {
            pane.shown.store(false, Relaxed);
            *since = Instant::now();
            self.asked = false;
            self.not_before = Some(Instant::now() + wait);
        };
        let ended = if let Some(task) = self.task.take_if(|t| t.is_finished()) {
            match task.await {
                Ok(Err(e)) if e.is::<Again>() => {
                    again(Duration::from_millis(100));
                    None
                }
                Ok(Ok(())) => Some("Game mode has ended".into()),
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(_) => Some("Game mode broke down".into()),
            }
        } else if self.task.is_some() {
            None
        } else {
            match answer {
                Some(Ok(Answer::Ticket(ticket))) => {
                    let mut way = None;
                    if ticket.port == 0
                        && let Some((pipe, packets)) = session.game_pipe()
                    {
                        way = Some(pipe);
                        self.packets = Some(packets);
                    }
                    pane.beside.store(ticket.beside, Relaxed);
                    let sound = session.sound && !ticket.beside;
                    let play = play(session.peer, ticket, way, pane.clone(), sound);
                    self.task = Some(tokio::spawn(play));
                    None
                }
                Some(Ok(Answer::Later)) => {
                    again(Duration::from_secs(1));
                    None
                }
                Some(Err(e)) => Some(format!("{e:#}")),
                _ => (since.elapsed() > PATIENCE)
                    .then(|| "The other computer does not offer game mode".into()),
            }
        };
        if ended.is_some() {
            self.auto.failed();
            self.leave(session).await?;
        } else {
            let quiet = pane.shown.load(Relaxed);
            if quiet != self.quiet {
                self.quiet = quiet;
                trace::say(format_args!("Windows' own picture held back: {quiet}"));
                // A session of Windows would stop drawing, with nothing left to film.
                if pane.beside.load(Relaxed) {
                    session.hold(quiet).await?;
                } else {
                    session.pause(quiet).await?;
                }
            }
        }
        if let Some(why) = &ended {
            trace::say(why);
        }
        Ok(ended.map(Wish::Tell))
    }

    async fn leave(&mut self, session: &mut Session) -> Result<()> {
        let mut beside = false;
        if let Some((pane, _)) = self.pane.take() {
            pane.over.store(true, Relaxed);
            beside = pane.beside.load(Relaxed);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.packets = None;
        if std::mem::take(&mut self.quiet) {
            if beside {
                session.hold(false).await?;
            } else {
                session.pause(false).await?;
            }
        }
        Ok(())
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}
