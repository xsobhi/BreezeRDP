//! The computers this device is paired with, and the way to them for the
//! viewer. In the viewer such a computer is called `<its key>.link`, so its
//! certificate and a saved password belong to that key, whatever its address.
use super::{
    array,
    dial::{self, Far, State},
    keys,
    pair::Link,
    pass::Pass,
    way::{self, No},
};
use anyhow::{Context, Result, bail, ensure};
use iroh_base::{PublicKey, SecretKey};
use std::{
    net::Ipv4Addr,
    path::Path,
    sync::{Mutex, PoisonError},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
};

const FILE: &str = "computers";
const END: &str = ".link";

/// How the line of this viewer is. One process has one window.
static NOW: Mutex<Option<watch::Receiver<State>>> = Mutex::new(None);

/// None: this viewer does not use Link.
pub fn state() -> Option<State> {
    let now = NOW.lock().unwrap_or_else(PoisonError::into_inner);
    now.as_ref().map(|now| *now.borrow())
}

/// What a computer is called in the viewer's lists.
fn host(home: &PublicKey) -> String {
    home.to_z32() + END
}

fn key_of(host: &str) -> Option<PublicKey> {
    PublicKey::from_z32(host.trim().to_ascii_lowercase().strip_suffix(END)?).ok()
}

pub fn is(host: &str) -> bool {
    key_of(host).is_some()
}

/// A paired computer and its name.
type Known = (Far, String);

fn line((far, name): &Known) -> String {
    let pass = data_encoding::BASE64URL_NOPAD.encode(&far.pass.bytes());
    let udp = if far.udp { "udp" } else { "tcp" };
    format!(
        "{}\t{}\t{udp}\t{pass}\t{name}\n",
        far.home.to_z32(),
        far.server
    )
}

fn parse(line: &str) -> Option<Known> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [home, server, udp, pass, name] = fields[..] else {
        return None;
    };
    let pass = data_encoding::BASE64URL_NOPAD
        .decode(pass.as_bytes())
        .ok()?;
    let far = Far {
        home: PublicKey::from_z32(home).ok()?,
        server: server.into(),
        udp: udp == "udp",
        pass: Pass::read(&array(&pass).ok()?),
    };
    Some((far, name.into()))
}

fn load(folder: &Path) -> Result<Vec<Known>> {
    let bytes = keys::read(&folder.join(FILE))?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(parse)
        .collect())
}

/// None in place of a computer: forget it.
fn store(folder: &Path, home: &PublicKey, known: Option<&Known>) -> Result<()> {
    let _lock = keys::lock(folder)?;
    let mut all = load(folder)?;
    all.retain(|k| k.0.home != *home);
    all.extend(known.cloned());
    let text: String = all.iter().map(line).collect();
    keys::write(&folder.join(FILE), text.as_bytes(), false)
}

pub fn forget(host: &str) -> Result<()> {
    match key_of(host) {
        Some(home) => store(&super::folder()?, &home, None),
        None => Ok(()),
    }
}

/// The name for people. Any other computer keeps the one it has.
pub fn called(host: &str) -> String {
    let find = || {
        let home = key_of(host)?;
        let all = load(&super::folder().ok()?).ok()?;
        Some(all.into_iter().find(|k| k.0.home == home)?.1)
    };
    find().unwrap_or_else(|| host.into())
}

fn device(folder: &Path) -> Result<SecretKey> {
    keys::key(&folder.join("device.key"))
}

/// Pairs this device with the computer in the link. Returns what the viewer
/// calls it, and its name for people.
pub async fn add(link: Link) -> Result<(String, String)> {
    let folder = super::folder()?;
    let (pass, name) = way::pair(&link, &device(&folder)?, &super::computer_name()).await?;
    let far = Far {
        home: link.home,
        server: link.server,
        udp: link.udp,
        pass,
    };
    store(&folder, &link.home, Some(&(far, name.clone())))?;
    Ok((host(&link.home), name))
}

/// A connection to a paired computer. It looks like any other to the viewer
/// and stays when the network changes. Returns when the far computer answers.
pub async fn open(host: &str) -> Result<TcpStream> {
    let folder = super::folder()?;
    let home = key_of(host).context("Not a paired computer")?;
    let known = load(&folder)?.into_iter().find(|k| k.0.home == home);
    let (far, name) =
        known.context("This device is not paired with that computer. Open its link first.")?;
    let device = device(&folder)?;
    let (ours, inner) = private_pair().await?;
    let (tell, mut now) = watch::channel(State::Opening);
    *NOW.lock().unwrap_or_else(PoisonError::into_inner) = Some(now.clone());
    let mut line = tokio::spawn(async move {
        let (from, to) = inner.into_split();
        let renew = |pass| {
            let fresh = Far {
                pass,
                ..far.clone()
            };
            if let Err(e) = store(&folder, &home, Some(&(fresh, name.clone()))) {
                eprintln!("{e:#}");
            }
        };
        let end = dial::run(far.clone(), &device, from, to, &tell, renew).await;
        if let Err(e) = &end {
            eprintln!("{e:#}");
        }
        end
    });
    tokio::select! {
        Ok(_) = now.wait_for(|s| *s != State::Opening) => Ok(ours),
        end = &mut line => {
            end??;
            bail!("The connection ended before it began.")
        }
    }
}

/// Not only out of reach: another try would end the same way.
pub fn refused(e: &anyhow::Error) -> bool {
    e.downcast_ref::<No>().is_some_and(|no| no.0 != dial::BUSY)
}

/// Two ends of one connection inside this process. Another program could be
/// quicker to connect to the port, so the address has to be ours.
async fn private_pair() -> Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let ours = TcpStream::connect(listener.local_addr()?).await?;
    let (inner, from) = listener.accept().await?;
    ensure!(
        from == ours.local_addr()?,
        "Another program took the connection. Try again."
    );
    ours.set_nodelay(true)?;
    inner.set_nodelay(true)?;
    Ok((ours, inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::scratch;

    #[test]
    fn computers_come_back_and_names_are_told_apart() {
        let folder = scratch();
        let far = |n: u8| {
            let key = SecretKey::from_bytes(&[n; 32]);
            let pass = Pass::sign(&key, None, n.into());
            Far {
                home: key.public(),
                server: "https://meet.example/".into(),
                udp: n == 1,
                pass,
            }
        };
        let known = |n: u8| (far(n), format!("Computer {n}"));
        for n in [1, 2] {
            store(&folder, &far(n).home, Some(&known(n))).unwrap();
        }
        let mut fresh = known(1);
        fresh.0.pass = far(9).pass;
        store(&folder, &fresh.0.home, Some(&fresh)).unwrap();
        assert_eq!(load(&folder).unwrap(), [known(2), fresh.clone()]);
        store(&folder, &far(2).home, None).unwrap();
        assert_eq!(load(&folder).unwrap(), [fresh]);
        std::fs::remove_dir_all(folder).unwrap();

        let name = host(&far(1).home);
        assert_eq!(key_of(&name.to_uppercase()), Some(far(1).home));
        // It has to pass as a name wherever the viewer needs one.
        assert!(tokio_rustls::rustls::pki_types::ServerName::try_from(name).is_ok());
        for other in ["", ".link", "home.link", "192.168.1.5", "example.com"] {
            assert!(!is(other), "{other}");
        }
    }

    #[tokio::test]
    async fn a_private_pair_is_one_connection() {
        let (a, b) = private_pair().await.unwrap();
        assert_eq!(a.local_addr().unwrap(), b.peer_addr().unwrap());
    }
}
