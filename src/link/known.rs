//! The computers this device is paired with, and the way to them for the
//! viewer. In the viewer such a computer is called `<its key>.link`, so its
//! certificate and a saved password belong to that key, whatever its address.
use super::{
    array,
    dial::{self, Far, State},
    keys,
    pair::Link,
    pass::Pass,
    way,
};
use anyhow::{Context, Result, ensure};
use iroh_base::{PublicKey, SecretKey};
use std::{net::Ipv4Addr, path::Path, sync::LazyLock};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
};

const FILE: &str = "computers";
const END: &str = ".link";

/// How the line of this viewer is. One process has one window.
static NOW: LazyLock<watch::Sender<State>> = LazyLock::new(|| watch::Sender::new(State::Opening));

pub fn state() -> State {
    *NOW.borrow()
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

fn line(far: &Far) -> String {
    let pass = data_encoding::BASE64URL_NOPAD.encode(&far.pass.bytes());
    let udp = if far.udp { "udp" } else { "tcp" };
    format!("{}\t{}\t{udp}\t{pass}\n", far.home.to_z32(), far.server)
}

fn parse(line: &str) -> Option<Far> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [home, server, udp, pass] = fields[..] else {
        return None;
    };
    let pass = data_encoding::BASE64URL_NOPAD
        .decode(pass.as_bytes())
        .ok()?;
    Some(Far {
        home: PublicKey::from_z32(home).ok()?,
        server: server.into(),
        udp: udp == "udp",
        pass: Pass::read(&array(&pass).ok()?),
    })
}

fn load(folder: &Path) -> Result<Vec<Far>> {
    let bytes = keys::read(&folder.join(FILE))?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(parse)
        .collect())
}

/// None in place of a computer: forget it.
fn store(folder: &Path, home: &PublicKey, far: Option<&Far>) -> Result<()> {
    let _lock = keys::lock(folder)?;
    let mut all = load(folder)?;
    all.retain(|f| f.home != *home);
    all.extend(far.cloned());
    let text: String = all.iter().map(line).collect();
    keys::write(&folder.join(FILE), text.as_bytes(), false)
}

pub fn forget(host: &str) -> Result<()> {
    match key_of(host) {
        Some(home) => store(&super::folder()?, &home, None),
        None => Ok(()),
    }
}

fn device(folder: &Path) -> Result<SecretKey> {
    keys::key(&folder.join("device.key"))
}

/// Pairs this device with the computer in the link. Returns what the viewer
/// calls it, and its name for people.
pub async fn add(text: &str, own_name: &str) -> Result<(String, String)> {
    let (link, folder) = (Link::read(text)?, super::folder()?);
    let (pass, name) = way::pair(&link, &device(&folder)?, own_name).await?;
    let far = Far {
        home: link.home,
        server: link.server,
        udp: link.udp,
        pass,
    };
    store(&folder, &link.home, Some(&far))?;
    Ok((host(&link.home), name))
}

/// A connection to a paired computer. It looks like any other to the viewer
/// and stays when the network changes.
pub async fn open(host: &str) -> Result<TcpStream> {
    let folder = super::folder()?;
    let home = key_of(host).context("Not a paired computer")?;
    let far = load(&folder)?.into_iter().find(|f| f.home == home);
    let far = far.context("This device is not paired with that computer. Open its link first.")?;
    let device = device(&folder)?;
    let (ours, inner) = private_pair().await?;
    NOW.send_replace(State::Opening);
    tokio::spawn(async move {
        let (from, to) = inner.into_split();
        let renew = |pass| {
            let fresh = Far {
                pass,
                ..far.clone()
            };
            if let Err(e) = store(&folder, &home, Some(&fresh)) {
                eprintln!("{e:#}");
            }
        };
        if let Err(e) = dial::run(far.clone(), &device, from, to, &NOW, renew).await {
            NOW.send_replace(State::Ended);
            eprintln!("{e:#}");
        }
    });
    Ok(ours)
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
        for n in [1, 2] {
            store(&folder, &far(n).home, Some(&far(n))).unwrap();
        }
        let fresh = Far {
            pass: far(9).pass,
            ..far(1)
        };
        store(&folder, &fresh.home, Some(&fresh)).unwrap();
        assert_eq!(load(&folder).unwrap(), [far(2), fresh.clone()]);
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
