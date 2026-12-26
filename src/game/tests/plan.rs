//! What `far` does in the other computer's session: steps with the second they
//! come at, `8 run notepad;20 quiet hold`:
//! - `run` a command in Windows' Run box, `keys` 5b+26 (scan codes, all at once),
//! - `quiet hold` does not confirm Windows' own pictures, `quiet stop` asks it to
//!   send none, `quiet no` ends both,
//! - `size` 1280x720, `game` on or off, `end`,
//! - `cut 0` loses the connection and signs in again, `cut 20` takes nothing from
//!   the line for 20 s; `far` does these itself.
use crate::{
    Profile, auth,
    client::{self, Session},
    monitors::Want,
};
use ironrdp_input::{Operation, Scancode};
use ironrdp_session::image::DecodedImage;
use std::env::var;

pub fn size(text: &str) -> (usize, usize) {
    let (width, height) = text.split_once('x').unwrap();
    (width.parse().unwrap(), height.parse().unwrap())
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
        sound: var("BREEZE_SOUND").is_ok(),
        pictures: false,
    }
}

/// Of the plan, one thing at a time.
pub fn steps(plan: &str) -> Vec<(f64, String, String)> {
    let mut steps = Vec::new();
    for step in plan.split(';').filter(|s| !s.trim().is_empty()) {
        let mut parts = step.trim().splitn(3, ' ').map(str::to_owned);
        let at = parts.next().unwrap().parse().unwrap();
        let (what, with) = (parts.next().unwrap(), parts.next().unwrap_or_default());
        if what == "run" {
            steps.push((at, "keys".into(), "5b+13".into()));
            steps.push((at + 1.5, "text".into(), with));
            steps.push((at + 3., "keys".into(), "1c".into()));
        } else {
            steps.push((at, what, with));
        }
    }
    steps
}

/// The first pictures as they came, and the desktop at the end.
pub fn save(folder: &str, image: &DecodedImage, film: &[u8]) {
    std::fs::write(format!("{folder}/film.video"), film).unwrap();
    let (width, height) = (image.width().into(), image.height().into());
    xcap::image::RgbaImage::from_raw(width, height, image.data().to_vec())
        .unwrap()
        .save(format!("{folder}/desktop.png"))
        .unwrap();
}

pub async fn perform(session: &mut Session, what: &str, with: &str) {
    match (what, with) {
        ("keys", codes) => {
            let code = |c: &str| u8::from_str_radix(c, 16).unwrap();
            // Only the Windows key among those used here is an extended one.
            let keys = codes.split('+').map(code);
            let keys: Vec<_> = keys.map(|c| Scancode::from_u8(c == 0x5b, c)).collect();
            let down = keys.iter().map(|k| Operation::KeyPressed(*k));
            let up = keys.iter().rev().map(|k| Operation::KeyReleased(*k));
            session.send(Some(down.chain(up).collect())).await.unwrap();
        }
        ("text", text) => {
            let press = |c| {
                [
                    Operation::UnicodeKeyPressed(c),
                    Operation::UnicodeKeyReleased(c),
                ]
            };
            let keys = text.chars().flat_map(press).collect();
            session.send(Some(keys)).await.unwrap();
        }
        ("quiet", how) => {
            session.hold(how == "hold").await.unwrap();
            session.pause(how == "stop").await.unwrap();
        }
        ("size", to) => {
            let (width, height) = size(to);
            let want = Want::Size(width as u32, height as u32);
            println!("resize {:?}", session.resize(&want).await);
        }
        other => panic!("{other:?}"),
    }
}
