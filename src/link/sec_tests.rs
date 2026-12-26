//! What strangers, guests and removed devices can do to the far computer and
//! to the viewer. The names in brackets are those of the security review of
//! 26 December 2026. Memory is measured for the whole process, attacker and
//! meeting server included, so they run one at a time.
use super::{
    ALPN,
    carry::Session,
    dial::{ANSWER, Far, OK, UNKNOWN},
    gate,
    hello::{Kind, hello},
    keys, list,
    net::{self, AGAIN, Net},
    now,
    pair::{self, Link, SECRET},
    pass::{Pass, SHORT, Token},
    resume::{HEAD, MOST, PIECE, Side},
    settings::Settings,
    target::Target,
    tests::{Door, desk, scratch, session, talk},
    way,
};
use anyhow::Result;
use iroh::{
    Endpoint, EndpointAddr, RelayMode,
    endpoint::{Connection, presets},
};
use iroh_base::SecretKey;
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    time::{sleep, timeout},
};

/// UDP ports that this process has open.
fn ports() -> HashSet<u16> {
    let mine: HashSet<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .flatten()
        .filter_map(|f| std::fs::read_link(f.path()).ok())
        .filter_map(|l| {
            Some(
                l.to_str()?
                    .strip_prefix("socket:[")?
                    .trim_end_matches(']')
                    .into(),
            )
        })
        .collect();
    let text = std::fs::read_to_string("/proc/self/net/udp").unwrap();
    let port = |l: &str| {
        let f: Vec<_> = l.split_whitespace().collect();
        mine.contains(f[9])
            .then(|| u16::from_str_radix(f[1].rsplit(':').next()?, 16).ok())?
    };
    text.lines().skip(1).filter_map(port).collect()
}

fn memory() -> usize {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find(|l| l.starts_with("VmRSS")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<usize>()
        .unwrap()
        / 1024
}

struct Home {
    folder: PathBuf,
    key: SecretKey,
    server: String,
    /// Where a stranger on the internet or in the same network finds it.
    at: SocketAddr,
    _relay: Option<Server>,
}

impl Home {
    async fn new() -> Result<Self> {
        let mut config = ServerConfig::default();
        let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
        relay.access = Arc::new(Door::default());
        config.relay = Some(relay);
        let relay = Server::spawn(config).await?;
        let server = format!("http://{}/", relay.http_addr().unwrap());
        let mut home = Self::at(server, "word".into()).await?;
        home._relay = Some(relay);
        Ok(home)
    }

    /// Meets at a server that runs already.
    async fn at(server: String, word: String) -> Result<Self> {
        let folder = scratch();
        let before = ports();
        let settings = Settings {
            server: server.clone(),
            udp: false,
            word,
            to: Target::Port(desk().await?),
            name: "Home".into(),
        };
        tokio::spawn(gate::run(folder.clone(), settings));
        sleep(Duration::from_millis(500)).await;
        let port = *ports().difference(&before).next().unwrap();
        Ok(Self {
            key: keys::key(&folder.join("computer.key"))?,
            folder,
            server,
            at: (Ipv4Addr::LOCALHOST, port).into(),
            _relay: None,
        })
    }

    /// A device on the list.
    async fn device(&self, name: &str) -> Result<(Far, SecretKey)> {
        let device = SecretKey::generate();
        list::add(&self.folder, device.public(), name)?;
        // Until the meeting server knows.
        sleep(Duration::from_millis(1500)).await;
        Ok((self.far(), device))
    }

    fn far(&self) -> Far {
        Far {
            home: self.key.public(),
            server: self.server.clone(),
            udp: false,
        }
    }

    /// Somebody with a link of this computer that may be used up.
    async fn guest(&self) -> Result<Endpoint> {
        self.guest_with(Pass::sign(&self.key, now() + SHORT)).await
    }

    async fn guest_with(&self, pass: Pass) -> Result<Endpoint> {
        let who = || {
            let home = self.key.public();
            (SecretKey::generate(), Token::Guest { home, pass })
        };
        let net = Net::new(&self.server, false)?;
        Ok(timeout(Duration::from_secs(5), net.meet(|| AGAIN, who)).await?)
    }

    fn link(&self) -> Result<Link> {
        let (secret, pass) = pair::offer(&self.folder, &self.key)?;
        Ok(Link {
            home: self.key.public(),
            secret,
            pass,
            server: self.server.clone(),
            udp: false,
            name: "Home".into(),
        })
    }

    async fn dial(&self, e: &Endpoint) -> Result<Connection> {
        let to = Net::new(&self.server, false)?.address(self.key.public());
        Ok(timeout(Duration::from_secs(5), e.connect(to, ALPN)).await??)
    }

    fn direct(&self) -> EndpointAddr {
        EndpointAddr::new(self.key.public()).with_ip_addr(self.at)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Somebody with a UDP socket and nothing else.
async fn stranger() -> Result<Endpoint> {
    let e = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
    Ok(e.bind().await?)
}

async fn works(far: &Far, device: &SecretKey) -> Result<Duration> {
    let begin = Instant::now();
    let (mut line, end, _told) = session(far, device);
    let end = async { talk(&mut line, 1000).await.map(|()| end.abort()) }.await;
    end.map(|()| begin.elapsed())
}

#[tokio::test(flavor = "multi_thread")]
async fn silent_datagrams_keep_no_device_out() -> Result<()> {
    let home = Home::new().await?;
    let (far, device) = home.device("Laptop").await?;
    // First datagrams of connections, never answered and with no key of ours.
    let e = stranger().await?;
    let trap = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let to = EndpointAddr::new(home.key.public()).with_ip_addr(trap.local_addr()?);
    let mut first = Vec::new();
    let mut b = [0; 2000];
    for _ in 0..16 * 5 {
        let (e, to) = (e.clone(), to.clone());
        let one = tokio::spawn(async move { e.connect(to, ALPN).await.map(drop) });
        let n = trap.recv_from(&mut b).await?.0;
        first.push(b[..n].to_vec());
        one.abort();
        while trap.try_recv_from(&mut b).is_ok() {}
    }
    let ids: HashSet<_> = first
        .iter()
        .map(|d| (d[0] >> 4, d.len(), d[6..14].to_vec()))
        .collect();
    println!(
        "{} different first datagrams, like {:?}",
        ids.len(),
        ids.iter().next()
    );
    let at = home.at;
    let flood = tokio::spawn(async move {
        for sixteen in first.chunks(16) {
            for one in sixteen {
                // A new socket each time: any address would do.
                let from = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                from.send_to(one, at).await?;
            }
            sleep(Duration::from_secs(1)).await;
        }
        anyhow::Ok(())
    });
    sleep(Duration::from_millis(500)).await;
    let during = works(&far, &device).await;
    println!("during 16 datagrams a second: {during:?}");
    flood.abort();
    during.map(drop)
}

/// Every device comes through the meeting server first.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_at_the_open_port_gets_no_answer() -> Result<()> {
    let home = Home::new().await?;
    let e = stranger().await?;
    let end = timeout(Duration::from_secs(3), e.connect(home.direct(), ALPN)).await;
    assert!(end.is_err(), "{end:?}");
    Ok(())
}

/// Guests that dial several times at once. A later one of the same endpoint
/// would go straight to the open port, where nobody answers.
async fn crowd(home: &Home, guests: usize, each: usize) -> Result<Vec<(Endpoint, Connection)>> {
    let mut all = Vec::new();
    for _ in 0..guests {
        let e = home.guest().await?;
        let dials = futures_util::future::join_all((0..each).map(|_| home.dial(&e)));
        let his: Vec<_> = dials.await.into_iter().flatten().collect();
        assert!(his.len() <= gate::EACH, "{}", his.len());
        all.extend(his.into_iter().map(|c| (e.clone(), c)));
    }
    Ok(all)
}

/// (H1) As many as fit, each with as much as it may send.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_fills_no_memory() -> Result<()> {
    let home = Home::new().await?;
    let before = memory();
    let crowd = crowd(&home, 6, gate::EACH).await?;
    let mut all = tokio::task::JoinSet::new();
    let mut lines = Vec::new();
    for (_, c) in &crowd {
        // Never says who it is: the first message stays unfinished.
        let (mut tx, rx) = c.open_bi().await?;
        tx.write_all(b"B").await?;
        lines.push((tx, rx));
        for i in 0..100 {
            let c = c.clone();
            all.spawn(async move {
                let (mut tx, _rx) = match i % 2 {
                    0 => (c.open_uni().await?, None),
                    _ => c.open_bi().await.map(|(tx, rx)| (tx, Some(rx)))?,
                };
                tx.write_all(&[7; 50_000]).await?;
                sleep(Duration::from_secs(60)).await;
                anyhow::Ok(())
            });
        }
    }
    let open = || {
        let open = crowd.iter().filter(|c| c.1.close_reason().is_none());
        open.count()
    };
    let begin = open();
    let mut most = 0;
    for _ in 0..60 {
        sleep(Duration::from_millis(100)).await;
        most = most.max(memory().saturating_sub(before));
    }
    println!("{begin} unproven connections, both ends of them: {most} MB");
    assert!(begin == gate::UNPROVEN && most < 32, "{begin}, {most} MB");
    // None of them stays.
    sleep(Duration::from_secs(5)).await;
    assert_eq!(open(), 0);
    Ok(())
}

async fn pairing(c: &Connection, e: &Endpoint, home: &Home, more: &[u8]) -> Result<()> {
    let first = hello(
        Kind::Pair,
        &SecretKey::generate(),
        &e.id(),
        &home.key.public(),
        more,
    );
    let (mut tx, rx) = c.open_bi().await?;
    tx.write_all(&first).await?;
    tokio::spawn(async move {
        sleep(Duration::from_secs(30)).await;
        drop((tx, rx));
    });
    Ok(())
}

/// (M1)
#[tokio::test(flavor = "multi_thread")]
async fn guests_count_as_unproven() -> Result<()> {
    let home = Home::new().await?;
    let all = crowd(&home, 8, gate::EACH + 1).await?;
    for (e, c) in &all {
        let _ = pairing(c, e, &home, &[]).await;
    }
    sleep(Duration::from_millis(500)).await;
    let open = all.iter().filter(|c| c.1.close_reason().is_none()).count();
    println!("{open} connections of 8 guests at a time, with no link shown");
    assert!((gate::EACH..=gate::UNPROVEN).contains(&open));
    Ok(())
}

/// (M2)
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_cannot_end_a_link() -> Result<()> {
    let home = Home::new().await?;
    let link = home.link()?;
    let e = home.guest().await?;
    let begin = Instant::now();
    for _ in 0..6 {
        let c = home.dial(&e).await?;
        pairing(&c, &e, &home, &[0; SECRET + 1]).await?;
        c.closed().await;
    }
    assert!(begin.elapsed() > Duration::from_secs(12), "not slow");
    let end = way::pair(&link, &SecretKey::generate(), "Laptop").await;
    println!("the owner's own device: {end:?}");
    assert_eq!(end?, "Home");
    // Once is all, also for whoever saw it.
    assert!(
        way::pair(&link, &SecretKey::generate(), "Thief")
            .await
            .is_err()
    );
    Ok(())
}

/// A guest who says he is a device.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_gets_no_session() -> Result<()> {
    let home = Home::new().await?;
    let e = home.guest().await?;
    let c = home.dial(&e).await?;
    let me = SecretKey::generate();
    let what = hello(
        Kind::Session,
        &me,
        &e.id(),
        &home.key.public(),
        &opening(false, [1; 16], 1, 0),
    );
    let end = way::ask::<ANSWER>(&c, &what).await.unwrap_err();
    assert!(end.is::<way::No>(), "{end:#}");
    Ok(())
}

/// Whoever saw a link that was used learns nothing more with it. `sec` runs
/// it with our own meeting server.
pub async fn a_used_link_is_over(server: String, word: String) -> Result<()> {
    let home = Home::at(server, word).await?;
    // The second time the list of devices stays as it is.
    let device = SecretKey::generate();
    for _ in 0..2 {
        let link = home.link()?;
        let e = home.guest_with(link.pass).await?;
        let c = home.dial(&e).await?;
        let begin = Instant::now();
        way::pair(&link, &device, "Laptop").await?;
        timeout(Duration::from_secs(6), c.closed()).await?;
        println!(
            "the other guest lost the computer after {:?}",
            begin.elapsed()
        );
        while net::met(&e) {
            assert!(begin.elapsed() < Duration::from_secs(6));
            sleep(Duration::from_millis(20)).await;
        }
        println!("and the meeting server after {:?}", begin.elapsed());
        let (dial, meet) = tokio::join!(home.dial(&e), home.guest_with(link.pass));
        assert!(dial.is_err() && meet.is_err());
    }
    assert_eq!(list::load(&home.folder)?.len(), 1);
    println!("the device: {:?}", works(&home.far(), &device).await?);
    Ok(())
}

/// (M3) Pairs, works, is removed, and is nobody from then on. `sec` runs it
/// with our own meeting server.
pub async fn removed_is_out(server: String, word: String) -> Result<()> {
    let home = Home::at(server, word).await?;
    let (far, device) = home.device("Laptop").await?;
    let (_, other) = home.device("Phone").await?;
    println!("a session takes {:?}", works(&far, &device).await?);
    let (mut line, end, _) = session(&far, &device);
    talk(&mut line, 1000).await?;
    // It also has a connection to the meeting server alone.
    let net = Net::new(&home.server, false)?;
    let (e, _) = way::meet(&net, &far, &device, Duration::from_secs(5)).await?;
    assert!(net::met(&e));

    let begin = Instant::now();
    assert!(list::remove(&home.folder, "laptop")?);
    let end = timeout(Duration::from_secs(3), end).await??;
    println!("removed: {} after {:?}", end.unwrap_err(), begin.elapsed());
    while net::met(&e) {
        assert!(begin.elapsed() < Duration::from_secs(5));
        sleep(Duration::from_millis(20)).await;
    }
    println!("out of the meeting server after {:?}", begin.elapsed());
    let (dial, meet) = tokio::join!(
        home.dial(&e),
        way::meet(&net, &far, &device, Duration::from_secs(5))
    );
    assert!(dial.is_err() && meet.is_err());
    println!("the other device: {:?}", works(&far, &other).await?);
    Ok(())
}

/// What a device says after its first message.
fn opening(again: bool, id: [u8; 16], attempt: u32, got: u64) -> Vec<u8> {
    let parts = [
        &[u8::from(again)][..],
        &id,
        &attempt.to_be_bytes(),
        &got.to_be_bytes(),
    ];
    parts.concat()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_belongs_to_one_device() -> Result<()> {
    let home = Home::new().await?;
    let (far, one) = home.device("One").await?;
    let (far2, two) = home.device("Two").await?;
    let net = Net::new(&home.server, false)?;
    let say = async |far: &Far, device: &SecretKey, what: Vec<u8>| {
        let (e, key) = way::meet(&net, far, device, Duration::from_secs(5)).await?;
        let c = way::connect(&e, &net, far.home, Duration::from_secs(5)).await?;
        let first = hello(Kind::Session, device, &key, &far.home, &what);
        let answer = way::ask::<ANSWER>(&c, &first).await;
        anyhow::Ok((e, c, answer))
    };
    let id = [9; 16];
    let (_e, c, first) = say(&far, &one, opening(false, id, 1, 0)).await?;
    let (_tx, _rx, answer) = first?;
    assert_eq!(answer[0], OK);
    for again in [true, false] {
        let (_e, _c, other) = say(&far2, &two, opening(again, id, 99, 0)).await?;
        assert_eq!(other?.2[0], UNKNOWN);
    }
    // The same number again, and one that was never sent.
    for (attempt, got) in [(1, 0), (0, 0), (2, 1), (3, u64::MAX)] {
        let (_e, _c, late) = say(&far, &one, opening(true, id, attempt, got)).await?;
        assert!(late.is_err(), "{attempt} {got}");
    }
    let _ = c;
    let (_e, _c, right) = say(&far, &one, opening(true, id, 4, 0)).await?;
    assert_eq!(right?.2[0], OK);
    Ok(())
}

#[test]
fn a_hostile_end_breaks_nothing_and_fills_little() {
    for _ in 0..3000 {
        let mut side = Side::new();
        let mut out = Vec::new();
        let mut last = 0u64;
        for _ in 0..300 {
            let near = last.wrapping_add(rand::random::<u64>() % 5).wrapping_sub(2);
            let place = match rand::random::<u8>() % 4 {
                0 => rand::random(),
                1 => u64::MAX,
                _ => near,
            };
            let mut head = [0; HEAD];
            head[0] = rand::random::<u8>() % 7;
            head[1..9].copy_from_slice(&place.to_be_bytes());
            let n = if head[0] == 1 {
                rand::random::<u16>() % 9000
            } else {
                0
            };
            head[9..].copy_from_slice(&n.to_be_bytes());
            if let Ok(n) = Side::length(&head) {
                assert!(n <= PIECE);
                let _ = side.read(&head, &vec![0; n]);
            }
            match rand::random::<u8>() % 8 {
                0 => side.push(&[1; 100]),
                1 => drop(side.take(5000)),
                2 => drop(side.resume(place)),
                3 if rand::random::<u8>() < 9 => side.end(),
                _ => {
                    out.clear();
                    side.write(&mut out);
                }
            }
            last = side.got();
        }
        drop(side.take(usize::MAX));
    }
    assert!(MOST == 4 << 20 && size_of::<Session>() < 1000);
}

/// (L1) RUSTSEC-2026-0524. Only who sees the first datagram can do this: the
/// meeting server, or the line when a device dials over plain UDP.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_retry_token_does_no_harm() -> Result<()> {
    for token in [20, 1000, 1090, 1100, 1110, 1120, 1130, 1140, 1150, 1300] {
        retry(token).await?;
    }
    Ok(())
}

async fn retry(token: usize) -> Result<()> {
    use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let trap = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let e = stranger().await?;
    let to = EndpointAddr::new(SecretKey::generate().public()).with_ip_addr(trap.local_addr()?);
    let dial = tokio::spawn(async move { e.connect(to, ALPN).await.map(drop) });
    let mut b = [0; 2000];
    let (_, from) = trap.recv_from(&mut b).await?;
    let dst = &b[6..6 + b[5] as usize];
    let at = 6 + dst.len();
    let src = &b[at + 1..at + 1 + b[at] as usize];
    let mut retry = vec![0xf0];
    retry.extend(&b[1..5]);
    retry.push(src.len() as u8);
    retry.extend(src);
    retry.push(8);
    retry.extend([5; 8]);
    retry.extend(vec![7; token]);
    let key = [
        0xbe, 0x0c, 0x69, 0x0b, 0x9f, 0x66, 0x57, 0x5a, 0x1d, 0x76, 0x6b, 0x54, 0xe3, 0x68, 0xc8,
        0x4e,
    ];
    let nonce = [
        0x46, 0x15, 0x99, 0xd3, 0x5d, 0x63, 0x2b, 0xf2, 0x23, 0x98, 0x25, 0xbb,
    ];
    let all = [&[dst.len() as u8][..], dst, &retry].concat();
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).unwrap());
    let nonce = Nonce::assume_unique_for_key(nonce);
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(all), &mut [])
        .unwrap();
    retry.extend(tag.as_ref());
    trap.send_to(&retry, from).await?;
    let end = timeout(Duration::from_secs(1), dial).await;
    println!(
        "{token}: dialling ends with {end:?}, memory {} MB",
        memory()
    );
    assert!(!matches!(end, Ok(Err(_))), "a panic");
    // Still sending as it should: small, or nothing.
    while let Ok(n) = trap.try_recv_from(&mut b) {
        println!("then {} bytes", n.0);
    }
    Ok(())
}
