//! Drives the library API the Android app uses, one command per input line.
//! For tests against private servers: `drive HOST PORT USER TRUSTED_FILE`,
//! password on the first line. A certificate question is answered with yes.
#[cfg(any(windows, target_os = "macos"))]
fn main() {}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    use breezecore::{Desktop, Event, Input, Options, Profile};
    use std::{io::BufRead, path::PathBuf, time::Duration};
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [host, port, user, trusted] = args.as_slice() else {
        anyhow::bail!("drive HOST PORT USER TRUSTED_FILE");
    };
    let (port, trusted) = (port.parse()?, PathBuf::from(trusted));
    let mut lines = std::io::stdin().lock().lines();
    let password = lines.next().transpose()?.unwrap_or_default();
    if let Some(question) = breezecore::probe(host, port, &trusted)? {
        println!("question: {}", question.title());
        breezecore::accept(&question, &trusted)?;
    }
    let options = Options {
        host: host.clone(),
        port,
        user: user.clone(),
        domain: None,
        pin: None,
        profile: Profile::Balanced,
        password,
        udp: true,
        clipboard: true,
        sound: true,
        pictures: false,
        pictures_in: None,
        saver: false,
        size: None,
    };
    let desktop = std::sync::Arc::new(Desktop::open(options, trusted));
    let watched = desktop.clone();
    let events = std::thread::spawn(move || {
        loop {
            match watched.event(Duration::from_secs(1)) {
                Some(Event::Changed) => watched.frame(|f| f.dirty = None),
                Some(Event::Clipboard) => {
                    println!("copied: {:?}", watched.take_clipboard().unwrap_or_default());
                }
                Some(Event::Closed(why)) => return println!("closed: {why}"),
                Some(Event::Untrusted) => return println!("untrusted"),
                Some(event) => println!("{event:?}"),
                None => {}
            }
        }
    });
    for line in lines {
        let line = line?;
        let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let mut numbers = rest.split(' ').filter_map(|n| n.parse::<i32>().ok());
        let mut n = || numbers.next().unwrap_or(0);
        match word {
            "move" => desktop.input(Input::Move(n() as u16, n() as u16)),
            "button" => desktop.input(Input::Button(n() as u8, n() != 0)),
            "wheel" => desktop.input(Input::Wheel(n() != 0, n() as i16)),
            "key" => desktop.input(Input::Key(n() as u16, n() != 0)),
            "text" => desktop.input(Input::Text(rest.into(), false)),
            "copy" => desktop.set_clipboard(rest.into()),
            "resize" => desktop.resize(n() as u32, n() as u32, n() as u32),
            "reconnect" => desktop.reconnect(),
            "send" => {
                let mut files = Vec::new();
                for path in rest.split('|') {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    files.push((name.into(), std::fs::File::open(path)?));
                }
                println!("offered: {}", desktop.send_files(files));
            }
            "cancel" => desktop.stop_saving(),
            "line" => println!("line: {:?}", desktop.line()),
            "visible" => desktop.visible(n() != 0),
            "files" => println!("files: {:?}", desktop.remote_files()),
            "fetch" => {
                let (index, path) = rest.split_once(' ').unwrap_or_default();
                let out = std::fs::File::create(path)?;
                println!("fetching: {}", desktop.save_file(index.parse()?, out));
            }
            "sleep" => std::thread::sleep(Duration::from_millis(n() as u64)),
            // Raw RGB behind a PPM header, to compare with the server's screen.
            "save" => desktop.frame(|f| {
                let mut out = format!("P6 {} {} 255\n", f.width, f.height).into_bytes();
                out.extend(f.pixels.chunks_exact(4).flat_map(|p| &p[..3]));
                std::fs::write(rest, out).map(|()| println!("saved"))
            })?,
            "close" => break,
            _ => println!("unknown command"),
        }
    }
    desktop.close();
    let _ = events.join();
    Ok(())
}
