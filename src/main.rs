mod auth;
mod capture;
mod client;
mod clipboard;
mod damage;
mod delta;
mod desktop;
mod diagnostics;
// The viewer on Windows needs only the names. The rest is for other systems.
#[allow(dead_code)]
mod files;
mod flow;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod fullscreen;
#[cfg(test)]
mod gfx_tests;
mod host;
// The viewer on Windows gets scancodes from the system instead of `scan`.
#[cfg_attr(windows, allow(dead_code))]
mod input;
mod late;
mod layout;
mod meter;
#[cfg_attr(not(windows), allow(dead_code))]
mod monitors;
#[cfg(any(windows, test))]
mod native;
mod paint;
#[cfg_attr(not(windows), allow(dead_code))]
mod pictures;
mod scene;
mod silence;
mod sound;
#[cfg(windows)]
mod surface;
#[cfg(test)]
mod tests;
mod transfer;
#[cfg(test)]
mod transfer_tests;
mod trust;
mod udp;
#[cfg_attr(not(windows), allow(dead_code))]
mod update;
mod vault;
mod viewer;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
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
    Gui,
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
    },
    /// Open a desktop viewer. Asks once about a certificate the system does not trust
    Connect {
        /// DNS name or IP address
        host: String,
        /// Keep the negotiated pixel size when resizing the viewer window
        #[arg(long)]
        fixed_size: bool,
        /// Retry a dropped connection to the same computer up to three times
        #[arg(long)]
        reconnect: bool,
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
        /// Use all monitors in full screen, each as a monitor of the other computer
        #[cfg(windows)]
        #[arg(long, conflicts_with = "fixed_size")]
        all_monitors: bool,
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
    /// Check local display capture once without saving or transmitting pixels
    Check {
        /// Send one desktop over an authenticated loopback connection and verify decoding
        #[arg(long)]
        roundtrip: bool,
    },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, ValueEnum, Default)]
enum Profile {
    Slow,
    #[default]
    Balanced,
    Native,
}
impl Profile {
    fn width(self) -> u32 {
        match self {
            Self::Slow => 1024,
            Self::Balanced => 1600,
            Self::Native => 4096,
        }
    }
    fn fps(self) -> u32 {
        match self {
            Self::Slow => 12,
            Self::Balanced => 25,
            Self::Native => 45,
        }
    }
}

fn main() -> Result<()> {
    let command = Args::parse().command.unwrap_or(Command::Gui);
    if matches!(command, Command::Gui) {
        return desktop::run();
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    match command {
        Command::Gui => unreachable!(),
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
        } => {
            ensure!(
                host::local_address(bind.ip()),
                "Use a specific loopback, LAN or VPN interface. Public and wildcard listeners are disabled."
            );
            let password = rpassword::prompt_password(
                "Set a temporary sharing password (12+ characters, separate from your OS password): ",
            )?;
            ensure!(
                password.chars().count() >= 12,
                "Sharing password must be at least 12 characters"
            );
            rt.block_on(Box::pin(host::serve(
                bind,
                profile,
                password,
                control,
                max_kbps,
                host::Control::default(),
            )))
        }
        Command::Connect {
            host,
            fixed_size,
            reconnect,
            no_clipboard,
            no_sound,
            udp,
            data_saver,
            #[cfg(windows)]
            keep_pictures,
            #[cfg(windows)]
            all_monitors,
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
                saver: data_saver,
            };
            #[cfg(not(windows))]
            let all_monitors = false;
            let open = viewer::open(options, fixed_size, all_monitors, reconnect);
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
