//! For `far`: game mode's connection through the signed-in one, until its end.
use crate::game::{
    Pipe, line::Line, pipe::FAR, quic::enter_over, recv::Whole, run::view, ticket::Ticket,
    trace::say, wire::SOUND, word::Word,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::sync::mpsc::Sender;

pub async fn visit(
    pipe: Arc<Pipe>,
    ticket: Ticket,
    sink: Sender<Option<Whole>>,
    over: Sender<()>,
    rtt: Arc<Mutex<Duration>>,
    all: Arc<AtomicU64>,
) {
    let connection = match enter_over(pipe, FAR, &ticket).await {
        Ok(connection) => connection,
        Err(e) => {
            say(format_args!("no game mode: {e:#}"));
            let _ = over.send(()).await;
            return;
        }
    };
    let line = Arc::new(Line::new(connection.clone()));
    line.say([Word::Sound(false)]);
    let talk = line.clone();
    tokio::spawn(async move { talk.run().await });
    let clock = connection.clone();
    tokio::spawn(async move {
        while clock.close_reason().is_none() {
            *rtt.lock().unwrap() = clock.rtt();
            all.store(clock.stats().udp_rx.bytes, Relaxed);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    let other = |packet: &[u8]| {
        if packet.first() != Some(&SOUND) {
            let words = line.hear(packet).into_iter();
            words.for_each(|word| println!("{word:?}"));
        }
    };
    let end = view(connection, sink, Arc::default(), other).await;
    say(format_args!("game mode ended: {end:?}"));
    println!("ended: {end:?}");
    let _ = over.send(()).await;
}
