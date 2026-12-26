//! One visit to the other computer: connection, player, speaker and gamepads, from
//! the ticket to the end.
use super::{
    pads,
    pane::{Onto, Pane},
    play::Player,
    speak::Speaker,
};
use crate::game::{
    Pipe,
    camera::{AGAIN, Again},
    line::Line,
    pipe::FAR,
    quic::{enter, enter_over},
    run::view,
    ticket::Ticket,
    wire::SOUND,
    word::Word,
};
use anyhow::{Context as _, Result, anyhow};
use quinn::{ConnectionError, VarInt};
use std::{future::pending, net::IpAddr, sync::Arc, time::Duration};
use tokio::sync::mpsc::channel;
use windows::Win32::Foundation::HWND;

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
pub async fn play(
    at: IpAddr,
    ticket: Ticket,
    way: Option<Arc<Pipe>>,
    pane: Arc<Pane>,
    sound: bool,
) -> Result<()> {
    let connection = match way {
        Some(pipe) => enter_over(pipe, FAR, &ticket).await?,
        None => enter(at, &ticket).await?,
    };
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
        Some(ConnectionError::ApplicationClosed(end))
            if end.error_code == VarInt::from_u32(AGAIN) =>
        {
            anyhow!(Again)
        }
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
