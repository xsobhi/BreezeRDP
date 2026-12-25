//! Moves datagrams between the connection and the two halves.
use super::{
    order::{Order, Picture},
    recv::{Receiver, Whole},
    send::Sender,
    size::Size,
    wire::ToHost,
};
use anyhow::Result;
use quinn::Connection;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, mpsc::UnboundedSender},
    time::sleep_until,
};

/// The host's side of a running session, shared with the thread that captures and encodes.
pub struct Host {
    connection: Connection,
    sender: Mutex<Sender>,
    wake: Notify,
}

impl Host {
    /// `full`: size and rate of the screen. `most`: the highest video bitrate, in bit/s.
    pub fn new(connection: Connection, full: Size, most: u32) -> Self {
        Self {
            connection,
            sender: Mutex::new(Sender::new(Instant::now(), full, most)),
            wake: Notify::new(),
        }
    }

    /// What to do with a new picture of the screen.
    pub fn order(&self) -> Order {
        self.sender.lock().unwrap().order(Instant::now())
    }

    pub fn picture(&self, picture: &Picture) {
        if let Some(room) = self.connection.max_datagram_size() {
            let mut sender = self.sender.lock().unwrap();
            sender.picture(Instant::now(), picture, room);
            self.wake.notify_one();
        }
    }

    /// Until the connection ends.
    pub async fn run(&self) -> Result<()> {
        let _clock = Fine::new();
        loop {
            let wake = {
                let mut sender = self.sender.lock().unwrap();
                while let Some(datagram) = sender.next(Instant::now()) {
                    // Fails only when the line now takes less per packet: a lost piece.
                    let _ = self.connection.send_datagram(datagram);
                }
                sender.wake()
            };
            tokio::select! {
                message = self.connection.read_datagram() => {
                    if let Some(message) = ToHost::read(&message?) {
                        let rtt = self.connection.rtt();
                        let mut sender = self.sender.lock().unwrap();
                        sender.heard(Instant::now(), message, rtt);
                    }
                }
                _ = self.wake.notified() => {}
                _ = until(wake) => {}
            }
        }
    }
}

/// The viewer's side, until the connection ends or nobody takes the pictures.
// shortcut: the queue to the decoder has no limit; with the real decoder (step 3)
// a full one must ask for a repair instead of growing.
pub async fn view(connection: Connection, pictures: UnboundedSender<Whole>) -> Result<()> {
    let _clock = Fine::new();
    let mut receiver = Receiver::new(Instant::now());
    loop {
        let wake = receiver.wake(Instant::now());
        tokio::select! {
            piece = connection.read_datagram() => receiver.piece(Instant::now(), piece?),
            _ = until(wake) => {}
        }
        receiver.tick(Instant::now(), connection.rtt());
        while let Some(message) = receiver.message() {
            let _ = connection.send_datagram(message.write().into());
        }
        while let Some(picture) = receiver.picture() {
            if pictures.send(picture).is_err() {
                return Ok(());
            }
        }
    }
}

async fn until(at: Option<Instant>) {
    // Nothing planned: whatever else happens ends the wait.
    let at = at.unwrap_or_else(|| Instant::now() + Duration::from_secs(1));
    sleep_until(at.into()).await;
}

/// While this lives, waiting is exact to about 1 ms. Windows otherwise wakes
/// tokio only every 15.6 ms, and a picture leaves in pieces less than 1 ms apart.
struct Fine;

impl Fine {
    fn new() -> Self {
        #[cfg(windows)]
        unsafe {
            timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for Fine {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            timeEndPeriod(1);
        }
    }
}

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}
