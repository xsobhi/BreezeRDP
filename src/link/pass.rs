//! What the meeting server asks for. It knows the computers that may use it.
//! Each of them signs passes for its own devices, so the server needs no list
//! of devices, and nothing in here lets anybody into a computer.
//! This file is also part of the meeting server.
use iroh_base::{PublicKey, SecretKey, Signature};

pub const PASS: usize = 72;
/// A device comes back within this time or is paired again.
pub const LONG: u64 = 400 * 24 * 3600;
/// For pairing. Longer than the link itself is good for, as clocks differ.
pub const SHORT: u64 = 20 * 60;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    until: u64,
    signature: [u8; 64],
}

/// `device`: None is whoever has the pairing link.
fn text(home: &PublicKey, device: Option<&PublicKey>, until: u64) -> Vec<u8> {
    let device = device.map_or([0; 32], |d| *d.as_bytes());
    let until = until.to_be_bytes();
    [&b"breezerdp pass 1"[..], home.as_bytes(), &device, &until].concat()
}

impl Pass {
    pub fn sign(home: &SecretKey, device: Option<&PublicKey>, now: u64) -> Self {
        let until = now + if device.is_some() { LONG } else { SHORT };
        let signature = home.sign(&text(&home.public(), device, until)).to_bytes();
        Self { until, signature }
    }

    pub fn holds(&self, home: &PublicKey, device: Option<&PublicKey>, now: u64) -> bool {
        let long = if device.is_some() { LONG } else { SHORT };
        // Twice, as the computer's clock may be ahead.
        let fits = (now..=now.saturating_add(2 * long)).contains(&self.until);
        let signature = Signature::from_bytes(&self.signature);
        fits && home
            .verify(&text(home, device, self.until), &signature)
            .is_ok()
    }

    pub fn bytes(&self) -> [u8; PASS] {
        let mut out = [0; PASS];
        out[..8].copy_from_slice(&self.until.to_be_bytes());
        out[8..].copy_from_slice(&self.signature);
        out
    }

    pub fn read(bytes: &[u8; PASS]) -> Self {
        let (until, signature) = bytes.split_at(8);
        Self {
            until: u64::from_be_bytes(until.try_into().unwrap()),
            signature: signature.try_into().unwrap(),
        }
    }
}

/// Every connection has a key of its own, as the meeting server takes one
/// connection for each key. The device's key says whose it is, and where to.
fn proof_text(session: &PublicKey, home: &PublicKey) -> Vec<u8> {
    [
        &b"breezerdp session 1"[..],
        session.as_bytes(),
        home.as_bytes(),
    ]
    .concat()
}

pub fn prove(device: &SecretKey, session: &PublicKey, home: &PublicKey) -> [u8; 64] {
    device.sign(&proof_text(session, home)).to_bytes()
}

pub fn proven(d: &PublicKey, proof: &[u8; 64], session: &PublicKey, home: &PublicKey) -> bool {
    let proof = Signature::from_bytes(proof);
    d.verify(&proof_text(session, home), &proof).is_ok()
}

/// What the server gets with a connection, as text for an HTTP header.
#[derive(Debug, PartialEq)]
pub enum Token {
    /// The computer itself, with the word the server's owner gave it.
    Home(String),
    Device {
        home: PublicKey,
        device: PublicKey,
        pass: Pass,
        proof: [u8; 64],
    },
    Guest {
        home: PublicKey,
        pass: Pass,
    },
}

impl Token {
    pub fn text(&self) -> String {
        let (kind, bytes) = match self {
            Self::Home(word) => return format!("home.{word}"),
            Self::Device {
                home,
                device,
                pass,
                proof,
            } => {
                let parts = [
                    &home.as_bytes()[..],
                    &pass.bytes(),
                    device.as_bytes(),
                    proof,
                ];
                ("device", parts.concat())
            }
            Self::Guest { home, pass } => ("guest", [&home.as_bytes()[..], &pass.bytes()].concat()),
        };
        format!("{kind}.{}", data_encoding::BASE64URL_NOPAD.encode(&bytes))
    }

    pub fn read(text: &str) -> Option<Self> {
        let (kind, rest) = text.split_once('.')?;
        if kind == "home" {
            return Some(Self::Home(rest.into()));
        }
        let bytes = data_encoding::BASE64URL_NOPAD
            .decode(rest.as_bytes())
            .ok()?;
        let key = |b: &[u8]| PublicKey::from_bytes(b.try_into().ok()?).ok();
        let home = key(bytes.get(..32)?)?;
        let pass = Pass::read(bytes.get(32..32 + PASS)?.try_into().ok()?);
        match (kind, &bytes[32 + PASS..]) {
            ("guest", []) => Some(Self::Guest { home, pass }),
            ("device", rest) if rest.len() == 96 => Some(Self::Device {
                home,
                device: key(&rest[..32])?,
                pass,
                proof: rest[32..].try_into().ok()?,
            }),
            _ => None,
        }
    }

    /// Whether this holds for a connection with the key `session`. What a
    /// `Home` says only the server's own list can tell.
    pub fn holds(&self, session: &PublicKey, now: u64) -> bool {
        match self {
            Self::Home(_) => false,
            Self::Guest { home, pass } => pass.holds(home, None, now),
            Self::Device {
                home,
                device,
                pass,
                proof,
            } => proven(device, proof, session, home) && pass.holds(home, Some(device), now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_for_one_device_one_computer_and_a_time() {
        let [home, other, device, thief] = [1, 2, 3, 4].map(|n| SecretKey::from_bytes(&[n; 32]));
        let (h, o, d, t) = (
            home.public(),
            other.public(),
            device.public(),
            thief.public(),
        );
        let pass = Pass::read(&Pass::sign(&home, Some(&d), 1000).bytes());
        assert!(pass.holds(&h, Some(&d), 1000) && pass.holds(&h, Some(&d), 1000 + LONG));
        for wrong in [
            pass.holds(&o, Some(&d), 1000),
            pass.holds(&h, Some(&t), 1000),
            pass.holds(&h, None, 1000),
            pass.holds(&h, Some(&d), 1001 + LONG),
            Pass {
                until: pass.until + 1,
                ..pass
            }
            .holds(&h, Some(&d), 1000),
        ] {
            assert!(!wrong);
        }
        let guest = Pass::sign(&home, None, 1000);
        assert!(guest.holds(&h, None, 1000) && !guest.holds(&h, None, 1001 + SHORT));
        assert!(!guest.holds(&h, Some(&d), 1000));
    }

    #[test]
    fn a_token_is_worth_nothing_with_another_session_key() {
        let [home, device, session, thief] = [1, 3, 5, 6].map(|n| SecretKey::from_bytes(&[n; 32]));
        let (home_key, session) = (home.public(), session.public());
        let pass = Pass::sign(&home, Some(&device.public()), 1000);
        let token = |by: &SecretKey| Token::Device {
            home: home_key,
            device: device.public(),
            pass,
            proof: prove(by, &session, &home_key),
        };
        let read = Token::read(&token(&device).text()).unwrap();
        assert_eq!(read, token(&device));
        assert!(read.holds(&session, 1000) && !read.holds(&thief.public(), 1000));
        assert!(!token(&thief).holds(&session, 1000));
        let guest = Token::Guest {
            home: home_key,
            pass: Pass::sign(&home, None, 1000),
        };
        assert_eq!(Token::read(&guest.text()).unwrap(), guest);
        assert!(guest.holds(&session, 1000));
        for text in [
            "",
            "guest",
            "guest.",
            "device.AAAA",
            "guest.!!",
            &guest.text().replace("guest", "device"),
        ] {
            assert!(Token::read(text).is_none(), "{text}");
        }
        assert!(!Token::read("home.word").unwrap().holds(&session, 1000));
    }
}
