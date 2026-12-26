//! The viewer's steps on the way to the far computer, for a session and for
//! pairing. Every connection has a key of its own.
use super::{
    ALPN,
    dial::{Far, State},
    hello::{Kind, STRANGER, WRONG, hello},
    net::{self, AGAIN, Net},
    pair::Link,
    pass::{PASS, Pass, Token, prove},
};
use anyhow::{Context, Result, bail, ensure};
use iroh::{
    Endpoint,
    endpoint::{Connection, ConnectionError, RecvStream, SendStream},
};
use iroh_base::{PublicKey, SecretKey};
use std::time::Duration;
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

/// How long somebody waits in front of an empty window.
pub const FIRST: Duration = Duration::from_secs(20);

/// The other end refuses, so it makes no sense to go on.
#[derive(Debug)]
pub struct No(pub &'static str);
impl std::fmt::Display for No {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for No {}

/// Tells which way the bytes go. Returns when a direct way was in use and is
/// not any more: what was under way comes back faster over a new connection.
pub async fn look(c: &Connection, tell: &watch::Sender<State>) {
    let mut had = false;
    loop {
        match net::direct(c) {
            Some(false) if had => return,
            Some(direct) => {
                had = direct;
                let now = if direct { State::Direct } else { State::Server };
                tell.send_if_modified(|s| std::mem::replace(s, now) != now);
            }
            None => {}
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// An endpoint with a key of its own, and that key.
pub async fn meet(
    net: &Net,
    far: &Far,
    device: &SecretKey,
    left: Duration,
) -> Result<(Endpoint, PublicKey)> {
    let who = || {
        let key = SecretKey::generate();
        let proof = prove(device, &key.public(), &far.home);
        let token = Token::Device {
            home: far.home,
            device: device.public(),
            pass: far.pass,
            proof,
        };
        (key, token)
    };
    let e = timeout(left, net.meet(|| AGAIN, who)).await;
    let e = e.context("The meeting server does not answer. Is this computer online?")?;
    let key = e.id();
    Ok((e, key))
}

pub async fn connect(
    e: &Endpoint,
    net: &Net,
    home: PublicKey,
    patience: Duration,
) -> Result<Connection> {
    let connecting = net::race(
        || AGAIN / 2,
        || {
            let (e, to) = (e.clone(), net.address(home));
            async move { Ok(e.connect(to, ALPN).await?) }
        },
    );
    let c = timeout(patience, connecting)
        .await
        .context("The other computer does not answer. Is it on, and is Link on there?")?;
    ensure!(c.remote_id() == home, "Somebody else answered");
    Ok(c)
}

/// Says something and waits for `N` bytes.
pub async fn ask<const N: usize>(
    c: &Connection,
    what: &[u8],
) -> Result<(SendStream, RecvStream, [u8; N])> {
    let (mut tx, mut rx) = c.open_bi().await?;
    let mut answer = [0; N];
    let said = async {
        tx.write_all(what).await?;
        rx.read_exact(&mut answer).await?;
        anyhow::Ok(())
    };
    if let Err(e) = said.await {
        refused(c)?;
        return Err(e);
    }
    Ok((tx, rx, answer))
}

/// An error if the far computer closed the connection on purpose.
pub fn refused(c: &Connection) -> Result<()> {
    let Some(ConnectionError::ApplicationClosed(close)) = c.close_reason() else {
        return Ok(());
    };
    match u32::try_from(close.error_code.into_inner()) {
        Ok(STRANGER) => bail!(No(
            "This device is not paired with the other computer any more."
        )),
        Ok(WRONG) => bail!(No(
            "This link was used already or is too old. Make a new one on the other computer."
        )),
        _ => Ok(()),
    }
}

/// Makes this device known to the computer in the link. Returns the pass and
/// the computer's name.
pub async fn pair(link: &Link, device: &SecretKey, name: &str) -> Result<(Pass, String)> {
    let net = Net::new(&link.server, link.udp)?;
    let who = || {
        (
            SecretKey::generate(),
            Token::Guest {
                home: link.home,
                pass: link.pass,
            },
        )
    };
    let e = timeout(FIRST, net.meet(|| AGAIN, who)).await;
    let e = e.context("The meeting server does not answer. Is this computer online, and is the link less than ten minutes old?")?;
    let done = async {
        let c = connect(&e, &net, link.home, FIRST).await?;
        let name = super::list::clean(name);
        let mut more = link.secret.to_vec();
        more.push(name.len() as u8);
        more.extend(name.as_bytes());
        let hello = hello(Kind::Pair, device, &e.id(), &link.home, &more);
        let (_, mut rx, pass) = timeout(FIRST, ask::<PASS>(&c, &hello)).await??;
        let name = rx.read_to_end(256).await?;
        // The other end closes when it knows that this arrived.
        c.close(0u32.into(), b"");
        Ok((
            Pass::read(&pass),
            super::list::clean(&String::from_utf8_lossy(&name)),
        ))
    };
    let done = done.await;
    net::close(e);
    done
}
