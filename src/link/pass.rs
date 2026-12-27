//! What the meeting server asks for. It knows the computers that may use it,
//! and each of them tells it which devices it has. Nothing in here lets
//! anybody into a computer. This file is also part of the meeting server.
use data_encoding::BASE64URL_NOPAD;
use iroh_base::{PublicKey, SecretKey, Signature};

pub const PASS: usize = 72;
/// A pass is for pairing. Longer than the link itself is good for, as clocks
/// differ.
pub const SHORT: u64 = 20 * 60;
/// Paired devices of one computer. All of them have to fit into one header.
pub const DEVICES: usize = 64;

/// Lets whoever has the pairing link use the meeting server for a while.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    until: u64,
    signature: [u8; 64],
}

fn text(home: &PublicKey, until: u64) -> Vec<u8> {
    [
        &b"breezerdp pass 1"[..],
        home.as_bytes(),
        &until.to_be_bytes(),
    ]
    .concat()
}

impl Pass {
    pub fn sign(home: &SecretKey, until: u64) -> Self {
        let signature = home.sign(&text(&home.public(), until)).to_bytes();
        Self { until, signature }
    }

    fn holds(&self, home: &PublicKey, now: u64) -> bool {
        // Twice, as the computer's clock may be ahead.
        let fits = (now..=now.saturating_add(2 * SHORT)).contains(&self.until);
        let signature = Signature::from_bytes(&self.signature);
        fits && home.verify(&text(home, self.until), &signature).is_ok()
    }

    /// Tells one link of a computer from another.
    pub fn until(&self) -> u64 {
        self.until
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
    /// The computer itself, with the word the server's owner gave it, and
    /// everybody who may come to it. Nobody else is let through.
    Home {
        word: String,
        devices: Vec<PublicKey>,
        /// The `until` of the last pairing link that was used. That one and
        /// all before it are over. Both times are from the computer's clock.
        used: u64,
    },
    Device {
        home: PublicKey,
        device: PublicKey,
        session: PublicKey,
        proof: [u8; 64],
    },
    Guest {
        home: PublicKey,
        pass: Pass,
    },
}

impl Token {
    pub fn device(device: &SecretKey, session: PublicKey, home: PublicKey) -> Self {
        Self::Device {
            home,
            device: device.public(),
            session,
            proof: prove(device, &session, &home),
        }
    }

    pub fn text(&self) -> String {
        let (kind, bytes) = match self {
            Self::Home {
                word,
                devices,
                used,
            } => {
                let mut bytes = used.to_be_bytes().to_vec();
                bytes.extend(devices.iter().flat_map(|d| *d.as_bytes()));
                return format!("home.{word}.{}", BASE64URL_NOPAD.encode(&bytes));
            }
            Self::Device {
                home,
                device,
                session,
                proof,
            } => {
                let keys = [home, device, session].map(|k| *k.as_bytes());
                ("device", [&keys.concat()[..], proof].concat())
            }
            Self::Guest { home, pass } => ("guest", [&home.as_bytes()[..], &pass.bytes()].concat()),
        };
        format!("{kind}.{}", BASE64URL_NOPAD.encode(&bytes))
    }

    pub fn read(text: &str) -> Option<Self> {
        let (kind, rest) = text.split_once('.')?;
        let (word, rest) = match kind {
            "home" => rest.split_once('.')?,
            _ => ("", rest),
        };
        let bytes = BASE64URL_NOPAD.decode(rest.as_bytes()).ok()?;
        let key = |b: &[u8]| PublicKey::from_bytes(b.try_into().ok()?).ok();
        match (kind, bytes.len()) {
            ("home", n) if n % 32 == 8 && n <= 8 + 32 * DEVICES => Some(Self::Home {
                word: word.into(),
                devices: bytes[8..].chunks(32).map(key).collect::<Option<_>>()?,
                used: u64::from_be_bytes(bytes[..8].try_into().ok()?),
            }),
            ("guest", n) if n == 32 + PASS => Some(Self::Guest {
                home: key(&bytes[..32])?,
                pass: Pass::read(bytes[32..].try_into().ok()?),
            }),
            ("device", 160) => Some(Self::Device {
                home: key(&bytes[..32])?,
                device: key(&bytes[32..64])?,
                session: key(&bytes[64..96])?,
                proof: bytes[96..].try_into().ok()?,
            }),
            _ => None,
        }
    }

    /// Whether the signature in it is right. Only the server's own lists can
    /// tell what a `Home` says, and whether a device is still one.
    pub fn holds(&self, now: u64) -> bool {
        match self {
            Self::Home { .. } => false,
            Self::Guest { home, pass } => pass.holds(home, now),
            Self::Device {
                home,
                device,
                session,
                proof,
            } => proven(device, proof, session, home),
        }
    }

    /// Whether it belongs to a connection with the key `session`.
    pub fn fits(&self, key: &PublicKey) -> bool {
        !matches!(self, Self::Device { session, .. } if session != key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_for_one_computer_and_a_time() {
        let [home, other] = [1, 2].map(|n| SecretKey::from_bytes(&[n; 32]));
        let (h, o) = (home.public(), other.public());
        let pass = Pass::read(&Pass::sign(&home, 1000 + SHORT).bytes());
        assert!(pass.holds(&h, 1000) && pass.holds(&h, 1000 + SHORT));
        let later = Pass {
            until: pass.until + 1,
            ..pass
        };
        assert!(!pass.holds(&o, 1000) && !pass.holds(&h, 1001 + SHORT) && !later.holds(&h, 1000));
    }

    #[test]
    fn a_token_comes_back_and_is_worth_nothing_with_another_key() {
        let [home, device, session, thief] = [1, 3, 5, 6].map(|n| SecretKey::from_bytes(&[n; 32]));
        let (h, d, s) = (home.public(), device.public(), session.public());
        let token = Token::read(&Token::device(&device, s, h).text()).unwrap();
        assert_eq!(token, Token::device(&device, s, h));
        assert!(token.holds(0) && token.fits(&s) && !token.fits(&thief.public()));
        // Somebody who only knows the device's public key.
        let stolen = Token::Device {
            home: h,
            device: d,
            session: thief.public(),
            proof: prove(&thief, &thief.public(), &h),
        };
        assert!(!stolen.holds(0));
        let guest = Token::Guest {
            home: h,
            pass: Pass::sign(&home, 1000 + SHORT),
        };
        assert_eq!(Token::read(&guest.text()).unwrap(), guest);
        assert!(guest.holds(1000));
        let of = |n| Token::Home {
            word: "word".into(),
            devices: vec![d; n],
            used: 7,
        };
        for n in [0, 1, DEVICES] {
            assert_eq!(Token::read(&of(n).text()).unwrap(), of(n));
            assert!(!of(n).holds(0) && of(n).text().len() < 4096);
        }
        for text in [
            "",
            "guest",
            "guest.",
            "home.word",
            "home.word.AAAA",
            "device.AAAA",
            "guest.!!",
            &of(DEVICES + 1).text(),
            &guest.text().replace("guest", "device"),
        ] {
            assert!(Token::read(text).is_none(), "{text}");
        }
    }
}
