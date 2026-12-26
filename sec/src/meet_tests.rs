//! What the meeting server costs when somebody means it harm.
use crate::{front, homes::scratch, link::sec_tests::removed_is_out, pass::Token};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use iroh::dns::DnsResolver;
use iroh_base::{PublicKey, RelayUrl, SecretKey};
use iroh_relay::{
    client::{Client, ClientBuilder},
    protos::relay::ClientToRelayMsg,
};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    time::sleep,
};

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

struct Meet {
    /// The server itself, and the stand-in for nginx in front of it.
    inner: SocketAddr,
    url: RelayUrl,
    word: String,
    home: SecretKey,
}

/// The real one, with 50 Mbit/s for each connection.
async fn meet() -> Result<Meet> {
    let homes = scratch();
    let word = homes.add("Home")?;
    let front = TcpListener::bind("127.0.0.1:0").await?;
    let url: RelayUrl = format!("http://{}/", front.local_addr()?).parse()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let inner = listener.local_addr()?;
    let at = url.clone();
    tokio::spawn(async move { front::serve(homes, &at, listener, 50).await });
    tokio::spawn(async move {
        while let Ok((mut from, _)) = front.accept().await {
            tokio::spawn(async move {
                let mut to = TcpStream::connect(inner).await?;
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n") {
                    head.push(from.read_u8().await?);
                }
                head.extend(b"X-Real-IP: 203.0.113.5\r\n");
                to.write_all(&head).await?;
                copy_bidirectional(&mut from, &mut to).await?;
                anyhow::Ok(())
            });
        }
    });
    let home = SecretKey::generate();
    Ok(Meet {
        inner,
        url,
        word,
        home,
    })
}

impl Meet {
    async fn come(&self, key: SecretKey, token: Token) -> Result<Client> {
        let tls = iroh_relay::tls::CaTlsConfig::default()
            .client_config(iroh_relay::tls::default_provider())?;
        let client = ClientBuilder::new(self.url.clone(), key, DnsResolver::new())
            .tls_client_config(tls)
            .auth_token(token.text());
        Ok(client.connect().await?)
    }

    /// The computer comes, with these devices.
    async fn computer(&self, devices: &[&SecretKey]) -> Result<Client> {
        let token = Token::Home {
            word: self.word.clone(),
            devices: devices.iter().map(|d| d.public()).collect(),
        };
        self.come(self.home.clone(), token).await
    }

    fn token(&self, device: &SecretKey) -> (SecretKey, Token) {
        let key = SecretKey::generate();
        let token = Token::device(device, key.public(), self.home.public());
        (key, token)
    }

    async fn device(&self, device: &SecretKey) -> Result<(Client, PublicKey)> {
        let (key, token) = self.token(device);
        let session = key.public();
        Ok((self.come(key, token).await?, session))
    }

    /// Asks for the relay without going on, from an address of this network.
    async fn ask(&self, from: usize, token: &str) -> Result<(TcpStream, String)> {
        let mut s = TcpStream::connect(self.inner).await?;
        let head = format!(
            "GET /relay HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Protocol: iroh-relay-v3\r\nX-Real-IP: 203.0.{from}.5\r\n\
             Authorization: Bearer {token}\r\n\r\n"
        );
        s.write_all(head.as_bytes()).await?;
        let mut b = [0; 1000];
        let n = s.read(&mut b).await?;
        Ok((s, String::from_utf8_lossy(&b[..n]).into()))
    }
}

async fn most(before: usize) -> usize {
    let mut most = 0;
    for _ in 0..15 {
        sleep(Duration::from_millis(200)).await;
        most = most.max(memory().saturating_sub(before));
    }
    most
}

/// (H2) One frame of 1 MiB, of which the last byte never comes. The relay
/// makes room for all of it.
async fn large(s: &mut TcpStream) {
    let _ = s
        .write_all(&[0x82, 0xff, 0, 0, 0, 0, 0, 0x10, 0, 0, 1, 2, 3, 4])
        .await;
    let piece = vec![9; (1 << 20) - 1];
    let _ = tokio::time::timeout(Duration::from_secs(1), s.write_all(&piece)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_cost_little() -> Result<()> {
    let meet = meet().await?;
    let device = SecretKey::generate();
    let _home = meet.computer(&[&device]).await?;
    let before = memory();
    // More than it reads at a time, and none of them comes to an end.
    let mut all = Vec::new();
    for _ in 0..400 {
        let mut s = TcpStream::connect(meet.inner).await?;
        s.write_all(b"GET /relay HTTP/1.1\r\nX: ").await?;
        let _ = s.try_write(&[b'x'; 15_000]);
        all.push(s);
    }
    let requests = most(before).await;
    let begin = Instant::now();
    let _device = meet.device(&device).await?;
    let waited = begin.elapsed();
    drop(all);
    // Complete requests, with nothing to show or something made up.
    let thief = SecretKey::generate();
    let stolen = Token::device(&thief, thief.public(), meet.home.public()).text();
    let mut all = Vec::new();
    for n in 0..200 {
        let token = ["", "home.word.", &stolen][n % 3];
        let (mut s, said) = meet.ask(n, token).await?;
        assert!(said.starts_with("HTTP/1.1 403"), "{said}");
        large(&mut s).await;
        all.push(s);
    }
    let tokens = most(before).await;
    println!(
        "400 slow requests: {requests} MB, 200 refused ones: {tokens} MB; a device waited {waited:?}"
    );
    assert!(requests < 32 && tokens < 32);
    assert!(waited < Duration::from_secs(8));
    Ok(())
}

/// Known devices, but nobody proves the key: what all sign-ins may take.
#[tokio::test(flavor = "multi_thread")]
async fn sign_ins_that_hang_cost_little() -> Result<()> {
    let meet = meet().await?;
    let devices: Vec<_> = (0..8).map(|_| SecretKey::generate()).collect();
    let _home = meet.computer(&devices.iter().collect::<Vec<_>>()).await?;
    let before = memory();
    let mut all = Vec::new();
    for (n, device) in devices.iter().enumerate() {
        for _ in 0..20 {
            let token = meet.token(device).1.text();
            let (mut s, said) = meet.ask(n, &token).await?;
            if said.starts_with("HTTP/1.1 101") {
                large(&mut s).await;
                all.push(s);
            }
        }
    }
    let used = most(before).await;
    println!("{} sign-ins that hang: {used} MB", all.len());
    assert!((1..=60).contains(&all.len()) && used < 64);
    // Their time ends, and then a right one comes in.
    sleep(Duration::from_secs(8)).await;
    meet.device(&devices[0]).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_out() -> Result<()> {
    let meet = meet().await?;
    removed_is_out(meet.url.to_string(), meet.word.clone()).await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: iroh's relay has no setting for it, and only paired devices can"]
async fn a_slow_reader_does_not_fill_the_server() -> Result<()> {
    let meet = meet().await?;
    let device = SecretKey::generate();
    let _home = meet.computer(&[&device]).await?;
    let before = memory();
    // 32 are allowed: 8 that hardly read, and 3 for each that send to it.
    for _ in 0..8 {
        let (mut slow, to) = meet.device(&device).await?;
        tokio::spawn(async move {
            while slow.next().await.is_some() {
                sleep(Duration::from_millis(500)).await;
            }
            println!("a slow one was dropped");
        });
        for _ in 0..3 {
            let (mut from, _) = meet.device(&device).await?;
            tokio::spawn(async move {
                let datagrams = vec![5u8; 60_000];
                loop {
                    let what = ClientToRelayMsg::Datagrams {
                        dst_endpoint_id: to,
                        datagrams: (&datagrams).into(),
                    };
                    if from.send(what).await.is_err() {
                        return;
                    }
                }
            });
        }
    }
    let mut most = 0;
    for _ in 0..50 {
        sleep(Duration::from_millis(300)).await;
        most = most.max(memory().saturating_sub(before));
    }
    println!("one device with 32 connections: {most} MB");
    Ok(())
}
