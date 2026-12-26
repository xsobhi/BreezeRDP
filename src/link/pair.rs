//! Pairing: a link that is good once and for ten minutes. Its secret goes only
//! to the computer whose key stands in the link, inside the encrypted
//! connection, so the meeting server and whoever watches it learn nothing.
use super::{
    array, keys, now,
    pass::{PASS, Pass},
};
use anyhow::{Context, Result, ensure};
use iroh_base::PublicKey;
use sha2::{Digest, Sha256};
use std::path::Path;

const FILE: &str = "offer";
const GOOD_FOR: u64 = 10 * 60;
const TRIES: u8 = 5;
const START: &str = "breezerdp://link/";
pub const SECRET: usize = 16;

/// Everything a device needs to find the computer and to be let in once.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub home: PublicKey,
    pub secret: [u8; SECRET],
    pub pass: Pass,
    /// The meeting server.
    pub server: String,
    /// It also answers on UDP 7842, which helps to find the direct way.
    pub udp: bool,
    pub name: String,
}

impl Link {
    pub fn text(&self) -> String {
        let mut b = vec![1, u8::from(self.udp)];
        b.extend(self.home.as_bytes());
        b.extend(self.secret);
        b.extend(self.pass.bytes());
        b.push(self.server.len() as u8);
        b.extend(self.server.as_bytes());
        b.extend(self.name.as_bytes());
        format!("{START}{}", data_encoding::BASE64URL_NOPAD.encode(&b))
    }

    pub fn read(text: &str) -> Result<Self> {
        let inner = || {
            let b = data_encoding::BASE64URL_NOPAD
                .decode(text.trim().strip_prefix(START)?.as_bytes())
                .ok()?;
            let (head, rest) = b.split_at_checked(2 + 32 + SECRET + PASS + 1)?;
            let (server, name) = rest.split_at_checked(head[head.len() - 1].into())?;
            let (secret, pass) = head[34..head.len() - 1].split_at(SECRET);
            let server = std::str::from_utf8(server).ok()?;
            (head[0] == 1 && server.starts_with("https://")).then_some(())?;
            Some(Self {
                home: PublicKey::from_bytes(&array(&head[2..34]).ok()?).ok()?,
                secret: secret.try_into().ok()?,
                pass: Pass::read(pass.try_into().ok()?),
                server: server.into(),
                udp: head[1] & 1 == 1,
                name: super::list::clean(&String::from_utf8_lossy(name)),
            })
        };
        inner().context("This is not a complete link. Copy it again from the other computer.")
    }
}

/// Opens the door once. A new offer ends the one before. Returns the secret.
pub fn offer(folder: &Path) -> Result<[u8; SECRET]> {
    let _lock = keys::lock(folder)?;
    let secret: [u8; SECRET] = rand::random();
    save(
        folder,
        now() + GOOD_FOR,
        TRIES,
        &Sha256::digest(secret).into(),
    )?;
    Ok(secret)
}

fn save(folder: &Path, until: u64, tries: u8, hash: &[u8; 32]) -> Result<()> {
    let bytes = [&until.to_be_bytes()[..], &[tries], hash].concat();
    keys::write(&folder.join(FILE), &bytes, false)
}

fn load(folder: &Path) -> Result<Option<(u64, u8, [u8; 32])>> {
    let Some(b) = keys::read(&folder.join(FILE))? else {
        return Ok(None);
    };
    ensure!(b.len() == 41, "The offer to pair is damaged");
    let until = u64::from_be_bytes(array(&b[..8])?);
    let good = b[8] > 0 && (now()..=now() + GOOD_FOR).contains(&until);
    Ok(good.then_some((until, b[8], array(&b[9..])?)))
}

/// Whether the link shown last can still be used.
pub fn open(folder: &Path) -> bool {
    load(folder).is_ok_and(|offer| offer.is_some())
}

pub fn close(folder: &Path) -> Result<()> {
    let _lock = keys::lock(folder)?;
    shut(folder)
}

fn shut(folder: &Path) -> Result<()> {
    match std::fs::remove_file(folder.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Right only once. Every wrong one counts, before anybody hears about it.
pub fn redeem(folder: &Path, secret: &[u8; SECRET]) -> Result<bool> {
    let _lock = keys::lock(folder)?;
    let Some((until, tries, hash)) = load(folder)? else {
        return Ok(false);
    };
    // Hashes: how long the comparison takes tells nothing about the secret.
    let right = Sha256::digest(secret)[..] == hash;
    match right || tries == 1 {
        true => shut(folder)?,
        false => save(folder, until, tries - 1, &hash)?,
    }
    Ok(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::scratch;
    use iroh_base::SecretKey;

    #[test]
    fn a_link_works_once_and_five_wrong_tries_end_it() {
        let folder = scratch();
        assert!(!open(&folder) && !redeem(&folder, &[0; SECRET]).unwrap());
        let secret = offer(&folder).unwrap();
        for _ in 1..TRIES {
            assert!(!redeem(&folder, &[0; SECRET]).unwrap());
        }
        assert!(open(&folder) && redeem(&folder, &secret).unwrap());
        assert!(!open(&folder) && !redeem(&folder, &secret).unwrap());

        let secret = offer(&folder).unwrap();
        for _ in 0..TRIES {
            assert!(!redeem(&folder, &[0; SECRET]).unwrap());
        }
        assert!(!redeem(&folder, &secret).unwrap());

        // A new link ends the old one, and time ends each.
        let old = offer(&folder).unwrap();
        let new = offer(&folder).unwrap();
        assert!(!redeem(&folder, &old).unwrap());
        let hash = Sha256::digest(new).into();
        for until in [now() - 1, now() + 2 * GOOD_FOR] {
            save(&folder, until, TRIES, &hash).unwrap();
            assert!(!open(&folder) && !redeem(&folder, &new).unwrap());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_link_survives_being_copied_and_nothing_else_is_one() {
        let home = SecretKey::from_bytes(&[1; 32]);
        let link = Link {
            home: home.public(),
            secret: [7; SECRET],
            pass: Pass::sign(&home, None, 5),
            server: "https://meet.example/".into(),
            udp: true,
            name: "Büro PC".into(),
        };
        let text = link.text();
        assert_eq!(Link::read(&format!("  {text}\n")).unwrap(), link);
        assert!(
            text.len() < 280,
            "{} characters are a lot for a QR code",
            text.len()
        );
        for cut in [0, 5, START.len(), 60, 150, 190] {
            assert!(Link::read(&text[..cut]).is_err(), "{cut}");
        }
        let plain = Link {
            server: "http://meet.example/".into(),
            ..link
        };
        assert!(Link::read(&plain.text()).is_err());
    }
}
