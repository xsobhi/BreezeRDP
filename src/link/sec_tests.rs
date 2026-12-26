//! Security review of 26 December 2026. Tests marked `ignore` say what should
//! hold and does not yet; the name in the mark is the finding. Run each alone:
//! cargo test sec_tests::NAME -- --ignored --nocapture
use super::{
    ALPN,
    carry::Session,
    dial::{ANSWER, Far, OK, UNKNOWN},
    gate,
    hello::{Kind, hello},
    keys, list,
    net::Net,
    now,
    pair::{self, Link, SECRET},
    pass::Pass,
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
use tokio::{net::UdpSocket, time::sleep};

/// UDP ports that this process has open.
fn ports() -> HashSet<u16> {
    let mine: HashSet<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .flatten()
        .filter_map(|f| std::fs::read_link(f.path()).ok())
        .filter_map(|l| Some(l.to_str()?.strip_prefix("socket:[")?.trim_end_matches(']').into()))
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
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
}

struct Home {
    folder: PathBuf,
    key: SecretKey,
    server: String,
    /// Where a stranger on the internet or in the same network finds it.
    at: SocketAddr,
    _relay: Server,
}

impl Home {
    async fn new() -> Result<Self> {
        let mut config = ServerConfig::default();
        let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
        relay.access = Arc::new(Door);
        config.relay = Some(relay);
        let relay = Server::spawn(config).await?;
        let server = format!("http://{}/", relay.http_addr().unwrap());
        let folder = scratch();
        let before = ports();
        let settings = Settings {
            server: server.clone(),
            udp: false,
            word: "word".into(),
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
            _relay: relay,
        })
    }

    /// A device on the list.
    async fn device(&self, name: &str) -> Result<(Far, SecretKey)> {
        let device = SecretKey::generate();
        list::add(&self.folder, device.public(), name)?;
        sleep(Duration::from_millis(700)).await;
        Ok((self.far(&device), device))
    }

    fn far(&self, device: &SecretKey) -> Far {
        Far {
            home: self.key.public(),
            server: self.server.clone(),
            udp: false,
            pass: Pass::sign(&self.key, Some(&device.public()), now()),
        }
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
#[ignore = "H1: 16 datagrams nobody has to answer for take all places for 10 s"]
async fn silent_datagrams_keep_no_device_out() -> Result<()> {
    let home = Home::new().await?;
    let (far, device) = home.device("Laptop").await?;
    // First datagrams of connections, never answered and with no key of ours.
    let e = stranger().await?;
    let trap = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let to = EndpointAddr::new(home.key.public()).with_ip_addr(trap.local_addr()?);
    let mut first = Vec::new();
    let mut b = [0; 2000];
    for _ in 0..16 * 25 {
        let (e, to) = (e.clone(), to.clone());
        let one = tokio::spawn(async move { e.connect(to, ALPN).await.map(drop) });
        let n = trap.recv_from(&mut b).await?.0;
        first.push(b[..n].to_vec());
        one.abort();
        while trap.try_recv_from(&mut b).is_ok() {}
    }
    let ids: HashSet<_> = first.iter().map(|d| (d[0] >> 4, d.len(), d[6..14].to_vec())).collect();
    println!("{} different first datagrams, like {:?}", ids.len(), ids.iter().next());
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
    sleep(Duration::from_secs(12)).await;
    println!("12 s after the last one: {:?}", works(&far, &device).await);
    during.map(drop)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "H2: a stranger makes the computer keep 250 MB for each connection"]
async fn a_stranger_fills_no_memory() -> Result<()> {
    let home = Home::new().await?;
    let e = stranger().await?;
    let c = e.connect(home.direct(), ALPN).await?;
    // Never says who it is: the first message stays unfinished.
    let (mut tx, _rx) = c.open_bi().await?;
    tx.write_all(b"B").await?;
    let before = memory();
    let piece = Arc::new(vec![7; 1_200_000]);
    let mut all = tokio::task::JoinSet::new();
    for i in 0..199 {
        let (c, piece) = (c.clone(), piece.clone());
        all.spawn(async move {
            let mut tx = match i % 2 {
                0 => c.open_uni().await?,
                _ => c.open_bi().await?.0,
            };
            tx.write_all(&piece).await?;
            sleep(Duration::from_secs(60)).await;
            anyhow::Ok(())
        });
    }
    let mut most = 0;
    for _ in 0..90 {
        sleep(Duration::from_millis(100)).await;
        most = most.max(memory().saturating_sub(before));
    }
    println!("one unproven connection: {most} MB more after 9 s, sent {}", c.stats().udp_tx.bytes);
    assert!(most < 40, "{most} MB");
    Ok(())
}

async fn pairing(c: &Connection, e: &Endpoint, home: &Home, more: &[u8]) -> Result<()> {
    let first = hello(Kind::Pair, &SecretKey::generate(), &e.id(), &home.key.public(), more);
    let (mut tx, rx) = c.open_bi().await?;
    tx.write_all(&first).await?;
    tokio::spawn(async move {
        sleep(Duration::from_secs(30)).await;
        drop((tx, rx));
    });
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "M1: whoever says `pair` is not counted any more"]
async fn guests_count_as_unproven() -> Result<()> {
    let home = Home::new().await?;
    let e = stranger().await?;
    let mut all = Vec::new();
    for _ in 0..80 {
        let c = e.connect(home.direct(), ALPN).await?;
        pairing(&c, &e, &home, &[]).await?;
        all.push(c);
    }
    let open = all.iter().filter(|c| c.close_reason().is_none()).count();
    println!("{open} connections of one stranger at a time, with no link shown");
    assert!(open <= gate::UNPROVEN);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "M2: five wrong tries of anybody end the owner's link"]
async fn a_stranger_cannot_end_a_link() -> Result<()> {
    let home = Home::new().await?;
    let link = Link {
        home: home.key.public(),
        secret: pair::offer(&home.folder)?,
        pass: Pass::sign(&home.key, None, now()),
        server: home.server.clone(),
        udp: false,
        name: "Home".into(),
    };
    let e = stranger().await?;
    for _ in 0..5 {
        let c = e.connect(home.direct(), ALPN).await?;
        pairing(&c, &e, &home, &[0; SECRET + 1]).await?;
        c.closed().await;
    }
    let end = way::pair(&link, &SecretKey::generate(), "Laptop").await;
    println!("the owner's own device: {end:?}");
    end.map(drop)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "M3: a removed device still learns the computer's addresses"]
async fn nobody_unproven_learns_the_addresses() -> Result<()> {
    let home = Home::new().await?;
    // Not on the list, only a pass for the meeting server from long ago.
    let gone = SecretKey::generate();
    let (far, net) = (home.far(&gone), Net::new(&home.server, false)?);
    let (e, _) = way::meet(&net, &far, &gone, Duration::from_secs(5)).await?;
    let c = way::connect(&e, &net, far.home, Duration::from_secs(5)).await?;
    let mut seen = HashSet::new();
    for _ in 0..80 {
        sleep(Duration::from_millis(100)).await;
        for p in c.paths().iter().filter(|p| !p.is_relay()) {
            seen.insert(format!("{:?}", p.remote_addr()));
        }
    }
    println!("without a word it was told {} addresses that work: {seen:?}", seen.len());
    assert!(seen.is_empty());
    Ok(())
}

/// What a device says after its first message.
fn opening(again: bool, id: [u8; 16], attempt: u32, got: u64) -> Vec<u8> {
    let parts = [&[u8::from(again)][..], &id, &attempt.to_be_bytes(), &got.to_be_bytes()];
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
            let n = if head[0] == 1 { rand::random::<u16>() % 9000 } else { 0 };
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

/// RUSTSEC-2026-0524, with noq. Only who sees the first datagram can do this:
/// the meeting server, or the line when a device dials over plain UDP.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "L1: a long Retry token breaks the end that dials"]
async fn a_long_retry_token_does_no_harm() -> Result<()> {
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
    let token = std::env::var("TOKEN").map_or(1300, |t| t.parse().unwrap());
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
    let tag = key.seal_in_place_separate_tag(nonce, Aad::from(all), &mut []).unwrap();
    retry.extend(tag.as_ref());
    trap.send_to(&retry, from).await?;
    let end = tokio::time::timeout(Duration::from_secs(5), dial).await;
    println!("dialling ends with {end:?}, memory {} MB", memory());
    assert!(!matches!(end, Ok(Err(_))), "a panic");
    // Still sending as it should: small, or nothing.
    while let Ok(n) = trap.try_recv_from(&mut b) {
        println!("then {} bytes", n.0);
    }
    Ok(())
}
