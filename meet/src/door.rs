//! Who may use this server, and how much of it.
use crate::{homes::Homes, pass::Token};
use http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use iroh_base::{EndpointId, PublicKey};
use iroh_relay::server::{Access, AccessControl, ClientRequest, ConnectionId};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Set by the web server in front, which has to replace what a visitor sends.
const ADDRESS: &str = "x-real-ip";
const ALL: usize = 128;
/// What one device or computer keeps when memory gets short. An open desktop
/// needs one, and one more while the line changes.
const FEW: usize = 4;
/// Visitors with a right token at a time whose sign-in is not over, in all and
/// of each computer, device or link. The relay may keep 1 MB for each.
const COMING: usize = 48;
const EACH: usize = 12;
/// Lines about refused visitors in the log, for each address and minute.
const LINES: u32 = 3;
/// Pairing takes a moment, and a guest has no business here after that.
const PAIRING: Duration = Duration::from_secs(60);

/// Nothing is counted for all devices of a computer together: one of them
/// must not be able to keep the others out.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Who {
    /// An IPv4 address, or the network of an IPv6 address.
    Address(IpAddr),
    /// A computer that is reached.
    Home(PublicKey),
    Device(PublicKey),
    /// Everybody with the same pairing link: the computer, and until when.
    Guests(PublicKey, u64),
}

impl Who {
    /// Connections at a time, and new ones in a minute. On a bad line a device
    /// starts one every 1.2 s for each open desktop, and gives each 8 s.
    fn limits(self) -> (usize, u32) {
        match self {
            Self::Address(_) => (40, 300),
            Self::Home(_) => (16, 120),
            Self::Device(_) => (32, 240),
            Self::Guests(..) => (4, 60),
        }
    }

    fn what(self) -> &'static str {
        match self {
            Self::Home(_) => "the computer",
            Self::Guests(..) => "pairing",
            _ => "a device",
        }
    }
}

#[derive(Debug)]
struct Open {
    key: EndpointId,
    from: Who,
    who: Who,
    /// The name of the computer it is for.
    name: String,
    since: Instant,
}

#[derive(Debug)]
struct Known {
    key: PublicKey,
    devices: Vec<PublicKey>,
    /// Pairing links up to this one are over.
    used: u64,
}

/// The name of a computer, and who comes. None: that computer itself, whose
/// key only the sign-in shows.
type Aim = (String, Option<Who>);

#[derive(Debug, Default)]
struct State {
    /// Each computer that has been here since the start, and what it said last
    /// about its devices. A device may come back before its computer does, and
    /// then waits for it here.
    known: HashMap<String, Known>,
    coming: Vec<Aim>,
    open: HashMap<ConnectionId, Open>,
    /// New connections in this minute.
    tries: HashMap<Who, u32>,
    minute: u64,
}

impl State {
    /// False: too many in this minute.
    fn try_again(&mut self, who: Who) -> bool {
        let n = self.tries.entry(who).or_default();
        *n = n.saturating_add(1);
        *n <= who.limits().1
    }

    fn room(&self, who: Who) -> bool {
        let his = |o: &&Open| o.from == who || o.who == who;
        self.open.values().filter(his).count() < who.limits().0
    }
}

#[derive(Debug)]
pub struct Door {
    homes: Homes,
    state: Mutex<State>,
}

/// A visitor with a right token, until his key is proven or it took too long.
#[derive(Debug)]
pub struct Visit {
    door: Arc<Door>,
    aim: Aim,
}

impl Drop for Visit {
    fn drop(&mut self) {
        let mut state = self.door.state();
        if let Some(i) = state.coming.iter().position(|a| *a == self.aim) {
            state.coming.swap_remove(i);
        }
    }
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

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |n| n.as_secs())
}

/// Where a visitor is, and what he shows.
fn read(headers: &HeaderMap) -> Option<(IpAddr, Option<Token>)> {
    let from = headers.get(ADDRESS)?.to_str().ok()?.trim().parse().ok()?;
    let token = headers.get(AUTHORIZATION).and_then(|t| t.to_str().ok());
    let token = token.and_then(|t| Token::read(t.strip_prefix("Bearer ")?));
    Some((from, token))
}

impl Door {
    pub fn new(homes: Homes) -> Self {
        let state = Mutex::default();
        Self { homes, state }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Who has this token. Only what the key of the connection proves is still
    /// open.
    fn check(&self, state: &State, token: &Token, now: u64) -> Result<Aim, String> {
        let find = |home: &PublicKey| {
            let (name, known) = state.known.iter().find(|k| k.1.key == *home)?;
            self.homes.has(name).then_some((name, known))
        };
        let aim = match token {
            Token::Home { word, .. } => {
                let name = self.homes.find(word).ok_or("an unknown computer")?;
                return Ok((name, None));
            }
            Token::Device { home, device, .. } => {
                let (name, known) = find(home).ok_or("a device of an unknown computer")?;
                if !known.devices.contains(device) {
                    return Err(format!("{name}: a device that is not paired"));
                }
                (name.clone(), Some(Who::Device(*device)))
            }
            Token::Guest { home, pass } => {
                let (name, known) = find(home).ok_or("a guest of an unknown computer")?;
                if pass.until() <= known.used {
                    return Err(format!("{name}: a link that was used"));
                }
                (name.clone(), Some(Who::Guests(*home, pass.until())))
            }
        };
        let holds = token.holds(now).then_some(aim);
        holds.ok_or("a token that does not hold".into())
    }

    /// Before the relay hears of a visitor. Strangers end here.
    pub fn first(self: &Arc<Self>, headers: &HeaderMap) -> Result<Arc<Visit>, StatusCode> {
        let Some((from, token)) = read(headers) else {
            eprintln!("Refused: the web server in front has to set X-Real-IP");
            return Err(StatusCode::BAD_REQUEST);
        };
        self.visit(from, token.as_ref(), now()).map_err(|why| {
            self.log(from, &why);
            StatusCode::FORBIDDEN
        })
    }

    fn visit(
        self: &Arc<Self>,
        from: IpAddr,
        token: Option<&Token>,
        now: u64,
    ) -> Result<Arc<Visit>, String> {
        let mut state = self.state();
        if state.minute != now / 60 {
            state.minute = now / 60;
            state.tries.clear();
        }
        let at = Who::Address(network(from));
        if !state.try_again(at) || !state.room(at) {
            return Err("too much from one address".into());
        }
        if state.open.len() >= ALL {
            return Err("the server is full".into());
        }
        let aim = self.check(&state, token.ok_or("a stranger")?, now)?;
        let his = state.coming.iter().filter(|a| **a == aim).count();
        if his >= EACH || state.coming.len() >= COMING {
            return Err(format!("{}: too many at once", aim.0));
        }
        state.coming.push(aim.clone());
        let door = self.clone();
        Ok(Arc::new(Visit { door, aim }))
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
        let mut state = self.state();
        let at = Who::Address(network(from));
        if !state.room(at) || state.open.len() >= ALL {
            return Err("the server or the address is full".into());
        }
        let token = token.ok_or("a stranger")?;
        // Once more: a device may have been removed since the first look.
        let (name, who) = self.check(&state, &token, now)?;
        let who = who.unwrap_or(Who::Home(key));
        if !token.fits(&key) {
            return Err("the token of somebody else".into());
        }
        if matches!(token, Token::Home { .. }) {
            let other = |o: &Open| o.name == name && matches!(o.who, Who::Home(k) if k != key);
            if state.open.values().any(other) {
                return Err(format!("{name}: its word is in use on another computer"));
            }
        }
        if !state.try_again(who) || !state.room(who) {
            return Err(format!("{name}: too much from {}", who.what()));
        }
        if let Token::Home { devices, used, .. } = token {
            let known = Known { key, devices, used };
            state.known.insert(name.clone(), known);
        }
        let line = format!("{name}: {} is here, from {}", who.what(), short(from));
        let open = Open {
            key,
            from: at,
            who,
            name,
            since: Instant::now(),
        };
        state.open.insert(id, open);
        Ok(line)
    }

    /// Connections that have to end: of removed devices, of removed computers,
    /// of guests that stay, and of those whose link was used. With memory short
    /// also all of whoever has many: 32 MB may wait for each that hardly reads.
    pub fn over(&self, short: bool) -> Vec<(EndpointId, ConnectionId)> {
        let Ok(homes) = self.homes.load() else {
            return Vec::new();
        };
        let state = self.state();
        let ends = |o: &&Open| {
            let known = state.known.get(&o.name);
            let his = || state.open.values().filter(|p| p.who == o.who).count();
            (short && his() > FEW)
                || !homes.iter().any(|h| h.name == o.name)
                || match o.who {
                    Who::Device(d) => !known.is_some_and(|k| k.devices.contains(&d)),
                    Who::Guests(_, until) => {
                        o.since.elapsed() > PAIRING || known.is_none_or(|k| until <= k.used)
                    }
                    _ => false,
                }
        };
        let open = state.open.iter().filter(|(_, o)| ends(o));
        open.map(|(id, o)| (o.key, *id)).collect()
    }

    /// Strangers must not be able to fill the log.
    fn log(&self, from: IpAddr, why: &str) {
        let tries = self
            .state()
            .tries
            .get(&Who::Address(network(from)))
            .copied();
        if tries.unwrap_or_default() <= LINES {
            println!("Refused {}: {why}", short(from));
        }
    }
}

impl AccessControl for Door {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        // The first look has seen the same headers.
        let Some((from, token)) = read(request.headers()) else {
            return Access::Deny { reason: None };
        };
        let (id, key) = (request.connection_id(), request.endpoint_id());
        match self.admit(id, key, token, from, now()) {
            Ok(line) => println!("{line}"),
            Err(why) => {
                self.log(from, &why);
                return Access::Deny { reason: None };
            }
        }
        Access::Allow
    }

    fn on_disconnect(&self, _: EndpointId, id: ConnectionId) {
        if let Some(open) = self.state().open.remove(&id) {
            let after = open.since.elapsed().as_secs();
            println!("{}: {} is gone after {after} s", open.name, open.who.what());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        homes::scratch,
        pass::{Pass, SHORT},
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
        door: Arc<Door>,
        word: String,
        home: SecretKey,
    }

    impl Case {
        fn new() -> Self {
            let homes = scratch();
            let word = homes.add("Home").unwrap();
            Self {
                door: Arc::new(Door::new(homes)),
                word,
                home: SecretKey::generate(),
            }
        }

        /// Both looks, one after the other.
        fn come(&self, key: PublicKey, token: Token, from: &str) -> Result<ConnectionId, String> {
            self.come_at(key, token, from, NOW)
        }

        fn come_at(
            &self,
            key: PublicKey,
            token: Token,
            from: &str,
            now: u64,
        ) -> Result<ConnectionId, String> {
            let (id, at) = (id(), from.parse().unwrap());
            let _visit = self.door.visit(at, Some(&token), now)?;
            let line = self.door.admit(id, key, Some(token), at, now)?;
            assert!(!line.contains(from));
            Ok(id)
        }

        fn is_here(&self, devices: &[&SecretKey]) -> Result<ConnectionId, String> {
            self.is_here_after(devices, 0)
        }

        fn is_here_after(&self, devices: &[&SecretKey], used: u64) -> Result<ConnectionId, String> {
            let token = Token::Home {
                word: self.word.clone(),
                devices: devices.iter().map(|d| d.public()).collect(),
                used,
            };
            self.come(self.home.public(), token, "198.51.100.7")
        }

        fn device(&self, device: &SecretKey, from: &str) -> Result<ConnectionId, String> {
            let session = SecretKey::generate().public();
            let token = Token::device(device, session, self.home.public());
            self.come(session, token, from)
        }

        fn guest(&self, by: &SecretKey, now: u64) -> Token {
            Token::Guest {
                home: self.home.public(),
                pass: Pass::sign(by, now + SHORT),
            }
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
        let (device, anybody) = (SecretKey::generate(), SecretKey::generate());
        // Before its computer is here nobody knows a device.
        assert!(c.device(&device, "203.0.113.5").is_err());
        let computer = c.is_here(&[&device]).unwrap();
        c.device(&device, "203.0.113.5").unwrap();
        assert!(c.device(&anybody, "203.0.113.5").is_err());
        let guest = c.guest(&c.home, NOW);
        c.come(anybody.public(), guest, "203.0.113.9").unwrap();
        // Somebody who makes himself a computer, a word, a pass, or has a
        // device's token without the key of that connection.
        let word = |word: &str| Token::Home {
            word: word.into(),
            devices: vec![anybody.public()],
            used: 0,
        };
        for token in [
            word(&"x".repeat(24)),
            word(&c.word),
            c.guest(&anybody, NOW),
            c.guest(&c.home, NOW - 3600),
            Token::device(&device, device.public(), c.home.public()),
        ] {
            assert!(c.come(anybody.public(), token, "203.0.113.9").is_err());
        }
        assert!(c.door.visit("::1".parse().unwrap(), None, NOW).is_err());
        // It is away for a moment: its devices may wait for it here.
        c.door.on_disconnect(c.home.public(), computer);
        c.device(&device, "203.0.113.5").unwrap();
        // Set up anew: the old devices have no computer any more.
        c.come(anybody.public(), word(&c.word), "203.0.113.9")
            .unwrap();
        assert!(c.device(&device, "203.0.113.5").is_err());
    }

    #[test]
    fn who_is_removed_is_out_at_once() {
        let c = Case::new();
        let (gone, stays) = (SecretKey::generate(), SecretKey::generate());
        let first = c.is_here(&[&gone, &stays]).unwrap();
        let open = c.device(&gone, "203.0.113.5").unwrap();
        c.device(&stays, "203.0.113.5").unwrap();
        assert!(c.door.over(false).is_empty());
        // The computer comes with a new list, then goes away for good.
        let second = c.is_here(&[&stays]).unwrap();
        for id in [first, second] {
            c.door.on_disconnect(c.home.public(), id);
        }
        let over: Vec<_> = c.door.over(false).iter().map(|o| o.1).collect();
        assert_eq!(over, [open]);
        assert!(c.device(&gone, "203.0.113.5").is_err());
        let new = c.device(&stays, "203.0.113.5").unwrap();
        // The computer itself is removed here.
        c.door.homes.remove("Home").unwrap();
        assert!(c.device(&stays, "203.0.113.5").is_err());
        assert!(c.door.over(false).iter().any(|o| o.1 == new));
    }

    #[test]
    fn everybody_has_limits() {
        let c = Case::new();
        let (one, two) = (SecretKey::generate(), SecretKey::generate());
        c.is_here(&[&one, &two]).unwrap();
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
        let from: IpAddr = "2001:db8::7".parse().unwrap();
        let try_it = |now| c.door.visit(from, None, now).unwrap_err();
        for _ in 0..tries {
            assert!(try_it(NOW).contains("stranger"));
        }
        assert!(try_it(NOW).contains("too much"));
        assert!(try_it(NOW + 60).contains("stranger"));
    }

    #[test]
    fn sign_ins_that_hang_keep_only_their_own_kind_out() {
        let c = Case::new();
        let (slow, owner) = (SecretKey::generate(), SecretKey::generate());
        c.is_here(&[&slow, &owner]).unwrap();
        let from = "203.0.113.5".parse().unwrap();
        let visit = |by: &SecretKey| {
            let session = SecretKey::generate().public();
            let token = Token::device(by, session, c.home.public());
            c.door.visit(from, Some(&token), NOW)
        };
        let mut hang: Vec<_> = (0..EACH).map(|_| visit(&slow).unwrap()).collect();
        assert!(visit(&slow).is_err());
        c.device(&owner, "203.0.113.5").unwrap();
        hang.pop();
        visit(&slow).unwrap();
    }

    #[test]
    fn one_device_does_not_shut_out_the_others() {
        let c = Case::new();
        let (hostile, gone, owner) = (
            SecretKey::generate(),
            SecretKey::generate(),
            SecretKey::generate(),
        );
        c.is_here(&[&hostile, &owner]).unwrap();
        for n in 0..2000 {
            // Many addresses, so that none has too many.
            let from = format!("203.0.113.{}", n % 20);
            let _ = c.device(&hostile, &from);
            let _ = c.device(&gone, &from);
        }
        c.device(&owner, "198.51.100.9").unwrap();
    }

    #[test]
    fn an_old_link_does_not_keep_new_guests_away() {
        let c = Case::new();
        c.is_here(&[]).unwrap();
        let key = || SecretKey::generate().public();
        let old = || c.guest(&c.home, NOW);
        for _ in 0..4 {
            c.come(key(), old(), "203.0.113.5").unwrap();
        }
        assert!(c.come(key(), old(), "203.0.113.6").is_err());
        // A minute later the owner shows a new link.
        let new = c.guest(&c.home, NOW + 60);
        c.come_at(key(), new, "203.0.113.5", NOW + 60).unwrap();
        assert!(c.door.over(false).is_empty());
        let begin = Instant::now().checked_sub(PAIRING * 2).unwrap();
        for open in c.door.state().open.values_mut() {
            open.since = begin;
        }
        assert_eq!(c.door.over(false).len(), 5);
    }

    #[test]
    fn a_full_server_takes_nobody_until_somebody_goes() {
        let c = Case::new();
        let all: Vec<_> = (0..=ALL / 32).map(|_| SecretKey::generate()).collect();
        c.is_here(&all.iter().collect::<Vec<_>>()).unwrap();
        let mut open = Vec::new();
        for (n, device) in all.iter().enumerate() {
            let from = format!("203.0.113.{n}");
            open.extend((0..32).map_while(|_| c.device(device, &from).ok()));
        }
        assert_eq!(open.len() + 1, ALL);
        let one = |from| c.device(&all[0], from);
        assert!(one("198.51.100.9").unwrap_err().contains("full"));
        c.door.on_disconnect(c.home.public(), open[0]);
        one("198.51.100.9").unwrap();
    }

    #[test]
    fn short_memory_ends_whoever_has_many_and_nobody_else() {
        let c = Case::new();
        let [greedy, usual] = [0; 2].map(|_| SecretKey::generate());
        let home = c.is_here(&[&greedy, &usual]).unwrap();
        let open = |device, n| -> Vec<_> {
            let come = |_| c.device(device, "203.0.113.5").unwrap();
            (0..n).map(come).collect()
        };
        let (many, few) = (open(&greedy, FEW + 1), open(&usual, FEW));
        assert!(c.door.over(false).is_empty());
        let over: Vec<_> = c.door.over(true).iter().map(|o| o.1).collect();
        assert!(many.iter().all(|id| over.contains(id)));
        assert!(!over.contains(&home) && !few.iter().any(|id| over.contains(id)));
    }

    #[test]
    fn a_used_link_is_over_also_with_clocks_that_differ() {
        // The computer's clock against ours.
        for ahead in [-600, 0, 900] {
            let c = Case::new();
            let home = NOW.checked_add_signed(ahead).unwrap();
            c.is_here(&[]).unwrap();
            let come = |made: u64| {
                let key = SecretKey::generate().public();
                c.come(key, c.guest(&c.home, made), "203.0.113.5")
            };
            let (old, used) = (come(home - 60).unwrap(), come(home).unwrap());
            let new = come(home + 1).unwrap();
            let device = SecretKey::generate();
            c.is_here_after(&[&device], home + SHORT).unwrap();
            let over: Vec<_> = c.door.over(false).iter().map(|o| o.1).collect();
            assert!(over.len() == 2 && over.contains(&old) && over.contains(&used));
            assert!(!over.contains(&new));
            for made in [home - 60, home] {
                assert!(come(made).unwrap_err().contains("was used"));
            }
            // The next link, in the same second or later.
            come(home + 1).unwrap();
            come(home + 60).unwrap();
        }
    }

    #[test]
    fn the_log_has_no_full_address() {
        assert_eq!(short("203.0.113.77".parse().unwrap()), "203.0.113.x");
        assert_eq!(short("2001:db8:1:2::3".parse().unwrap()), "2001:db8:1::x");
    }
}
