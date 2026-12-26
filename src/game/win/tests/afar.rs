//! By hand: the whole viewer, see `viewer`, against a real Windows computer.
use super::{
    marks::{CELL, Mark, read},
    viewer::{button, key, open, post, until},
};
use crate::{
    flow,
    game::{
        numbers::{Numbers, percent},
        tests::{flight::Flight, plan::login},
        trace::{Step, say, total},
        win::{pane::WATCH, pattern::Reader},
    },
    native,
};
use std::{
    env::var,
    sync::{Arc, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

/// Longer without a new picture is worth a line.
const GAP: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Saw {
    numbers: Numbers,
    flight: Flight,
    /// The newest number, and when it came up.
    last: Option<(u16, Instant)>,
    mark: Option<Mark>,
    /// Since the last report.
    new: u32,
    damaged: u32,
    longest: Duration,
}

/// What the viewer decodes from now on. The picture was `width` wide.
fn watch(width: u32) -> Arc<Mutex<Saw>> {
    let saw = Arc::new(Mutex::new(Saw::default()));
    let (sink, mut reader) = (saw.clone(), None);
    *WATCH.lock().unwrap() = Some(Box::new(move |way, gpu, picture| {
        // After signing in again there is another device.
        if !matches!(&reader, Some((device, _)) if *device == gpu.device) {
            reader = Some((gpu.device.clone(), Reader::new(gpu, width).unwrap()));
        }
        let number = reader.as_ref().unwrap().1.number(gpu, picture).unwrap();
        let mut saw = sink.lock().unwrap();
        saw.numbers.add(*way);
        saw.flight
            .picture(&way.head, way.bytes, (way.first, way.whole));
        let Some(number) = number else {
            saw.damaged += 1;
            return;
        };
        saw.mark = Some(read(number));
        if saw.last.is_none_or(|(n, _)| n != number) {
            let now = Instant::now();
            let gap = saw.last.map_or(Duration::ZERO, |(_, at)| now - at);
            if gap > GAP {
                say(format_args!("{} ms without a new picture", gap.as_millis()));
            }
            saw.longest = saw.longest.max(gap);
            saw.last = Some((number, now));
            saw.new += 1;
        }
    }));
    saw
}

/// Presses the key and the button there and waits for each to show in the picture.
/// In ms, None: it did not within 3 s.
fn hands(saw: &Mutex<Saw>, count: u32, (width, height): (u32, u32)) -> [Option<f64>; 2] {
    let mark = |wanted: &dyn Fn(Mark) -> bool| {
        let took = until(3, || saw.lock().unwrap().mark.is_some_and(wanted));
        took.map(|d| d.as_secs_f64() * 1e3)
    };
    let free = |m| matches!(m, Mark::Free(_));
    let at = (
        count * 397 % (width - 99) + 50,
        count * 211 % (height - 99) + 50,
    );
    mark(&free);
    key(true);
    let first = mark(&|m| m == Mark::Key);
    key(false);
    mark(&free);
    button(true, at);
    let near = |a: u32, b: u32| a.abs_diff(b / CELL) <= 1;
    let second = mark(&|m| matches!(m, Mark::Click(x, y) if near(x, at.0) && near(y, at.1)));
    button(false, at);
    [first, second]
}

/// Loses the line and waits until picture and sound are back.
fn cut(saw: &Mutex<Saw>, how: u64) {
    say(format_args!(
        "---- cut: {how} (0: gone, else seconds without a word)"
    ));
    let start = Instant::now();
    *flow::CUT.lock().unwrap() = Some(how);
    // What had come already is still shown.
    sleep(Duration::from_secs(1));
    let (since, sound) = (Instant::now(), total(Step::Sound));
    let took = |done: &dyn Fn() -> bool| until(90, done).map(|_| start.elapsed().as_secs_f64());
    let picture = took(&|| saw.lock().unwrap().last.is_some_and(|(_, at)| at > since));
    let heard = took(&|| total(Step::Sound) > sound + 5);
    say(format_args!(
        "---- picture back {picture:.1?} s after the cut, sound {heard:.1?} s"
    ));
}

/// By hand, with `breezerdp session` and `a_picture_that_answers` running there. The
/// login comes in as five lines, see `far`, and so do most variables.
/// `BREEZE_LONG`: seconds, `BREEZE_CUT`: `0,20` loses the line twice, see `cut`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "by hand, with a Windows computer"]
async fn the_whole_viewer_with_a_windows_computer() {
    let mut options = login(&std::io::read_to_string(std::io::stdin()).unwrap());
    options.sound = true;
    let (width, height) = options.size.unwrap();
    let size = (width as u32, height as u32);
    let saw = watch(size.0);
    let start = Instant::now();
    let _ = std::net::TcpStream::connect((options.host.as_str(), options.port));
    let rtt = start.elapsed();
    println!("round trip {:.1} ms", rtt.as_secs_f64() * 1e3);
    *saw.lock().unwrap().flight.rtt.lock().unwrap() = rtt;
    let long = Duration::from_secs(var("BREEZE_LONG").map_or(60, |s| s.parse().unwrap()));
    let person = std::thread::spawn(move || {
        until(30, || native::handle() != 0).expect("a window");
        // As large as the desktop, although this session's screen is smaller.
        let window = HWND(native::handle() as *mut _);
        let how = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING;
        let (w, h) = (size.0 as i32 + 16, size.1 as i32 + 39);
        let _ = unsafe { SetWindowPos(window, None, 0, 0, w, h, how) };
        let shown = until(30, || saw.lock().unwrap().mark.is_some());
        println!("first picture after {shown:?}");
        let start = Instant::now();
        let cuts = var("BREEZE_CUT").unwrap_or_default();
        let cuts: Vec<u64> = cuts.split(',').flat_map(str::parse).collect();
        let between = long / (cuts.len() as u32 + 1);
        let mut cuts = cuts.into_iter().zip(1..).peekable();
        let (mut took, mut lost) = ([Vec::new(), Vec::new()], 0);
        for count in 0.. {
            if start.elapsed() > long || native::handle() == 0 {
                break;
            }
            if let Some((how, _)) = cuts.next_if(|(_, n)| start.elapsed() > between * *n) {
                cut(&saw, how);
            }
            let round = Instant::now();
            for (took, new) in took.iter_mut().zip(hands(&saw, count, size)) {
                took.extend(new);
                lost += u32::from(new.is_none());
            }
            sleep(Duration::from_secs(10).saturating_sub(round.elapsed()));
            let mut saw = saw.lock().unwrap();
            let [first, second] = saw.numbers.text(Duration::ZERO);
            let flight = saw.flight.text(Duration::from_secs(10));
            println!(
                "{:4.0} s: {} new, {} damaged, longest gap {} ms; {first}; {second}; {flight}",
                start.elapsed().as_secs_f64(),
                std::mem::take(&mut saw.new),
                std::mem::take(&mut saw.damaged),
                std::mem::take(&mut saw.longest).as_millis(),
            );
        }
        for (what, took) in ["key", "click"].iter().zip(&mut took) {
            let [half, most] = [50, 95].map(|share| percent(took, share));
            println!(
                "{what} to picture: {half:.0} ms, 95 % {most:.0}, of {}",
                took.len()
            );
        }
        println!("{lost} never showed");
        post(WM_CLOSE, 0, 0);
    });
    println!("ended: {:?}", open(options).await);
    person.join().unwrap();
}
