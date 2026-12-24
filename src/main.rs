mod auth;
mod capture;
mod client;
mod delta;
mod diagnostics;
mod host;
mod input;
#[cfg(test)]
mod tests;
mod viewer;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use std::net::SocketAddr;

#[derive(Parser)]
#[command(version, about = "Share your desktop or connect to an RDP host")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Share the primary display of this signed-in session until Ctrl+C
    Host {
        /// Listen on loopback or a specific private LAN/VPN address
        #[arg(long, default_value = "127.0.0.1:3390")]
        bind: SocketAddr,
        /// Allow the authenticated viewer to operate this desktop
        #[arg(long)]
        control: bool,
        /// Select the resolution and maximum frame rate
        #[arg(long, value_enum, default_value_t)]
        profile: Profile,
    },
    /// Open a desktop viewer. Uses OS trust unless you specify a certificate pin
    Connect {
        /// DNS name or IP address
        host: String,
        #[arg(long, default_value_t = 3390)]
        port: u16,
        #[arg(short, long, default_value = "breeze")]
        user: String,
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

#[derive(Debug, Copy, Clone, ValueEnum, Default)]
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
    let args = Args::parse();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    match args.command {
        Command::Check { roundtrip: false } => capture::check(),
        Command::Check { roundtrip: true } => rt.block_on(Box::pin(diagnostics::roundtrip())),
        Command::Host {
            bind,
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
            rt.block_on(Box::pin(host::serve(bind, profile, password, control)))
        }
        Command::Connect {
            host,
            port,
            user,
            domain,
            pin,
            profile,
        } => {
            let password = rpassword::prompt_password("RDP password: ")?;
            ensure!(!password.is_empty(), "Empty password");
            let options = client::Options {
                host,
                port,
                user,
                domain,
                pin,
                profile,
                password,
            };
            let session = rt.block_on(Box::pin(client::connect(options)))?;
            rt.block_on(Box::pin(viewer::show(session)))
        }
    }
}
