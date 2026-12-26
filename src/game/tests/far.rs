//! By hand, from Linux: signs in to a real Windows computer, does things there
//! and counts the pictures of game mode and the bytes on the line, without a window.
//! `BREEZE_FAR`: a file with five lines: host, port, user, password, and the
//! SHA-256 of the certificate.
//! `BREEZE_PLAN`: what to do there, see `plan`.
//! `BREEZE_UDP`: over UDP where Windows offers it; `line` then counts little.
//! `BREEZE_FORMATS`: a number, see `Codec`; `BREEZE_SIZE`: the first desktop;
//! `BREEZE_SOUND`: with sound; `BREEZE_TRACE`: see `trace`;
//! `BREEZE_BLIND`: offer H.264 for Windows' own picture, see `Blind`;
//! `BREEZE_SAVE`: a folder for the first pictures and the last desktop.
use super::{
    flight::{Flight, line},
    plan::{login, perform, save, steps},
    visit::visit,
};
use crate::{
    client,
    game::{
        Answer, FULL,
        head::Head,
        recv::Whole,
        ticket_for,
        trace::{self, Step, say, total},
    },
};
use std::{
    env::var,
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc::{Receiver, channel},
    time::interval,
};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "by hand, with a Windows computer"]
async fn count_pictures() {
    let options = login(&std::fs::read_to_string(var("BREEZE_FAR").unwrap()).unwrap());
    let (host, port) = (options.host.clone(), options.port);
    trace::start();
    let mut plan = steps(&var("BREEZE_PLAN").unwrap());
    let formats = var("BREEZE_FORMATS").map_or(1, |f| f.parse().unwrap());
    let start = Instant::now();
    let mut tick = interval(Duration::from_millis(12));
    // Windows' own pictures are to be held back, also after signing in again.
    let (mut on, mut quiet) = (true, false);
    let (mut flight, mut desktop, mut film) = (Flight::default(), 0, Vec::new());
    let (mut second, mut before, mut sound) = (Instant::now(), 0, 0);
    // The last picture, the longest time without one, and the longest time this
    // program itself did not get to its work.
    let (mut newest, mut gap, mut turn) = (None::<Instant>, Duration::ZERO, Instant::now());
    let mut pause = Duration::ZERO;
    let mut tries = 0;
    'again: loop {
        let mut session = match client::connect(options.clone()).await {
            Ok(session) => session,
            Err(e) if tries < 15 => {
                say(format_args!("not signed in: {e:#}"));
                tries += 1;
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            Err(e) => panic!("{e:#}"),
        };
        tries = 0;
        let (width, height) = (session.image.width(), session.image.height());
        println!("signed in, {width}x{height}");
        let mut asked = None::<Instant>;
        let (sink, mut pictures) = channel::<Option<Whole>>(64);
        let (over, mut ended) = channel(4);
        let mut packets = None::<Receiver<Vec<u8>>>;
        let mut held = false;
        loop {
            pause = pause.max(turn.elapsed());
            turn = Instant::now();
            let packet = async {
                match &mut packets {
                    Some(packets) => packets.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                Some(packet) = packet => {
                    if let Err(e) = session.say_game(packet).await {
                        say(format_args!("---- lost: {e:#}"));
                        continue 'again;
                    }
                }
                Some(Some(whole)) = pictures.recv() => {
                    let (head, data) = Head::split(&whole.data).unwrap();
                    if film.is_empty() {
                        println!("first picture {:?} {:?}, key {}", head.codec, head.size, whole.key);
                    }
                    if film.len() < 4 << 20 {
                        film.extend_from_slice(data);
                    }
                    flight.picture(&head, data.len(), whole.came);
                    let now = Instant::now();
                    let long = newest.replace(now).map_or(Duration::ZERO, |at| now - at);
                    if long > Duration::from_millis(250) {
                        say(format_args!("{} ms without a picture", long.as_millis()));
                    }
                    gap = gap.max(long);
                    if quiet && !held {
                        held = true;
                        session.hold(true).await.unwrap();
                    }
                }
                Some(()) = ended.recv() => packets = None,
                outputs = session.read() => {
                    let done = match outputs {
                        Ok(outputs) => session.outputs(outputs).await,
                        Err(e) => Err(e),
                    };
                    match done {
                        Ok(new) => desktop += usize::from(new),
                        Err(e) => {
                            say(format_args!("---- lost: {e:#}"));
                            continue 'again;
                        }
                    }
                }
                _ = tick.tick() => session.watch().await.unwrap(),
            }
            if second.elapsed() > Duration::from_secs(1) {
                let now = line(&host, port);
                let heard = total(Step::Sound);
                let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
                println!(
                    "{:5.1} s: load here {}, own pause {} ms, longest gap {} ms, sound {}, line {:5.1} Mbit/s, desktop {desktop:3}; {}",
                    start.elapsed().as_secs_f64(),
                    load.split(' ').next().unwrap_or_default(),
                    std::mem::take(&mut pause).as_millis(),
                    std::mem::take(&mut gap).as_millis(),
                    heard - std::mem::replace(&mut sound, heard),
                    now.saturating_sub(before) as f64 * 8e-6 / second.elapsed().as_secs_f64(),
                    flight.text(second.elapsed()),
                );
                (second, before, desktop) = (Instant::now(), now, 0);
            }
            match session.game_answer() {
                Some(Ok(Answer::Ticket(ticket))) => {
                    println!("ticket, beside {}, port {}", ticket.beside, ticket.port);
                    let (pipe, out) = session.game_pipe().unwrap();
                    packets = Some(out);
                    let (sink, over) = (sink.clone(), over.clone());
                    let (rtt, all) = (flight.rtt.clone(), flight.all.clone());
                    tokio::spawn(visit(pipe, ticket, sink, over, rtt, all));
                }
                Some(Ok(Answer::Full(full))) => println!("full {full}"),
                Some(Ok(Answer::Later)) => println!("later"),
                Some(Err(e)) => println!("{e:#}"),
                None => {}
            }
            let due = asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2));
            if on
                && packets.is_none()
                && due
                && session.say_game(ticket_for(formats)).await.unwrap()
            {
                println!("asked for a ticket");
                session.say_game(FULL).await.unwrap();
                asked = Some(Instant::now());
            }
            let now = start.elapsed().as_secs_f64();
            for (at, what, with) in plan.extract_if(.., |(at, ..)| *at <= now) {
                println!("---- {at} {what} {with}");
                match (what.as_str(), with.as_str()) {
                    ("game", how) => {
                        on = how == "on";
                        // Without its packets the connection ends by itself.
                        packets = None;
                    }
                    ("end", _) => {
                        if let Ok(folder) = var("BREEZE_SAVE") {
                            save(&folder, &session.image, &film);
                        }
                        let _ = session.close().await;
                        break 'again;
                    }
                    ("cut", "0") => continue 'again,
                    ("cut", long) => {
                        tokio::time::sleep(Duration::from_secs(long.parse().unwrap())).await;
                    }
                    ("quiet", how) => {
                        (quiet, held) = (how == "hold", how == "hold" && newest.is_some());
                        if held || !quiet {
                            perform(&mut session, "quiet", how).await;
                        }
                    }
                    (what, with) => perform(&mut session, what, with).await,
                }
            }
        }
    }
}
