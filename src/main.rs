#[cfg(target_os = "linux")]
mod account;
mod auth;
mod capture;
mod client;
#[cfg(target_os = "linux")]
mod clip;
mod clipboard;
#[cfg(target_os = "linux")]
mod code;
#[cfg(any(windows, test))]
mod cursor;
mod damage;
mod delta;
mod desktop;
mod diagnostics;
#[cfg(target_os = "linux")]
mod displays;
#[cfg(target_os = "linux")]
mod door;
// The viewer on Windows needs only the names. The rest is for other systems.
#[allow(dead_code)]
mod files;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod film;
mod flow;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod fullscreen;
mod gfx;
#[cfg(test)]
mod gfx_tests;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod guests;
mod host;
#[cfg(target_os = "linux")]
mod host_sound;
// The viewer on Windows gets scancodes from the system instead of `scan`.
#[cfg(test)]
mod adpcm;
#[cfg_attr(windows, allow(dead_code))]
mod input;
mod late;
mod layout;
mod link;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(test)]
mod mediacodec;
mod meter;
#[cfg_attr(not(windows), allow(dead_code))]
mod monitors;
#[cfg(any(windows, test))]
mod native;
#[cfg(target_os = "linux")]
mod notice;
mod pacing;
#[cfg(target_os = "linux")]
mod page;
mod paint;
#[cfg(target_os = "linux")]
mod pasted;
#[allow(dead_code)]
mod phone;
#[cfg_attr(not(windows), allow(dead_code))]
mod pictures;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pointers;
mod profile;
mod scene;
#[cfg(target_os = "linux")]
mod seat;
#[cfg(target_os = "linux")]
mod session;
#[cfg(windows)]
mod shell;
mod silence;
mod sound;
#[cfg(test)]
mod speaker;
#[cfg(windows)]
mod surface;
// The library's session API, here for its tests.
#[cfg(test)]
#[allow(dead_code)]
mod phone_session;
#[cfg(test)]
mod tests;
mod tiles;
mod transfer;
#[cfg(test)]
mod transfer_tests;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod tries;
mod trust;
mod udp;
#[cfg_attr(not(windows), allow(dead_code))]
mod update;
mod vault;
mod viewer;
#[cfg(target_os = "linux")]
mod x11;
mod zgfx;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use profile::Profile;
use std::{net::SocketAddr, sync::atomic::Ordering::Relaxed};

#[derive(Parser)]
#[command(version, about = "Share your desktop or connect to an RDP host")]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the desktop connection and sharing window
    Gui {
        /// A pairing link. The window asks before it is used
        link: Option<String>,
    },
    /// Open Microsoft's built-in Remote Desktop Connection on Windows
    #[cfg(windows)]
    Mstsc(native::WindowsClient),
    /// Share the primary display of this signed-in session until Ctrl+C
    Host {
        /// Listen on loopback or a specific private LAN/VPN address
        #[arg(long, default_value = "127.0.0.1:3390")]
        bind: SocketAddr,
        /// Allow the authenticated viewer to operate this desktop
        #[arg(long)]
        control: bool,
        /// Cap the screen update target on a constrained uplink, in kbit/s
        #[arg(long, value_parser = clap::value_parser!(u32).range(128..=50000))]
        max_kbps: Option<u32>,
        /// Select the resolution and maximum frame rate
        #[arg(long, value_enum, default_value_t)]
        profile: Profile,
        /// Sign in with the name and password of the Mac user who runs this
        #[cfg(target_os = "macos")]
        #[arg(long)]
        system_password: bool,
        /// Let Remote Desktop ask for the password before it connects (NLA). Keeps a
        /// hash of the password in the keychain from the first sign-in on
        #[cfg(target_os = "macos")]
        #[arg(long, requires = "system_password")]
        nla: bool,
        /// Offer UDP on the same port as well. The picture and typing gain on a line
        /// that loses packets
        #[cfg(target_os = "macos")]
        #[arg(long)]
        udp: bool,
        /// Ask the router over UPnP to lead here from this port of its own, such as
        /// 53390. Who may come in that way is in allowed.txt
        #[cfg(target_os = "macos")]
        #[arg(long, value_name = "PORT", requires = "system_password",
              value_parser = clap::value_parser!(u16).range(1024..))]
        open_port: Option<u16>,
        /// Share a sharp screen of its own where everything is larger by this many
        /// percent. For a Mac without a monitor
        #[cfg(target_os = "macos")]
        #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u16).range(100..=300))]
        scale: Option<u16>,
    },
    /// Holds the screen of its own. BreezeRDP starts this itself
    #[cfg(target_os = "macos")]
    #[command(hide = true)]
    Screen {
        #[arg(long, value_parser = clap::value_parser!(u16).range(100..=300))]
        scale: Option<u16>,
    },
    /// A desktop of its own on this computer that stays when you disconnect
    #[cfg(target_os = "linux")]
    #[command(subcommand)]
    Session(session::Action),
    /// Open a desktop viewer. Asks once about a certificate the system does not trust
    Connect {
        /// DNS name or IP address
        host: String,
        #[command(flatten)]
        view: viewer::View,
        /// Keep the clipboards of the two computers apart
        #[arg(long)]
        no_clipboard: bool,
        /// Leave the sound of the other computer off
        #[arg(long)]
        no_sound: bool,
        /// Let the picture come over UDP where the server offers it. Can stop within
        /// seconds with Windows 11
        // Off until the cause is known.
        #[arg(long)]
        udp: bool,
        /// At most 10 pictures a second, and no wallpaper or animations. Add --no-sound
        /// to save more
        #[arg(long)]
        data_saver: bool,
        /// Keep pictures of the desktop on this computer, encrypted, for a faster next start
        #[cfg(windows)]
        #[arg(long)]
        keep_pictures: bool,
        #[arg(long, hide = true)]
        password_stdin: bool,
        /// Default 3389, or 3390 together with --pin (a shared BreezeRDP desktop)
        #[arg(long)]
        port: Option<u16>,
        /// Account on that computer. With --pin the default is breeze
        #[arg(short, long, required_unless_present = "pin")]
        user: Option<String>,
        #[arg(long)]
        domain: Option<String>,
        /// Exact SHA-256 certificate fingerprint shown by the host
        #[arg(long, value_parser = auth::parse_pin)]
        pin: Option<[u8; 32]>,
        #[arg(long, value_enum, default_value_t)]
        profile: Profile,
    },
    /// Reach this computer from paired devices without open ports
    #[command(subcommand)]
    Link(link::command::Command),
    /// Check local display capture once without saving or transmitting pixels
    Check {
        /// Send one desktop over an authenticated loopback connection and verify decoding
        #[arg(long)]
        roundtrip: bool,
    },
}

fn main() -> Result<()> {
    let command = Args::parse().command.unwrap_or(Command::Gui { link: None });
    #[cfg(windows)]
    shell::identify();
    if let Command::Gui { link } = command {
        return desktop::run(link);
    }
    #[cfg(target_os = "linux")]
    if let Command::Session(action) = command {
        return session::run(action);
    }

    #[cfg(target_os = "macos")]
    if let Command::Screen { scale } = command {
        return scale.map_or_else(mac::screen::pick, mac::screen::hold);
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    match command {
        #[cfg(target_os = "macos")]
        Command::Screen { .. } => unreachable!(),
        Command::Gui { .. } => unreachable!(),
        #[cfg(target_os = "linux")]
        Command::Session(_) => unreachable!(),
        Command::Link(command) => link::command::run(command),
        #[cfg(windows)]
        Command::Mstsc(client) => client.launch(),
        Command::Check { roundtrip: false } => {
            let h264 = client::tested_h264().map_or("not on this computer", |_| "yes");
            println!("H.264 for viewing: {h264}");
            capture::check()
        }
        Command::Check { roundtrip: true } => rt.block_on(Box::pin(diagnostics::roundtrip())),
        Command::Host {
            bind,
            max_kbps,
            control,
            profile,
            #[cfg(target_os = "macos")]
            system_password,
            #[cfg(target_os = "macos")]
            nla,
            #[cfg(target_os = "macos")]
            udp,
            #[cfg(target_os = "macos")]
            open_port,
            #[cfg(target_os = "macos")]
            scale,
        } => {
            ensure!(
                host::local_address(bind.ip()),
                "Use a specific loopback, LAN or VPN interface. Public and wildcard listeners are disabled."
            );
            let ask = || -> Result<host::SignIn> {
                let password = rpassword::prompt_password(
                    "Set a temporary sharing password (12+ characters, separate from your OS password): ",
                )?;
                ensure!(
                    password.chars().count() >= 12,
                    "Sharing password must be at least 12 characters"
                );
                Ok(password.into())
            };
            #[cfg(target_os = "macos")]
            let sign_in = if system_password {
                host::SignIn::account(nla)?
            } else {
                ask()?
            };
            #[cfg(not(target_os = "macos"))]
            let sign_in = ask()?;
            let offer = host::Offer {
                profile,
                control,
                max_kbps,
                #[cfg(target_os = "macos")]
                outside: open_port,
                #[cfg(target_os = "macos")]
                scale,
                #[cfg(target_os = "macos")]
                udp,
            };
            let lifecycle = host::Control::default();
            #[cfg(target_os = "macos")]
            let guard = match &sign_in {
                host::SignIn::Account(guard) => Some(guard.clone()),
                host::SignIn::Password(_) => None,
            };
            let end = rt.block_on(Box::pin(host::serve(bind, sign_in, offer, lifecycle)));
            #[cfg(target_os = "macos")]
            if let Some(guard) = guard
                && end.is_ok()
                && host::AGAIN.load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(
                    anyhow::Error::new(guard.restart()).context("The update does not start")
                );
            }
            end
        }
        Command::Connect {
            host,
            view,
            no_clipboard,
            no_sound,
            udp,
            data_saver,
            #[cfg(windows)]
            keep_pictures,
            password_stdin,
            port,
            user,
            domain,
            pin,
            profile,
        } => {
            let port = port.unwrap_or(if pin.is_some() { 3390 } else { 3389 });
            let user = user.unwrap_or_else(|| "breeze".into());
            let password = if password_stdin {
                use std::io::{IsTerminal, Read};
                ensure!(
                    !std::io::stdin().is_terminal(),
                    "A private pipe is required"
                );
                let mut value = String::new();
                std::io::stdin().take(4097).read_to_string(&mut value)?;
                ensure!(value.len() <= 4096, "Password too long");
                value
            } else {
                if pin.is_none() {
                    let seen = rt.block_on(client::probe(&host, port))?;
                    let mut store = trust::Store::open()?;
                    if let Some(question) = store.question(&trust::address(&host, port), &seen) {
                        ensure!(
                            trust::ask_in_terminal(&question)?,
                            "Not trusted. Nothing was sent."
                        );
                        store.accept(&question)?;
                    }
                }
                rpassword::prompt_password("RDP password: ")?
            };
            ensure!(!password.is_empty(), "Empty password");
            let options = client::Options {
                host,
                port,
                user,
                domain,
                pin,
                profile,
                size: None,
                password,
                udp,
                clipboard: !no_clipboard,
                sound: !no_sound,
                #[cfg(windows)]
                pictures: keep_pictures,
                #[cfg(not(windows))]
                pictures: false,
                pictures_in: None,
                saver: data_saver,
            };
            let open = viewer::open(options, view);
            rt.spawn(meter::tell());
            let result = rt.block_on(Box::pin(open));
            eprintln!("{}", meter::words(meter::USED.load(Relaxed)));
            result
        }
    }
}

#[test]
fn udp_only_when_asked_for() {
    let udp = |more: &[&str]| {
        let args = ["breezerdp", "connect", "pc", "--user", "alex"];
        let command = Args::parse_from(args.iter().chain(more)).command;
        matches!(command, Some(Command::Connect { udp: true, .. }))
    };
    assert!(!udp(&[]) && udp(&["--udp"]));
}
