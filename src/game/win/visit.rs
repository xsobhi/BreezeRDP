//! Game mode from the viewer's connection: asks for the ticket, opens the second
//! connection and keeps the first one quiet meanwhile.
use super::{
    pads,
    pane::{Onto, Pane},
    play::Player,
    speak::Speaker,
};
use crate::{
    client::Session,
    game::{
        line::Line,
        quic::enter,
        run::view,
        wire::{SOUND, Ticket},
        word::Word,
    },
};
use anyhow::{Context as _, Result, anyhow};
use quinn::ConnectionError;
use std::{
    future::pending,
    net::IpAddr,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::channel, task::JoinHandle};
use windows::Win32::Foundation::HWND;

/// How long the other computer may take to answer.
const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Visit {
    /// Since when it is wanted.
    pane: Option<(Arc<Pane>, Instant)>,
    asked: bool,
    /// The second connection. Ends when this is dropped.
    task: Option<JoinHandle<Result<()>>>,
    paused: bool,
}

impl Visit {
    /// The person wants game mode in this window, or none any more.
    pub async fn order(&mut self, session: &mut Session, pane: Option<Arc<Pane>>) -> Result<()> {
        self.leave(session).await?;
        self.pane = pane.map(|pane| (pane, Instant::now()));
        self.asked = false;
        Ok(())
    }

    /// Call often. Returns something to tell the person, if any.
    pub async fn step(&mut self, session: &mut Session) -> Result<Option<String>> {
        let answer = session.game_ticket();
        let Some((pane, since)) = &self.pane else {
            return Ok(None);
        };
        // Right after signing in the channel is not open yet.
        if !self.asked {
            self.asked = session.ask_game().await?;
        }
        let ended = if let Some(task) = self.task.take_if(|t| t.is_finished()) {
            Some(match task.await {
                Ok(Ok(())) => "Game mode has ended".into(),
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "Game mode broke down".into(),
            })
        } else if self.task.is_some() {
            None
        } else if let Some(Ok((at, ticket))) = answer {
            self.task = Some(tokio::spawn(play(at, ticket, pane.clone(), session.sound)));
            None
        } else if let Some(Err(e)) = answer {
            Some(format!("{e:#}"))
        } else {
            let late = since.elapsed() > PATIENCE;
            late.then(|| "The other computer does not offer game mode".into())
        };
        if ended.is_some() {
            self.leave(session).await?;
        } else if !self.paused && pane.shown.load(Relaxed) {
            self.paused = true;
            session.pause(true).await?;
        }
        Ok(ended)
    }

    async fn leave(&mut self, session: &mut Session) -> Result<()> {
        if let Some((pane, _)) = self.pane.take() {
            pane.over.store(true, Relaxed);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if std::mem::take(&mut self.paused) {
            session.pause(false).await?;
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

/// Closes the connection however `play` ends, so that the host lets go of
/// everything at once.
struct Leave(Arc<Line>, Arc<Pane>);
impl Drop for Leave {
    fn drop(&mut self) {
        self.0.close();
        *self.1.line.lock().unwrap() = None;
    }
}

/// Until one of the two sides ends it.
async fn play(at: IpAddr, ticket: Ticket, pane: Arc<Pane>, sound: bool) -> Result<()> {
    let connection = enter(at, &ticket).await?;
    let line = Arc::new(Line::new(connection.clone()));
    let _leave = Leave(line.clone(), pane.clone());
    // The picture matters more: no speakers here is no reason to stop.
    let speaker = sound.then(|| Speaker::start().ok()).flatten();
    line.say([Word::Sound(speaker.is_some())]);
    *pane.line.lock().unwrap() = Some(line.clone());
    pads::start(line.clone(), pane.clone());
    let (sink, pictures) = channel(8);
    *pane.pictures.lock().unwrap() = Some(sink.downgrade());
    let help = Arc::default();
    let (asks, onto) = (Arc::clone(&help), pane.clone());
    // Ends by itself when `sink` is gone.
    let player = tokio::task::spawn_blocking(move || {
        let window = (onto.window != 0).then_some(HWND(onto.window as *mut _));
        Player::new(window)?.play(pictures, &asks, &mut Onto(onto))
    });
    let measure = async {
        loop {
            *pane.rtt.lock().unwrap() = connection.rtt();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    let other = |packet: &[u8]| {
        if packet.first() != Some(&SOUND) {
            line.hear(packet)
                .into_iter()
                .for_each(|word| pane.told(word));
        } else if let Some(speaker) = &speaker {
            speaker.hear(packet);
        }
    };
    let seen = view(connection.clone(), sink, help, other);
    let result = tokio::select! {
        played = player => played.context("The player broke down")?,
        seen = seen => seen,
        () = measure => Ok(()),
        // `view` reports why.
        () = async { line.run().await; pending().await } => Ok(()),
    };
    result.map_err(|e| match e.downcast_ref() {
        Some(ConnectionError::ApplicationClosed(end)) if !end.reason.is_empty() => {
            anyhow!(
                "Game mode has ended: {}",
                String::from_utf8_lossy(&end.reason)
            )
        }
        Some(ConnectionError::TimedOut) => anyhow!("Game mode lost the connection"),
        _ => e,
    })
}
