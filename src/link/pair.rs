//! Pairing: a link that is good once and for ten minutes. Its secret goes only
//! to the computer whose key stands in the link, inside the encrypted
//! connection, so the meeting server and whoever watches it learn nothing.
use super::{
    array, keys, now,
    pass::{PASS, Pass, SHORT},
};
use anyhow::{Context, Result, ensure};
use iroh_base::{PublicKey, SecretKey};
use sha2::{Digest, Sha256};
use std::path::Path;

const FILE: &str = "offer";
const USED: &str = "used";
const GOOD_FOR: u64 = 10 * 60;
pub const START: &str = "breezerdp://link/";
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

/// Opens the door once. A new offer ends the one before. Returns the secret,
/// and the pass for the meeting server.
pub fn offer(folder: &Path, home: &SecretKey) -> Result<([u8; SECRET], Pass)> {
    let _lock = keys::lock(folder)?;
    let secret: [u8; SECRET] = rand::random();
    // Later than any used one, also when this clock was set back meanwhile.
    let pass = Pass::sign(home, (now() + SHORT).max(used(folder)? + 1));
    let hash = Sha256::digest(secret).into();
    save(folder, now() + GOOD_FOR, pass.until(), &hash)?;
    Ok((secret, pass))
}

/// The `until` of the last link that was used, for the meeting server.
pub fn used(folder: &Path) -> Result<u64> {
    let Some(b) = keys::read(&folder.join(USED))? else {
        return Ok(0);
    };
    let used = u64::from_be_bytes(array(&b)?);
    // Far ahead: made while this clock was wrong. The server refuses that pass
    // for its time, and it must not keep new links out.
    let sane = used <= now() + 2 * SHORT;
    Ok(if sane { used } else { 0 })
}

fn save(folder: &Path, until: u64, pass: u64, hash: &[u8; 32]) -> Result<()> {
    let bytes = [&until.to_be_bytes()[..], &pass.to_be_bytes(), hash].concat();
    keys::write(&folder.join(FILE), &bytes, false)
}

/// The end of the pass and the hash of the secret, while the link is good.
fn load(folder: &Path) -> Result<Option<([u8; 8], [u8; 32])>> {
    let Some(b) = keys::read(&folder.join(FILE))? else {
        return Ok(None);
    };
    ensure!(b.len() == 48, "The offer to pair is damaged");
    let until = u64::from_be_bytes(array(&b[..8])?);
    let good = (now()..=now() + GOOD_FOR).contains(&until);
    good.then(|| Ok((array(&b[8..16])?, array(&b[16..])?)))
        .transpose()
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

/// Right only once. A wrong one changes nothing: nobody guesses 128 bits in
/// ten minutes, and it must not end the link of somebody else.
pub fn redeem(folder: &Path, secret: &[u8; SECRET]) -> Result<bool> {
    let _lock = keys::lock(folder)?;
    // Hashes: how long the comparison takes tells nothing about the secret.
    let offer = load(folder)?.filter(|o| Sha256::digest(secret)[..] == o.1);
    if let Some((pass, _)) = offer {
        keys::write(&folder.join(USED), &pass, false)?;
        shut(folder)?;
    }
    Ok(offer.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::scratch;

    #[test]
    fn a_link_works_once_and_wrong_tries_do_not_end_it() {
        let folder = scratch();
        let home = SecretKey::from_bytes(&[1; 32]);
        assert!(!open(&folder) && !redeem(&folder, &[0; SECRET]).unwrap());
        let (secret, pass) = offer(&folder, &home).unwrap();
        for _ in 0..50 {
            assert!(!redeem(&folder, &[0; SECRET]).unwrap());
        }
        assert!(open(&folder) && used(&folder).unwrap() == 0);
        assert!(redeem(&folder, &secret).unwrap());
        assert!(!open(&folder) && !redeem(&folder, &secret).unwrap());
        assert_eq!(used(&folder).unwrap(), pass.until());

        // A new link ends the old one, and time ends each.
        let (old, _) = offer(&folder, &home).unwrap();
        let (new, _) = offer(&folder, &home).unwrap();
        assert!(!redeem(&folder, &old).unwrap());
        let hash = Sha256::digest(new).into();
        for until in [now() - 1, now() + 2 * GOOD_FOR] {
            save(&folder, until, 0, &hash).unwrap();
            assert!(!open(&folder) && !redeem(&folder, &new).unwrap());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_used_link_is_over_and_a_new_one_is_not_whatever_the_clock_does() {
        let folder = scratch();
        let home = SecretKey::from_bytes(&[1; 32]);
        let next = |used: u64| {
            keys::write(&folder.join(USED), &used.to_be_bytes(), false).unwrap();
            offer(&folder, &home).unwrap().1.until()
        };
        // Two links in one second, and a clock that was 15 minutes ahead.
        for used in [now() + SHORT, now() + SHORT + 900] {
            assert_eq!(next(used), used + 1);
            assert_eq!(super::used(&folder).unwrap(), used);
        }
        // A day ahead.
        assert!(next(now() + 86_400) <= now() + SHORT);
        assert_eq!(super::used(&folder).unwrap(), 0);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_link_survives_being_copied_and_nothing_else_is_one() {
        let link = crate::link::tests::link("Büro PC");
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
