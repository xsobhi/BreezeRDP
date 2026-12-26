//! The meeting server for BreezeRDP Link: a computer and its paired devices
//! find each other here, and where no direct way exists their bytes go
//! through it. They are encrypted from end to end, this program cannot read
//! them. It listens on this machine only, for a web server with a certificate
//! in front, and serves only the computers its owner has added.
mod door;
mod front;
mod homes;
// Signing is for the other end.
#[allow(dead_code)]
#[path = "../../src/link/pass.rs"]
mod pass;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use homes::Homes;
use iroh_base::RelayUrl;
use std::{net::SocketAddr, path::PathBuf};
use tokio::net::TcpListener;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Where the list of computers is. Default: breezerdp-meet in ~/.config
    #[arg(long, env = "BREEZE_MEET_FOLDER")]
    folder: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve, on this machine only
    Run {
        /// The address the world sees, like https://meet.example/
        #[arg(long, env = "BREEZE_MEET_URL")]
        url: RelayUrl,
        #[arg(long, default_value = "127.0.0.1:3340")]
        listen: SocketAddr,
        /// The most that one connection may send, in Mbit/s
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=1000))]
        mbit: u32,
    },
    /// Allow one more computer, and print the line for `breezerdp link on` there
    Add {
        name: String,
        #[arg(long, env = "BREEZE_MEET_URL")]
        url: RelayUrl,
    },
    /// List the computers
    List,
    /// Do not serve a computer any more
    Remove { name: String },
}

fn folder() -> Result<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".config"));
    let config = config.or_else(home).context("Give a --folder")?;
    Ok(config.join("breezerdp-meet"))
}

fn main() -> Result<()> {
    let args = Args::parse();
    let homes = Homes(args.folder.map_or_else(folder, Ok)?.join("computers"));
    match args.command {
        Command::Run { url, listen, mbit } => tokio::runtime::Runtime::new()?.block_on(async {
            ensure!(
                listen.ip().is_loopback(),
                "This server has no certificate. It listens on this machine only, behind a web server."
            );
            homes.load()?;
            let listener = TcpListener::bind(listen).await?;
            println!("Serving {url} on {listen}");
            front::serve(homes, &url, listener, mbit).await
        }),
        Command::Add { name, url } => {
            ensure!(url.scheme() == "https", "The address starts with https://");
            let word = homes.add(&name)?;
            println!("For `breezerdp link on` on {name}. It is shown only now:\n\n{url}#{word}");
            Ok(())
        }
        Command::List => {
            homes.load()?.iter().for_each(|h| println!("{}", h.name));
            Ok(())
        }
        Command::Remove { name } => {
            homes.remove(&name)?;
            println!("Removed. What {name} has open now ends within a second.");
            Ok(())
        }
    }
}
