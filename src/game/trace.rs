//! To find out why pictures stood still: with BREEZE_TRACE set, both programs write
//! what happened in every second to their error output. A step that is missing in a
//! line did not happen, and a missing line means that the whole program stood still.
use std::{
    fmt::{Display, Write as _},
    sync::{
        LazyLock, Once,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

macro_rules! steps {
    ($($step:ident $name:literal $what:literal)*) => {
        #[derive(Clone, Copy)]
        pub enum Step { $(#[doc = $what] $step),* }
        const NAMES: &[&str] = &[$($name),*];
    };
}

steps! {
    New "new" "The other computer's screen changed."
    Lost "screen-lost" "Windows took the screen away from the capture."
    Skipped "skipped" "No room on the line for a picture."
    Encoded "encoded" "Encoded and handed to the connection."
    Out "out" "Packets for the channel."
    Full "full" "Packets for the channel that found no room."
    Written "written" "Windows took a message for the channel."
    In "in" "Packets from the channel."
    Whole "whole" "Pictures with all their pieces."
    Decoded "decoded" "Pictures decoded."
    Shown "shown" "Pictures given to the window."
    Desktop "desktop" "Changes of Windows' own picture."
    Sound "sound" "Pieces of sound on the signed-in connection."
}

static COUNTS: [AtomicU32; NAMES.len()] = [const { AtomicU32::new(0) }; NAMES.len()];
static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("BREEZE_TRACE").is_some());

pub fn count(step: Step) {
    COUNTS[step as usize].fetch_add(1, Relaxed);
}

/// Since the program started.
#[cfg(test)]
pub fn total(step: Step) -> u32 {
    COUNTS[step as usize].load(Relaxed)
}

/// Time of day in UTC, to lay both computers' lines side by side.
fn clock() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let ms = now.unwrap_or_default().as_millis() as u64 % 86_400_000;
    let (s, ms) = (ms / 1000, ms % 1000);
    format!("{:02}:{:02}:{:02}.{ms:03}", s / 3600, s / 60 % 60, s % 60)
}

/// Something that happens once. Never what a person typed or copied.
pub fn say(what: impl Display) {
    if *ON {
        eprintln!("{} {what}", clock());
    }
}

fn line(before: &mut [u32]) -> String {
    let mut line = String::from("-");
    for ((count, before), name) in COUNTS.iter().zip(before).zip(NAMES) {
        let now = count.load(Relaxed);
        let new = now.wrapping_sub(std::mem::replace(before, now));
        if new > 0 {
            let _ = write!(line, " {name} {new}");
        }
    }
    line
}

/// Starts the lines, if they are wanted.
pub fn start() {
    static ONCE: Once = Once::new();
    if *ON {
        ONCE.call_once(|| {
            std::thread::spawn(|| {
                let mut before = [0; NAMES.len()];
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    say(line(&mut before));
                }
            });
        });
    }
}

#[test]
fn a_line_has_what_happened_since_the_last_one() {
    // Nothing else in the tests counts this one.
    let mut before = [0; NAMES.len()];
    line(&mut before);
    count(Step::Lost);
    count(Step::Lost);
    assert!(line(&mut before).contains(" screen-lost 2"));
    assert!(!line(&mut before).contains("screen-lost"));
}
