//! Who may come in. The signed-in desktop session hands out a ticket; each works
//! once and only for a few seconds. There is no password here.
use super::ticket::Ticket;
use sha2::{Digest, Sha256};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

pub const VALID: Duration = Duration::from_secs(15);
/// A session asks for one at a time. More than this is somebody trying things.
const MOST: usize = 4;

struct Issued {
    knock: [u8; 16],
    secret: [u8; 32],
    until: Instant,
}

/// The tickets that are out. Keeps the hash of a secret, not the secret.
#[derive(Default)]
pub struct Tickets(Mutex<Vec<Issued>>);

impl std::fmt::Debug for Tickets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tickets")
    }
}

impl Tickets {
    pub fn issue(&self, now: Instant, port: u16, pin: [u8; 32]) -> Ticket {
        let ticket = Ticket {
            port,
            beside: false,
            knock: rand::random(),
            secret: rand::random(),
            pin,
        };
        let mut out = self.0.lock().unwrap();
        out.retain(|t| t.until > now);
        if out.len() == MOST {
            out.remove(0);
        }
        out.push(Issued {
            knock: ticket.knock,
            secret: Sha256::digest(ticket.secret).into(),
            until: now + VALID,
        });
        ticket
    }

    /// Whether a packet with this knock is expected at all.
    pub fn expects(&self, now: Instant, knock: &[u8]) -> bool {
        let out = self.0.lock().unwrap();
        out.iter().any(|t| t.knock == knock && t.until > now)
    }

    /// True once per ticket. A wrong secret uses the ticket up as well.
    pub fn redeem(&self, now: Instant, knock: &[u8], secret: &[u8; 32]) -> bool {
        let mut out = self.0.lock().unwrap();
        let Some(at) = out.iter().position(|t| t.knock == knock) else {
            return false;
        };
        let ticket = out.remove(at);
        // Comparing hashes: how long it takes says nothing about the secret.
        ticket.until > now && ticket.secret == <[u8; 32]>::from(Sha256::digest(secret))
    }
}
