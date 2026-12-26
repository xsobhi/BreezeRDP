//! Moves datagrams between the connection and the two halves.
use super::{
    order::{Order, Picture},
    pipe::FAR,
    recv::{Receiver, Whole},
    send::Sender,
    size::Size,
    trace::{Step, count},
    wire::{SOUND, TALK, ToHost},
};
use anyhow::Result;
use quinn::Connection;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{
        Notify,
        mpsc::{Sender as Queue, error::TrySendError},
    },
    time::sleep_until,
};

type Other = Box<dyn Fn(&[u8]) + Send + Sync>;

/// The host's side of a running session, shared with the thread that captures and encodes.
pub struct Host {
    connection: Connection,
    sender: Mutex<Sender>,
    wake: Notify,
    /// Gets the packets that are not about pictures.
    other: Other,
}

impl Host {
    /// `full`: size and rate of the screen. `most`: the highest video bitrate, in bit/s.
    pub fn new(
        connection: Connection,
        full: Size,
        most: u32,
        other: impl Fn(&[u8]) + Send + Sync + 'static,
    ) -> Self {
        let mut sender = Sender::new(Instant::now(), full, most);
        sender.sure = connection.remote_address() == FAR;
        Self {
            connection,
            sender: Mutex::new(sender),
            wake: Notify::new(),
            other: Box::new(other),
        }
    }

    pub fn over(&self) -> bool {
        self.connection.close_reason().is_some()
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
                    let message = message?;
                    if message.first() == Some(&TALK) {
                        (self.other)(&message);
                    } else if let Some(message) = ToHost::read(&message) {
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
/// A decoder that falls behind gets a key picture instead of a growing queue, and
/// so does one that rings `help`. The queue also takes None from others, who
/// want the last picture drawn again. `other` gets words and sound.
pub async fn view(
    connection: Connection,
    pictures: Queue<Option<Whole>>,
    help: Arc<Notify>,
    mut other: impl FnMut(&[u8]),
) -> Result<()> {
    let _clock = Fine::new();
    let mut receiver = Receiver::new(Instant::now());
    loop {
        let wake = receiver.wake(Instant::now());
        tokio::select! {
            packet = connection.read_datagram() => {
                let packet = packet?;
                if matches!(packet.first(), Some(&(TALK | SOUND))) {
                    other(&packet);
                    continue;
                }
                receiver.piece(Instant::now(), packet);
            }
            _ = help.notified() => receiver.refuse(),
            _ = until(wake) => {}
        }
        receiver.tick(Instant::now(), connection.rtt());
        while let Some(message) = receiver.message() {
            let _ = connection.send_datagram(message.write().into());
        }
        while let Some(picture) = receiver.picture() {
            count(Step::Whole);
            match pictures.try_send(Some(picture)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => receiver.refuse(),
                Err(TrySendError::Closed(_)) => return Ok(()),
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
pub struct Fine;

impl Fine {
    pub fn new() -> Self {
        #[cfg(windows)]
        unsafe {
            timeBeginPeriod(1);
            full_speed();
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

/// Windows may run a program without a window in front on slow cores and need not
/// keep to `timeBeginPeriod` for it: half the pictures, encoded three times as slowly.
#[cfg(windows)]
fn full_speed() {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // Not on older ones, which do not do this either.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
}

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}
