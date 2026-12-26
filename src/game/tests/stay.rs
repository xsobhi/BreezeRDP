//! Game mode through the channel of the signed-in session.
use super::{
    lines::GOOD,
    session::camera,
    sim::{Line, play},
};
use crate::{
    auth,
    game::{
        ask::{FULL, ticket_for},
        camera::Now,
        link::{LATER, STATE},
        pipe::{FAR, Pipe},
        quic::enter_over,
        run::view,
        stay::{Ends, serve},
        tests::synthetic::Synthetic,
        ticket::Ticket,
    },
};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::mpsc::{Receiver, Sender, channel},
    task::JoinHandle,
    time::timeout,
};

const SOON: Duration = Duration::from_secs(5);

/// A helper with nobody at the other end yet.
fn helper(now: fn() -> Now) -> (Sender<Vec<u8>>, Receiver<Vec<u8>>, JoinHandle<()>) {
    let (say, come) = channel(256);
    let (go, hear) = channel(256);
    let film = camera((320, 200)).film;
    let run = tokio::spawn(async move {
        let camera = crate::game::Camera { film, now };
        serve(Ends { come, go }, &auth::identity().unwrap(), camera).await;
    });
    (say, hear, run)
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_come_through_the_signed_in_session() {
    let (say, mut hear, run) = helper(|| Now {
        open: true,
        full: true,
    });
    say.send(FULL.into()).await.unwrap();
    assert_eq!(hear.recv().await.unwrap(), [STATE, 1]);
    say.send(ticket_for(1).into()).await.unwrap();
    let ticket = Ticket::read(&hear.recv().await.unwrap()).unwrap();
    assert!(ticket.port == 0 && ticket.beside);
    let (pipe, packets) = Pipe::new(say.clone());
    tokio::spawn(async move {
        while let Some(message) = hear.recv().await {
            let _ = packets.try_send(message);
        }
    });
    let connection = enter_over(pipe, FAR, &ticket).await.unwrap();
    let (sink, mut pictures) = channel(8);
    let seen = tokio::spawn(view(connection.clone(), sink, Arc::default(), |_| {}));
    // A busy computer may drop some, never mix them up.
    let mut next = 0;
    for _ in 0..30 {
        let whole = timeout(SOON, pictures.recv()).await.unwrap();
        let whole = whole.unwrap().unwrap();
        assert!(whole.number >= next, "{} after {next}", whole.number);
        next = whole.number + 1;
        Synthetic::check(&whole);
    }
    // The same ticket is worth nothing afterwards.
    let (again, _) = Pipe::new(say);
    assert!(enter_over(again, FAR, &ticket).await.is_err());
    // The viewer is gone, and with it everything.
    connection.close(0u32.into(), b"");
    assert!(timeout(SOON, seen).await.unwrap().unwrap().is_err());
    drop((connection, pictures));
    timeout(SOON, run).await.expect("the helper hangs").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_ticket_for_the_lock_screen() {
    let (say, mut hear, _run) = helper(|| Now {
        open: false,
        full: true,
    });
    say.send(ticket_for(1).into()).await.unwrap();
    assert_eq!(hear.recv().await.unwrap(), [LATER]);
    say.send(FULL.into()).await.unwrap();
    assert_eq!(hear.recv().await.unwrap(), [STATE, 0]);
}

#[test]
fn a_channel_that_stands_still_has_lost_nothing() {
    // A lost packet of TCP: nothing for 200 ms, then everything at once.
    let line = Line {
        sure: true,
        longer: |at| Duration::from_millis(200u64.saturating_sub(at.as_millis() as u64 % 5000)),
        ..GOOD
    };
    let out = play(&line, 30, false);
    out.print("a channel, 200 ms of nothing");
    assert!(out.freeze(0.) < 350., "{}", out.freeze(0.));
    assert_eq!((out.keys, out.sizes.len()), (1, 1));
    assert!(*out.bitrate.last().unwrap() > 19_000_000);
}

#[test]
fn a_channel_that_lost_something_after_all() {
    let line = Line {
        sure: true,
        lost: |at, _| (3000..3020).contains(&at.as_millis()),
        ..GOOD
    };
    let out = play(&line, 10, false);
    out.print("a channel with a gap");
    assert_eq!(out.keys, 2);
    assert!(out.freeze(0.) < 1300., "{}", out.freeze(0.));
}
