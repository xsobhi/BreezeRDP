//! By hand: signs in to a real Windows computer, starts something there and
//! counts the pictures of game mode, without a window.
//! `BREEZE_FAR` names a file with five lines: host, port, user, password, and the
//! SHA-256 of the certificate.
//! `BREEZE_RUN`: what to type into Windows' Run box after signing in, `BREEZE_LONG`:
//! seconds, `BREEZE_QUIET`: `stop` asks the session to stop sending its own
//! picture, `hold` does not confirm those that came,
//! `BREEZE_FORMATS`: a number, see `Codec`; `BREEZE_SAVE`: a folder for the first pictures and the last desktop.
use crate::{
    Profile, auth, client,
    game::{
        Answer, FULL, head::Head, line::Line, pipe::FAR, quic::enter_over, run::view, ticket_for,
        wire::SOUND, word::Word,
    },
};
use ironrdp_input::{Operation, Scancode};
use std::{
    env::var,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc::channel, time::interval};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "by hand, with a Windows computer"]
async fn count_pictures() {
    let file = std::fs::read_to_string(var("BREEZE_FAR").unwrap()).unwrap();
    let mut lines = file.lines().map(str::to_owned);
    let mut next = || lines.next().expect("five lines");
    let long = var("BREEZE_LONG").map_or(30, |s| s.parse().unwrap());
    let options = client::Options {
        host: next(),
        port: next().parse().unwrap(),
        user: next(),
        domain: None,
        password: next(),
        pin: Some(auth::parse_pin(&next()).unwrap()),
        profile: Profile::Native,
        size: Some((1920, 1080)),
        udp: var("BREEZE_UDP").is_ok(),
        clipboard: false,
        sound: false,
        pictures: false,
    };
    let mut session = client::connect(options).await.unwrap();
    println!(
        "signed in, {}x{}",
        session.image.width(),
        session.image.height()
    );
    let formats = var("BREEZE_FORMATS").map_or(1, |f| f.parse().unwrap());
    let start = Instant::now();
    let mut typing = var("BREEZE_RUN").ok();
    let (mut tick, mut turn) = (interval(Duration::from_millis(12)), 0u32);
    let (mut asked, mut quiet) = (None::<Instant>, false);
    let (sink, mut pictures) = channel(64);
    let mut packets = None;
    let (mut count, mut bytes, mut waited, mut worked) = (0, 0, 0., 0.);
    let (mut desktop, mut second) = (0, Instant::now());
    let mut film = Vec::new();
    while start.elapsed() < Duration::from_secs(long) {
        let packet = async {
            match &mut packets {
                Some(packets) => tokio::sync::mpsc::Receiver::recv(packets).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            Some(packet) = packet => { session.say_game(packet).await.unwrap(); }
            Some(Some(whole)) = pictures.recv() => {
                let whole: crate::game::recv::Whole = whole;
                let (head, data) = Head::split(&whole.data).unwrap();
                count += 1;
                bytes += data.len();
                waited += head.waited.as_secs_f64() * 1000.;
                worked += head.worked.as_secs_f64() * 1000.;
                if count == 1 && film.is_empty() {
                    println!("first picture {:?} {:?}, key {}", head.codec, head.size, whole.key);
                }
                if film.len() < 4 << 20 {
                    film.extend_from_slice(data);
                }
            }
            outputs = session.read() => {
                let outputs = outputs.unwrap();
                desktop += usize::from(session.outputs(outputs).await.unwrap());
            }
            _ = tick.tick() => {}
        }
        if second.elapsed() > Duration::from_secs(1) {
            let n = f64::from(count.max(1));
            println!(
                "{:5.1} s: {count} pictures, {:.1} Mbit/s, waited {:.1} ms, worked {:.1} ms; desktop {desktop} times",
                start.elapsed().as_secs_f64(),
                bytes as f64 * 8e-6 / second.elapsed().as_secs_f64(),
                waited / n,
                worked / n,
            );
            (count, bytes, waited, worked, desktop) = (0, 0, 0., 0., 0);
            second = Instant::now();
            turn += 1;
            // Win+R, the text, Enter.
            match (turn, &typing) {
                (8, Some(_)) => {
                    let (win, r) = (
                        Scancode::from_u8(true, 0x5b),
                        Scancode::from_u8(false, 0x13),
                    );
                    let keys = [
                        Operation::KeyPressed(win),
                        Operation::KeyPressed(r),
                        Operation::KeyReleased(r),
                        Operation::KeyReleased(win),
                    ];
                    session.send(Some(keys.into())).await.unwrap();
                }
                (10, Some(text)) => {
                    for c in text.chars() {
                        let c = [
                            Operation::UnicodeKeyPressed(c),
                            Operation::UnicodeKeyReleased(c),
                        ];
                        session.send(Some(c.into())).await.unwrap();
                    }
                }
                (12, Some(_)) => {
                    let enter = Scancode::from_u8(false, 0x1c);
                    let keys = [Operation::KeyPressed(enter), Operation::KeyReleased(enter)];
                    session.send(Some(keys.into())).await.unwrap();
                    typing = None;
                }
                _ => {}
            }
        }
        match session.game_answer() {
            Some(Ok(Answer::Ticket(ticket))) => {
                println!("ticket, beside {}, port {}", ticket.beside, ticket.port);
                let (pipe, out) = session.game_pipe().unwrap();
                packets = Some(out);
                let sink = sink.clone();
                tokio::spawn(async move {
                    let connection = enter_over(pipe, FAR, &ticket).await.unwrap();
                    println!("connected");
                    let line = Arc::new(Line::new(connection.clone()));
                    line.say([Word::Sound(false)]);
                    let talk = line.clone();
                    tokio::spawn(async move { talk.run().await });
                    let clock = connection.clone();
                    tokio::spawn(async move {
                        while clock.close_reason().is_none() {
                            println!("       rtt {:?}", clock.rtt());
                            tokio::time::sleep(Duration::from_secs(3)).await;
                        }
                    });
                    let other = |packet: &[u8]| {
                        if packet.first() != Some(&SOUND) {
                            line.hear(packet)
                                .into_iter()
                                .for_each(|w| println!("{w:?}"));
                        }
                    };
                    let end = view(connection, sink, Arc::default(), other).await;
                    println!("ended: {end:?}");
                });
            }
            Some(Ok(Answer::Full(full))) => println!("full {full}"),
            Some(Ok(Answer::Later)) => println!("later"),
            Some(Err(e)) => println!("{e:#}"),
            None => {}
        }
        let due = asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2));
        if packets.is_none() && due && session.say_game(ticket_for(formats)).await.unwrap() {
            println!("asked for a ticket");
            session.say_game(FULL).await.unwrap();
            asked = Some(Instant::now());
        }
        // After a while with both, to compare.
        if !quiet && turn == 30 {
            quiet = true;
            match var("BREEZE_QUIET").as_deref() {
                Ok("stop") => session.pause(true).await.unwrap(),
                Ok("hold") => session.hold(true).await.unwrap(),
                _ => continue,
            }
            println!("no more of its own picture, please");
        }
    }
    if let Ok(folder) = var("BREEZE_SAVE") {
        std::fs::write(format!("{folder}/film.h264"), film).unwrap();
        let (width, height) = (session.image.width(), session.image.height());
        let pixels = session.image.data().to_vec();
        xcap::image::RgbaImage::from_raw(width.into(), height.into(), pixels)
            .unwrap()
            .save(format!("{folder}/desktop.png"))
            .unwrap();
    }
    let _ = session.close().await;
}
