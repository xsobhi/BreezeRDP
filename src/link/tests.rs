//! Both ends and a meeting server in one process: pairing, a session, and how
//! access ends.
use super::{
    dial::{self, Far, State},
    gate, keys, list,
    pair::{self, Link},
    pass::{Pass, Token},
    settings::Settings,
    target::Target,
    way::{self, No},
};
use anyhow::Result;
use iroh_base::SecretKey;
use iroh_relay::server::{Access, AccessControl, ClientRequest, RelayConfig, Server, ServerConfig};
use std::{net::Ipv4Addr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, split},
    net::TcpListener,
    sync::watch,
    time::timeout,
};

pub fn scratch() -> PathBuf {
    std::env::temp_dir().join(format!("breezerdp-link-{:x}", rand::random::<u64>()))
}

pub fn link(name: &str) -> Link {
    let home = SecretKey::from_bytes(&[1; 32]);
    Link {
        home: home.public(),
        secret: [7; 16],
        pass: Pass::sign(&home, None, 5),
        server: "https://meet.example/".into(),
        udp: true,
        name: name.into(),
    }
}

#[derive(Debug)]
pub struct Door;
impl AccessControl for Door {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        let token = request.auth_token().and_then(|t| Token::read(&t));
        let fine = token.is_some_and(|t| {
            t == Token::Home("word".into()) || t.holds(&request.endpoint_id(), super::now())
        });
        if fine {
            Access::Allow
        } else {
            Access::Deny { reason: None }
        }
    }
}

/// Says each byte back, plus one.
pub async fn desk() -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut b = [0; 4096];
                while let Ok(n @ 1..) = stream.read(&mut b).await {
                    b[..n].iter_mut().for_each(|b| *b = b.wrapping_add(1));
                    stream.write_all(&b[..n]).await?;
                }
                anyhow::Ok(())
            });
        }
    });
    Ok(port)
}

pub type End = tokio::task::JoinHandle<Result<()>>;

pub fn session(far: &Far, device: &SecretKey) -> (DuplexStream, End, watch::Receiver<State>) {
    let (here, there) = tokio::io::duplex(4096);
    let (tell, told) = watch::channel(State::Opening);
    let (far, device, (r, w)) = (far.clone(), device.clone(), split(there));
    let end = tokio::spawn(async move { dial::run(far, &device, r, w, &tell, |_| ()).await });
    (here, end, told)
}

pub async fn talk(line: &mut DuplexStream, amount: usize) -> Result<()> {
    let (mut r, mut w) = split(line);
    let out: Vec<u8> = (0..amount).map(|i| (i / 7) as u8).collect();
    let mut back = vec![0; amount];
    let both = async { tokio::try_join!(w.write_all(&out), r.read_exact(&mut back)) };
    timeout(Duration::from_secs(20), both).await??;
    assert!(out.iter().zip(&back).all(|(a, b)| a.wrapping_add(1) == *b));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_is_paired_works_and_is_removed() -> Result<()> {
    let mut config = ServerConfig::default();
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.access = Arc::new(Door);
    config.relay = Some(relay);
    let relay = Server::spawn(config).await?;
    let server = format!("http://{}/", relay.http_addr().unwrap());

    let folder = scratch();
    let settings = Settings {
        server: server.clone(),
        udp: false,
        word: "word".into(),
        to: Target::Port(desk().await?),
        name: "Home".into(),
    };
    let gate = tokio::spawn(gate::run(folder.clone(), settings));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let home = keys::key(&folder.join("computer.key"))?;

    // A wrong secret, then the right one, then the same again.
    let device = SecretKey::generate();
    let pass = Pass::sign(&home, None, super::now());
    let secret = pair::offer(&folder)?;
    let link = Link {
        home: home.public(),
        secret,
        pass,
        server: server.clone(),
        udp: false,
        name: "Home".into(),
    };
    let wrong = Link {
        secret: [0; 16],
        ..link.clone()
    };
    assert!(
        way::pair(&wrong, &device, "Laptop")
            .await
            .unwrap_err()
            .is::<No>()
    );
    assert!(list::load(&folder)?.is_empty());
    let (pass, name) = way::pair(&link, &device, "Laptop").await?;
    assert_eq!(
        (name.as_str(), list::load(&folder)?[0].name.as_str()),
        ("Home", "Laptop")
    );
    let thief = SecretKey::generate();
    assert!(
        way::pair(&link, &thief, "Thief")
            .await
            .unwrap_err()
            .is::<No>()
    );

    // Two sessions of one device at the same time.
    let far = Far {
        home: home.public(),
        server,
        udp: false,
        pass,
    };
    let (mut one, _one, told) = session(&far, &device);
    let (mut two, two_ends, _) = session(&far, &device);
    tokio::try_join!(talk(&mut one, 300_000), talk(&mut two, 300_000))?;
    assert!(matches!(*told.borrow(), State::Direct | State::Server));
    drop(two);
    timeout(Duration::from_secs(5), two_ends).await???;

    // Somebody else with a pass of his own making, or none that holds.
    let false_pass = Pass::sign(&thief, Some(&thief.public()), super::now());
    let stolen = Far {
        pass: false_pass,
        ..far.clone()
    };
    let (mut line, end, _) = session(&stolen, &thief);
    assert!(talk(&mut line, 10).await.is_err());
    assert!(timeout(Duration::from_secs(30), end).await??.is_err());

    // A real pass for the server alone opens nothing.
    let known_there = Far {
        pass: Pass::sign(&home, Some(&thief.public()), super::now()),
        ..far.clone()
    };
    let (mut line, end, _) = session(&known_there, &thief);
    let end = timeout(Duration::from_secs(10), end).await??;
    assert!(end.unwrap_err().is::<No>() && talk(&mut line, 10).await.is_err());

    // Removed: the open session ends at once, and a new one does not begin.
    assert!(list::remove(&folder, "laptop")?);
    let ends = timeout(Duration::from_secs(3), one.read(&mut [0; 10])).await?;
    assert!(matches!(ends, Ok(0) | Err(_)));
    let (_line, end, _) = session(&far, &device);
    assert!(
        timeout(Duration::from_secs(10), end)
            .await??
            .unwrap_err()
            .is::<No>()
    );

    gate.abort();
    std::fs::remove_dir_all(folder)?;
    Ok(())
}
