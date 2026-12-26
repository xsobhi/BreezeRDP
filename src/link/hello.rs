//! The first message of every connection: fixed length, and a signature that
//! shows whose it is. The key of the connection itself is made for it alone.
use super::pass::{prove, proven};
use iroh_base::{PublicKey, SecretKey};

/// Why a connection is closed. The viewer turns these into words.
pub const STRANGER: u32 = 1;
pub const WRONG: u32 = 2;

const MARK: &[u8; 3] = b"BL1";
/// mark, kind, device, proof
pub const HELLO: usize = 3 + 1 + 32 + 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Session = b'S' as isize,
    Pair = b'P' as isize,
}

/// The first message of every connection.
pub fn hello(
    kind: Kind,
    device: &SecretKey,
    session: &PublicKey,
    home: &PublicKey,
    more: &[u8],
) -> Vec<u8> {
    let proof = prove(device, session, home);
    [
        &MARK[..],
        &[kind as u8],
        device.public().as_bytes(),
        &proof,
        more,
    ]
    .concat()
}

/// Whose connection this is. None: nobody's.
pub fn who(
    hello: &[u8; HELLO],
    session: &PublicKey,
    home: &PublicKey,
) -> Option<(Kind, PublicKey)> {
    let kind = match hello[3] {
        b'S' => Kind::Session,
        b'P' => Kind::Pair,
        _ => return None,
    };
    let device = PublicKey::from_bytes(hello[4..36].try_into().ok()?).ok()?;
    let proof = hello[36..].try_into().ok()?;
    (hello[..3] == *MARK && proven(&device, proof, session, home)).then_some((kind, device))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_signature_for_this_connection_counts() {
        let [home, device, session, other] = [1, 2, 3, 4].map(|n| SecretKey::from_bytes(&[n; 32]));
        let (h, s, o) = (home.public(), session.public(), other.public());
        for kind in [Kind::Session, Kind::Pair] {
            let good: [u8; HELLO] = hello(kind, &device, &s, &h, &[]).try_into().unwrap();
            assert_eq!(who(&good, &s, &h), Some((kind, device.public())));
            // Seen on another connection, or meant for another computer.
            assert_eq!(who(&good, &o, &h), None);
            assert_eq!(who(&good, &s, &o), None);
            for i in [0, 2, 3, 10, 50, 99] {
                let mut bad = good;
                bad[i] ^= 1;
                assert_eq!(who(&bad, &s, &h), None, "byte {i}");
            }
        }
    }
}
