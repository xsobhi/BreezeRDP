//! The host's loop: takes the newest picture of the screen, when the line has
//! room for one, and hands its data to the connection.
use super::{
    convert::Convert,
    desk::Desk,
    encode::Encoder,
    encoders::Encoders,
    gpu::Gpu,
    media,
    now::now,
    nv12::Nv12,
    screen::{Screen, Source},
};
use crate::game::{
    Camera,
    head::Head,
    order::Picture,
    pace::{Due, Pace},
    run::Host,
    size::Size,
    trace::{Step, count},
};
use anyhow::{Context as _, Result, anyhow};
use quinn::Connection;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// How soon a request for a repair is noticed while the screen stands still.
const LOOK: Duration = Duration::from_millis(4);

/// Bits per second that are plenty for this size and rate.
pub fn plenty(size: Size) -> u32 {
    let pixels = f64::from(size.width) * f64::from(size.height) * f64::from(size.fps);
    (pixels * 0.3).clamp(10e6, 150e6) as u32
}

/// `control`: the viewer may use mouse and keyboard.
pub fn camera(max_kbps: Option<u32>, control: bool) -> Camera {
    let film = move |connection: Connection, formats: u8| {
        media::start()?;
        let desk = Desk::open(&connection, control);
        let (gpu, mut screen) = Screen::main()?;
        gpu.first_in_line();
        let most = max_kbps.map_or_else(|| plenty(screen.size), |k| k.saturating_mul(1000));
        let encoders = Encoders::new(&gpu, formats, |text| eprintln!("Game mode: {text}"))?;
        let full = screen.size;
        film(
            connection,
            &gpu,
            &mut screen,
            encoders,
            (full, most),
            Instant::now(),
            move |packet| desk.hear(packet),
        )
    };
    Camera {
        film: Arc::new(film),
        now,
    }
}

/// `full` and `most`: the largest size and bitrate. `zero`: what the times that
/// go with the pictures count from. `other` gets the viewer's words.
pub fn film(
    connection: Connection,
    gpu: &Gpu,
    source: &mut dyn Source,
    mut encoders: Encoders,
    (full, most): (Size, u32),
    zero: Instant,
    other: impl Fn(&[u8]) + Send + Sync + 'static,
) -> Result<()> {
    let host = Arc::new(Host::new(connection, full, most, other));
    let sending = host.clone();
    tokio::spawn(async move { sending.run().await });
    let convert = Convert::new(gpu)?;
    let mut open: Option<(Encoder, Nv12)> = None;
    let mut number = 0;
    // When the newest picture that was not sent yet came on the screen.
    let mut new = None;
    let mut last = zero;
    let mut pace = Pace::new(zero);
    while !host.over() {
        let wait = if new.is_some() {
            Duration::from_millis(1)
        } else {
            LOOK
        };
        if let Some(at) = source.next(gpu, wait)? {
            new = Some(at);
            last = at;
            count(Step::New);
        }
        let order = host.order();
        let start = Instant::now();
        let what = match (order.repair, new) {
            (Some(_), _) => Due::Repair,
            (_, Some(_)) => Due::New,
            _ => Due::Same,
        };
        if order.skip {
            count(Step::Skipped);
        }
        if order.skip || !pace.now(start, what, order.size.fps) {
            continue;
        }
        let Some(view) = source.view() else {
            continue;
        };
        let fits = |(e, _): &(Encoder, _)| e.settings.size == order.size;
        let fresh = !open.as_ref().is_some_and(fits);
        if fresh {
            // Some cards allow only a few encoders at a time.
            drop(open.take());
            let encoder = encoders.open(gpu, &order)?;
            let there = Nv12::new(gpu, (order.size.width, order.size.height))?;
            open = Some((encoder, there));
        }
        let (encoder, there) = open.as_mut().context("No encoder")?;
        let changed = encoder.follow(order.bitrate);
        convert.encode(gpu, view, there);
        let asked = order.repair.is_some();
        let (data, key) = match encoder.encode(gpu, there, asked) {
            Ok((_, false)) if fresh => {
                encoders.failed(&anyhow!("does not start with a key picture"), 1);
                open = None;
                continue;
            }
            Ok(done) => done,
            Err(e) => {
                encoders.failed(&e, 3);
                open = None;
                continue;
            }
        };
        let head = Head {
            codec: encoder.settings.codec,
            size: (order.size.width as u16, order.size.height as u16),
            at: last.saturating_duration_since(zero).as_micros() as u32,
            waited: new.map_or(Duration::ZERO, |at| start.saturating_duration_since(at)),
            worked: start.elapsed(),
            bitrate: order.bitrate,
            loss: (order.loss * 10_000.) as u16,
        };
        host.picture(&Picture {
            base: (!key).then(|| number - 1),
            data: head.before(&data),
        });
        count(Step::Encoded);
        number += 1;
        new = None;
        // An encoder that cannot do as it is told starts again, with a key picture.
        if asked && !key || !changed {
            open = None;
        }
    }
    Ok(())
}
