//! `breezerdp link ...`: the far computer's settings, for a person.
use super::{
    computer_name, far_folder, gate, keys, known, list, now,
    pair::{self, Link},
    pass::Pass,
    settings::{Settings, load, save, server_line},
    target::Target,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use std::{
    fs,
    io::IsTerminal,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

/// Locked by the program that serves.
const RUNNING: &str = "running";

#[derive(Subcommand)]
pub enum Command {
    /// Let paired devices reach the remote desktop of this computer
    On {
        /// The port of the remote desktop on this computer
        #[arg(long, conflicts_with = "host")]
        port: Option<u16>,
        /// Use BreezeRDP's own host for Linux, started with --link
        #[arg(long)]
        host: bool,
        /// The name devices see. Default: the name of this computer
        #[arg(long)]
        name: Option<String>,
        /// Ask again for the line from the meeting server
        #[arg(long)]
        new_server: bool,
    },
    /// Show a link and a QR code that pair one device, good for ten minutes
    Show,
    /// List the paired devices
    Devices,
    /// End the access of a device at once
    Remove {
        /// The name in the list
        #[arg(required = true)]
        name: Vec<String>,
    },
    /// Pair this device with a computer: asks for the link that `show` printed there
    Add,
    /// Let nobody in any more. The devices stay paired
    Off,
    /// Serve in this window until it is closed. `on` does this by itself on Linux
    Run,
    #[cfg(windows)]
    #[command(hide = true)]
    Install { sid: String },
    #[cfg(windows)]
    #[command(hide = true)]
    Uninstall,
    #[cfg(windows)]
    #[command(hide = true)]
    Service,
    #[cfg(feature = "lab")]
    Lab { link: String, listen: String },
}

fn ask_server() -> Result<(String, String, bool)> {
    let what = "Paste the line from your meeting server (it is not shown): ";
    let line = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(what)?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line
    };
    server_line(&line)
        .context("That is not the line from a meeting server. It looks like https://name/#word")
}

pub fn running(folder: &Path) -> bool {
    fs::File::open(folder.join(RUNNING))
        .is_ok_and(|f| matches!(f.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

pub fn run(command: Command) -> Result<()> {
    let folder = far_folder()?;
    match command {
        Command::On {
            port,
            host,
            name,
            new_server,
        } => {
            let old = if new_server {
                None
            } else {
                load(&folder)?.map(|s| s.0)
            };
            let (server, word, udp) = match &old {
                Some(s) => (s.server.clone(), s.word.clone(), s.udp),
                None => ask_server()?,
            };
            let to = match port {
                _ if host => Target::Host,
                Some(port) => Target::Port(port),
                None => old.as_ref().map_or(Target::Port(3389), |s| s.to.clone()),
            };
            let name = name.or(old.map(|s| s.name)).unwrap_or_else(computer_name);
            let settings = Settings {
                server,
                udp,
                word,
                to,
                name: list::clean(&name),
            };
            settings.to.check()?;
            super::start::prepare()?;
            save(&folder, &settings, true)?;
            super::start::on(&folder)
        }
        Command::Off => {
            pair::close(&folder)?;
            if let Some((settings, _)) = load(&folder)? {
                save(&folder, &settings, false)?;
            }
            super::start::off()?;
            println!("Off. Nobody can reach this computer through Link.");
            Ok(())
        }
        Command::Show => show(&folder),
        Command::Devices => {
            let list = list::load(&folder)?;
            for d in &list {
                let days = now().saturating_sub(d.since) / 86_400;
                println!(
                    "{:42} paired {}",
                    d.name,
                    match days {
                        0 => "today".into(),
                        1 => "yesterday".into(),
                        n => format!("{n} days ago"),
                    }
                );
            }
            if list.is_empty() {
                println!("No devices. Pair one with: breezerdp link show");
            }
            Ok(())
        }
        Command::Remove { name } => {
            let name = name.join(" ");
            ensure!(
                list::remove(&folder, &name)?,
                "There is no device called {name}. See: breezerdp link devices"
            );
            println!("Removed. {name} cannot reach this computer any more.");
            Ok(())
        }
        Command::Add => {
            println!("Paste the link from the other computer: ");
            let mut text = String::new();
            std::io::stdin().read_line(&mut text)?;
            let rt = tokio::runtime::Runtime::new()?;
            let (host, name) = rt.block_on(known::add(Link::read(&text)?))?;
            println!("Added {name}. Connect with: breezerdp connect {host} --user NAME");
            Ok(())
        }
        Command::Run => serve(&folder),
        #[cfg(windows)]
        Command::Install { sid } => super::service::install(&sid),
        #[cfg(windows)]
        Command::Uninstall => super::service::uninstall(),
        #[cfg(windows)]
        Command::Service => super::service::serve(),
        #[cfg(feature = "lab")]
        Command::Lab { link, listen } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(super::lab::run(&link, &listen))
        }
    }
}

/// For a service, which stays also while Link is off.
#[cfg(windows)]
pub fn keep_serving(folder: &Path) -> Result<()> {
    loop {
        if matches!(load(folder)?, Some((_, true))) {
            serve(folder)?;
        } else {
            sleep(Duration::from_secs(1));
        }
    }
}

fn serve(folder: &Path) -> Result<()> {
    let settings = match load(folder)? {
        Some((settings, true)) => settings,
        _ => bail!("Link is off. Turn it on with: breezerdp link on"),
    };
    let lock = fs::File::create(folder.join(RUNNING))?;
    ensure!(lock.try_lock().is_ok(), "Link is running already.");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let changed = async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            // `off`, or `on` with something new.
            if !matches!(load(folder), Ok(Some((now, true))) if now == settings) {
                return;
            }
        }
    };
    println!("Link is on. Paired devices reach this computer.");
    rt.block_on(async {
        tokio::select! {
            end = gate::run(folder.to_owned(), settings.clone()) => end,
            () = changed => { println!("The settings have changed."); Ok(()) }
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    })
}

fn show(folder: &Path) -> Result<()> {
    let Some((settings, true)) = load(folder)? else {
        bail!("Link is off. Turn it on with: breezerdp link on");
    };
    ensure!(
        running(folder),
        "Link is on, but not running. Start it with: breezerdp link run"
    );
    let home = keys::key(&folder.join("computer.key"))?;
    let before = list::load(folder)?;
    let link = Link {
        home: home.public(),
        secret: pair::offer(folder)?,
        pass: Pass::sign(&home, None, now()),
        server: settings.server,
        udp: settings.udp,
        name: settings.name,
    };
    let text = link.text();
    if std::io::stdout().is_terminal() {
        for line in picture(&text)?.lines() {
            println!("\x1b[30;107m{line}\x1b[0m");
        }
    }
    println!("\n{text}\n\nScan the code or open this link in BreezeRDP on the other device.");
    println!("It pairs one device and is good for ten minutes. Give it to nobody else.");
    let begin = Instant::now();
    while pair::open(folder) && begin.elapsed() < Duration::from_secs(600) {
        sleep(Duration::from_millis(300));
    }
    // The device is written down just after the link was used.
    sleep(Duration::from_millis(500));
    let new = list::load(folder)?
        .into_iter()
        .find(|d| !before.contains(d));
    match new {
        Some(device) => println!(
            "Paired: {}. If that was not you, run: breezerdp link remove {}",
            device.name, device.name
        ),
        None => println!("The link is no longer good. No device was paired."),
    }
    Ok(())
}

fn picture(text: &str) -> Result<String> {
    use qrcode::{EcLevel, QrCode, render::unicode::Dense1x2};
    let code = QrCode::with_error_correction_level(text, EcLevel::L)?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Dark)
        .light_color(Dense1x2::Light)
        .build())
}
