//! Words over the connection, from any thread.
use super::{talk::Talk, word::Word};
use quinn::Connection;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time::sleep_until};

pub struct Line {
    connection: Connection,
    talk: Mutex<Talk>,
    /// Something was said that `run` has not planned for.
    wake: Notify,
}

impl Line {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection,
            talk: Mutex::new(Talk::new(Instant::now())),
            wake: Notify::new(),
        }
    }

    /// Keys leave at once, on the caller's thread.
    pub fn say(&self, words: impl IntoIterator<Item = Word>) {
        let mut talk = self.talk.lock().unwrap();
        words.into_iter().for_each(|word| talk.say(word));
        self.send(&mut talk);
        drop(talk);
        self.wake.notify_one();
    }

    pub fn hear(&self, packet: &[u8]) -> Vec<Word> {
        let words = self.talk.lock().unwrap().hear(Instant::now(), packet);
        self.wake.notify_one();
        words
    }

    pub fn close(&self) {
        self.connection.close(0u32.into(), b"");
    }

    pub fn over(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    /// For how long the other side has said nothing at all.
    pub fn silence(&self) -> Duration {
        self.talk.lock().unwrap().quiet_since().elapsed()
    }

    fn send(&self, talk: &mut Talk) {
        while let Some(packet) = talk.next(Instant::now()) {
            // It is repeated if it gets lost here.
            let _ = self.connection.send_datagram(packet.into());
        }
    }

    /// Repeats what gets lost, until the connection ends.
    pub async fn run(&self) {
        while !self.over() {
            let at = {
                let mut talk = self.talk.lock().unwrap();
                self.send(&mut talk);
                talk.wake()
            };
            tokio::select! {
                () = sleep_until(at.into()) => {}
                () = self.wake.notified() => {}
            }
        }
    }
}
