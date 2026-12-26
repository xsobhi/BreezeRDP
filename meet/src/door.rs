//! Who may use this server, and how much of it.
use crate::{homes::Homes, pass::Token};
use iroh_base::{EndpointId, PublicKey};
use iroh_relay::server::{Access, AccessControl, ClientRequest, ConnectionId};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Set by the web server in front, which has to replace what a visitor sends.
const ADDRESS: &str = "x-real-ip";
const ALL: usize = 2000;
/// Lines about refused visitors in the log, for each address and minute.
const LINES: u32 = 3;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Who {
    /// An IPv4 address, or the network of an IPv6 address.
    Address(IpAddr),
    /// A computer that is reached.
    Home(PublicKey),
    /// All devices of that computer together.
    Devices(PublicKey),
    /// Everybody with a pairing link of that computer.
    Guests(PublicKey),
    Device(PublicKey),
}

impl Who {
    /// Connections at a time, and new ones in a minute. On a bad line a device
    /// starts one every 1.2 s for each open desktop, and gives each 8 s.
    fn limits(self) -> (usize, u32) {
        match self {
            Self::Address(_) => (100, 600),
            Self::Home(_) => (16, 120),
            Self::Devices(_) => (100, 600),
            Self::Guests(_) => (8, 60),
            Self::Device(_) => (32, 240),
        }
    }
}

#[derive(Debug)]
struct Open {
    /// Everybody this connection counts for.
    who: Vec<Who>,
    /// The name of the computer it is for.
    name: String,
    since: Instant,
}

#[derive(Debug, Default)]
struct State {
    /// Each computer that has been here since the start. A device may come
    /// back before its computer does, and then waits for it here.
    known: HashMap<String, PublicKey>,
    open: HashMap<ConnectionId, Open>,
    /// New connections in this minute.
    tries: HashMap<Who, u32>,
    minute: u64,
}

impl State {
    fn count(&self, who: Who) -> usize {
        self.open.values().filter(|o| o.who.contains(&who)).count()
    }

    /// False: too many.
    fn room(&mut self, who: Who) -> bool {
        let (open, tries) = who.limits();
        let n = self.tries.entry(who).or_default();
        *n = n.saturating_add(1);
        *n <= tries && self.count(who) < open
    }
}

#[derive(Debug)]
pub struct Door {
    homes: Homes,
    state: Mutex<State>,
}

/// For the log, which has no full addresses.
fn short(address: IpAddr) -> String {
    match address {
        IpAddr::V4(a) => {
            let [a, b, c, _] = a.octets();
            format!("{a}.{b}.{c}.x")
        }
        IpAddr::V6(a) => {
            let [a, b, c, ..] = a.segments();
            format!("{a:x}:{b:x}:{c:x}::x")
        }
    }
}

/// One household has a whole IPv6 network.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(a) => {
            let [a, b, c, d, ..] = a.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
        v4 => v4,
    }
}

impl Door {
    pub fn new(homes: Homes) -> Self {
        let state = Mutex::default();
        Self { homes, state }
    }

    /// The name of a computer that has been here and may still come.
    fn name(&self, state: &State, home: PublicKey) -> Option<String> {
        let mut known = state.known.iter();
        let name = known.find(|k| *k.1 == home)?.0;
        self.homes.has(name).then(|| name.clone())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `key` is proven already. Returns a line for the log.
    fn admit(
        &self,
        id: ConnectionId,
        key: PublicKey,
        token: Option<Token>,
        from: IpAddr,
        now: u64,
    ) -> Result<String, String> {
        let from = network(from);
        let mut state = self.state();
        if state.minute != now / 60 {
            state.minute = now / 60;
            state.tries.clear();
        }
        let at = Who::Address(from);
        if !state.room(at) {
            return Err("too much from one address".into());
        }
        if state.open.len() >= ALL {
            return Err("the server is full".into());
        }
        let token = token.ok_or("a stranger")?;
        let (who, name, what) = match token {
            Token::Home(ref word) => {
                let name = self.homes.find(word).ok_or("an unknown computer")?;
                let other =
                    |o: &Open| o.name == name && matches!(o.who[1], Who::Home(k) if k != key);
                if state.open.values().any(other) {
                    return Err(format!("{name}: its word is in use on another computer"));
                }
                (vec![at, Who::Home(key)], name, "the computer")
            }
            _ if !token.holds(&key, now) => return Err("a pass that does not hold".into()),
            Token::Device { home, device, .. } => {
                let name = self
                    .name(&state, home)
                    .ok_or("a device of an unknown computer")?;
                let who = vec![at, Who::Devices(home), Who::Device(device)];
                (who, name, "a device")
            }
            Token::Guest { home, .. } => {
                let name = self
                    .name(&state, home)
                    .ok_or("a guest of an unknown computer")?;
                (vec![at, Who::Guests(home)], name, "pairing")
            }
        };
        for &one in &who[1..] {
            if !state.room(one) {
                return Err(format!("{name}: too much from {what}"));
            }
        }
        if let Who::Home(key) = who[1] {
            state.known.insert(name.clone(), key);
        }
        let line = format!("{name}: {what} is here, from {}", short(from));
        let since = Instant::now();
        state.open.insert(id, Open { who, name, since });
        Ok(line)
    }

    /// Strangers must not be able to fill the log.
    fn quiet(&self, from: IpAddr) -> bool {
        let tries = self
            .state()
            .tries
            .get(&Who::Address(network(from)))
            .copied();
        tries.unwrap_or_default() > LINES
    }
}

impl AccessControl for Door {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        let from = request.headers().get(ADDRESS);
        let from = from.and_then(|a| a.to_str().ok()?.trim().parse().ok());
        let Some(from) = from else {
            eprintln!("Refused: the web server in front has to set X-Real-IP");
            return Access::Deny { reason: None };
        };
        let token = request.auth_token().and_then(|t| Token::read(&t));
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |n| n.as_secs());
        let id = request.connection_id();
        match self.admit(id, request.endpoint_id(), token, from, now) {
            Ok(line) => println!("{line}"),
            Err(why) => {
                if !self.quiet(from) {
                    println!("Refused {}: {why}", short(from));
                }
                return Access::Deny { reason: None };
            }
        }
        Access::Allow
    }

    fn on_disconnect(&self, _: EndpointId, id: ConnectionId) {
        if let Some(open) = self.state().open.remove(&id) {
            let what = match open.who[1] {
                Who::Home(_) => "the computer",
                Who::Guests(_) => "pairing",
                _ => "a device",
            };
            let after = open.since.elapsed().as_secs();
            println!("{}: {what} is gone after {after} s", open.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        homes::scratch,
        pass::{Pass, prove},
    };
    use iroh_base::SecretKey;
    use iroh_relay::http::ProtocolVersion;

    const NOW: u64 = 1_800_000_000;

    fn id() -> ConnectionId {
        let (parts, ()) = http::Request::new(()).into_parts();
        let key = SecretKey::generate().public();
        ClientRequest::new(key, ProtocolVersion::V3, parts).connection_id()
    }

    struct Case {
        door: Door,
        word: String,
        home: SecretKey,
    }

    impl Case {
        fn new() -> Self {
            let homes = scratch();
            let word = homes.add("Home").unwrap();
            Self {
                door: Door::new(homes),
                word,
                home: SecretKey::generate(),
            }
        }

        fn come(&self, key: PublicKey, token: Token, from: &str) -> Result<ConnectionId, String> {
            let id = id();
            let line = self
                .door
                .admit(id, key, Some(token), from.parse().unwrap(), NOW)?;
            assert!(!line.contains(from));
            Ok(id)
        }

        fn computer(&self) -> Result<ConnectionId, String> {
            self.come(
                self.home.public(),
                Token::Home(self.word.clone()),
                "198.51.100.7",
            )
        }

        fn device(&self, device: &SecretKey, from: &str) -> Result<ConnectionId, String> {
            let (session, home) = (SecretKey::generate().public(), self.home.public());
            let token = Token::Device {
                home,
                device: device.public(),
                pass: Pass::sign(&self.home, Some(&device.public()), NOW),
                proof: prove(device, &session, &home),
            };
            self.come(session, token, from)
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.door.homes.0.parent().unwrap());
        }
    }

    #[test]
    fn only_known_computers_and_their_devices_come_in() {
        let c = Case::new();
        let device = SecretKey::generate();
        // Before its computer is here a device has nobody to meet.
        assert!(c.device(&device, "203.0.113.5").is_err());
        let computer = c.computer().unwrap();
        c.device(&device, "203.0.113.5").unwrap();
        let guest = |by: &SecretKey| Token::Guest {
            home: by.public(),
            pass: Pass::sign(by, None, NOW),
        };
        let anybody = SecretKey::generate();
        c.come(anybody.public(), guest(&c.home), "203.0.113.9")
            .unwrap();
        // Somebody who makes himself a computer, a word or a pass.
        for token in [
            guest(&anybody),
            Token::Home("x".repeat(24)),
            Token::Guest {
                home: c.home.public(),
                pass: Pass::sign(&anybody, None, NOW),
            },
        ] {
            assert!(c.come(anybody.public(), token, "203.0.113.9").is_err());
        }
        let nothing = c
            .door
            .admit(id(), anybody.public(), None, "::1".parse().unwrap(), NOW);
        assert!(nothing.is_err());
        // The word of a computer that is here is no use to another one.
        let word = || Token::Home(c.word.clone());
        assert!(c.come(anybody.public(), word(), "203.0.113.9").is_err());
        // It is away for a moment: its devices may wait for it here.
        c.door.on_disconnect(c.home.public(), computer);
        c.device(&device, "203.0.113.5").unwrap();
        // Set up anew, or removed: the old devices have no computer any more.
        let anew = c.come(anybody.public(), word(), "203.0.113.9").unwrap();
        assert!(c.device(&device, "203.0.113.5").is_err());
        c.door.on_disconnect(anybody.public(), anew);
        c.computer().unwrap();
        c.device(&device, "203.0.113.5").unwrap();
        c.door.homes.remove("Home").unwrap();
        assert!(c.device(&device, "203.0.113.5").is_err());
    }

    #[test]
    fn everybody_has_limits() {
        let c = Case::new();
        c.computer().unwrap();
        let (one, two) = (SecretKey::generate(), SecretKey::generate());
        let (most, _) = Who::Device(one.public()).limits();
        let open: Vec<_> = (0..most)
            .map(|_| c.device(&one, "203.0.113.5").unwrap())
            .collect();
        assert!(c.device(&one, "203.0.113.6").is_err());
        c.device(&two, "203.0.113.5").unwrap();
        c.door.on_disconnect(one.public(), open[0]);
        c.device(&one, "203.0.113.6").unwrap();

        // New ones in a minute, also when none of them stays.
        let (_, tries) = Who::Address("203.0.113.8".parse().unwrap()).limits();
        let try_it = |now| {
            let token = Some(Token::Home("no".into()));
            let from = "2001:db8::7".parse().unwrap();
            c.door
                .admit(id(), two.public(), token, from, now)
                .unwrap_err()
        };
        for _ in 0..tries {
            assert!(try_it(NOW).contains("unknown"));
        }
        assert!(try_it(NOW).contains("too much") && c.door.quiet("2001:db8::9".parse().unwrap()));
        assert!(try_it(NOW + 60).contains("unknown"));
        assert!(!c.door.quiet("2001:db8:0:1::9".parse().unwrap()));
    }

    /// Security review: `cargo test NAME -- --ignored`, fails until M5 is cured.
    #[test]
    #[ignore = "M5: refused tries of one device count against all others"]
    fn one_device_does_not_shut_out_the_others() {
        let c = Case::new();
        c.computer().unwrap();
        let (gone, owner) = (SecretKey::generate(), SecretKey::generate());
        for n in 0..600 {
            // Two addresses, so that neither has too many.
            let _ = c.device(&gone, ["203.0.113.5", "203.0.113.6"][n % 2]);
        }
        c.device(&owner, "198.51.100.9").unwrap();
    }

    /// Security review.
    #[test]
    #[ignore = "M6: an old pairing link keeps new guests away for as long as it likes"]
    fn an_old_link_does_not_keep_new_guests_away() {
        let c = Case::new();
        c.computer().unwrap();
        let guest = |now| {
            let pass = Pass::sign(&c.home, None, now);
            move |home| Some(Token::Guest { home, pass })
        };
        let old = guest(NOW);
        let come = |token, now| {
            let key = SecretKey::generate().public();
            let from = "203.0.113.5".parse().unwrap();
            c.door.admit(id(), key, token, from, now)
        };
        for _ in 0..8 {
            come(old(c.home.public()), NOW).unwrap();
        }
        // A day later the owner shows a new link.
        let day = NOW + 24 * 3600;
        come(guest(day)(c.home.public()), day).unwrap();
    }

    #[test]
    fn the_log_has_no_full_address() {
        assert_eq!(short("203.0.113.77".parse().unwrap()), "203.0.113.x");
        assert_eq!(short("2001:db8:1:2::3".parse().unwrap()), "2001:db8:1::x");
    }
}
