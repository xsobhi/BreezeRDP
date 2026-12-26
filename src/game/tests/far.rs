//! By hand, from Linux: signs in to a real Windows computer, does things there
//! and counts the pictures of game mode and the bytes on the line, without a window.
//! `BREEZE_FAR`: a file with five lines: host, port, user, password, and the
//! SHA-256 of the certificate.
//! `BREEZE_PLAN`: what to do there, see `plan`.
//! `BREEZE_UDP`: over UDP where Windows offers it; `line` then counts little.
//! `BREEZE_FORMATS`: a number, see `Codec`; `BREEZE_SIZE`: the first desktop;
//! `BREEZE_BLIND`: offer H.264 for Windows' own picture, see `Blind`;
//! `BREEZE_SAVE`: a folder for the first pictures and the last desktop.
use super::{
    flight::{Flight, line},
    plan::{perform, size, steps},
};
use crate::{
    Profile, auth, client,
    game::{
        Answer, FULL, head::Head, line::Line, pipe::FAR, quic::enter_over, recv::Whole, run::view,
        ticket_for, wire::SOUND, word::Word,
    },
};
use ironrdp_egfx::decode::{DecodedFrame, DecoderResult, H264Decoder, Yuv420Frame};
use std::{
    env::var,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc::{Receiver, channel},
    time::interval,
};

/// Takes every picture for grey, so that Windows sends what it sends to a viewer on
/// Windows. This one here has no H.264.
#[cfg_attr(windows, allow(dead_code))]
pub struct Blind;
impl H264Decoder for Blind {
    fn decode(&mut self, _: &[u8]) -> DecoderResult<DecodedFrame> {
        Ok(DecodedFrame::new(vec![90; 2560 * 1440 * 4], 2560, 1440))
    }
    fn decode_yuv420(&mut self, _: &[u8]) -> DecoderResult<Yuv420Frame> {
        let half = || vec![128; 1280 * 720];
        Yuv420Frame::new(
            2560,
            1440,
            vec![90; 2560 * 1440],
            2560,
            half(),
            half(),
            1280,
        )
    }
    fn supports_yuv420(&self) -> bool {
        true
    }
}

/// What the five lines and the variables say.
pub fn login(file: &str) -> client::Options {
    let mut lines = file.lines().map(str::to_owned);
    let mut next = || lines.next().expect("five lines");
    client::Options {
        host: next(),
        port: next().parse().unwrap(),
        user: next(),
        domain: None,
        password: next(),
        pin: Some(auth::parse_pin(&next()).unwrap()),
        profile: Profile::Native,
        size: Some(size(&var("BREEZE_SIZE").unwrap_or("1920x1080".into()))),
        udp: var("BREEZE_UDP").is_ok(),
        clipboard: false,
        sound: false,
        pictures: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "by hand, with a Windows computer"]
async fn count_pictures() {
    let options = login(&std::fs::read_to_string(var("BREEZE_FAR").unwrap()).unwrap());
    let (host, port) = (options.host.clone(), options.port);
    let mut session = client::connect(options).await.unwrap();
    let (width, height) = (session.image.width(), session.image.height());
    println!("signed in, {width}x{height}");
    let mut plan = steps(&var("BREEZE_PLAN").unwrap());
    let formats = var("BREEZE_FORMATS").map_or(1, |f| f.parse().unwrap());
    let start = Instant::now();
    let mut tick = interval(Duration::from_millis(12));
    let (mut on, mut asked) = (true, None::<Instant>);
    let (sink, mut pictures) = channel::<Option<Whole>>(64);
    let (over, mut ended) = channel(4);
    let mut packets = None::<Receiver<Vec<u8>>>;
    let (mut flight, mut desktop, mut film) = (Flight::default(), 0, Vec::new());
    let (mut second, mut before) = (Instant::now(), line(&host, port));
    'all: loop {
        let packet = async {
            match &mut packets {
                Some(packets) => packets.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            Some(packet) = packet => { session.say_game(packet).await.unwrap(); }
            Some(Some(whole)) = pictures.recv() => {
                let (head, data) = Head::split(&whole.data).unwrap();
                if film.is_empty() {
                    println!("first picture {:?} {:?}, key {}", head.codec, head.size, whole.key);
                }
                if film.len() < 4 << 20 {
                    film.extend_from_slice(data);
                }
                flight.picture(&head, data.len(), whole.came);
            }
            Some(()) = ended.recv() => packets = None,
            outputs = session.read() => {
                let outputs = outputs.unwrap();
                desktop += usize::from(session.outputs(outputs).await.unwrap());
            }
            _ = tick.tick() => {}
        }
        if second.elapsed() > Duration::from_secs(1) {
            let now = line(&host, port);
            println!(
                "{:5.1} s: line {:5.1} Mbit/s, desktop {desktop:3}; {}",
                start.elapsed().as_secs_f64(),
                (now - before) as f64 * 8e-6 / second.elapsed().as_secs_f64(),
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
                tokio::spawn(async move {
                    let connection = enter_over(pipe, FAR, &ticket).await.unwrap();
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
                    println!("ended: {end:?}");
                    let _ = over.send(()).await;
                });
            }
            Some(Ok(Answer::Full(full))) => println!("full {full}"),
            Some(Ok(Answer::Later)) => println!("later"),
            Some(Err(e)) => println!("{e:#}"),
            None => {}
        }
        let due = asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2));
        if on && packets.is_none() && due && session.say_game(ticket_for(formats)).await.unwrap() {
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
                ("end", _) => break 'all,
                (what, with) => perform(&mut session, what, with).await,
            }
        }
    }
    if let Ok(folder) = var("BREEZE_SAVE") {
        std::fs::write(format!("{folder}/film.video"), film).unwrap();
        let (width, height) = (session.image.width(), session.image.height());
        let pixels = session.image.data().to_vec();
        xcap::image::RgbaImage::from_raw(width.into(), height.into(), pixels)
            .unwrap()
            .save(format!("{folder}/desktop.png"))
            .unwrap();
    }
    let _ = session.close().await;
}
