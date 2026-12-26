//! What the meeting server costs when somebody means it harm.
use crate::{
    door::Door,
    homes::{Homes, scratch},
    pass::{Pass, Token, prove},
};
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use iroh::dns::DnsResolver;
use iroh_base::{PublicKey, RelayUrl, SecretKey};
use iroh_relay::{
    client::{Client, ClientBuilder},
    http::ProtocolVersion,
    protos::relay::ClientToRelayMsg,
    server::{ClientRateLimit, RelayConfig, RelayUrls, Server, ServerConfig},
};
use std::{net::SocketAddr, num::NonZeroU32, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    time::sleep,
};

fn memory() -> usize {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find(|l| l.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
}

struct Meet {
    _server: Server,
    /// The server itself, and the stand-in for nginx in front of it.
    inner: SocketAddr,
    url: RelayUrl,
    word: String,
    home: SecretKey,
}

/// As `serve` in meet/src/main.rs, with 50 Mbit/s for each connection.
async fn meet() -> Result<Meet> {
    let homes: Homes = scratch();
    let word = homes.add("Home")?;
    let front = TcpListener::bind("127.0.0.1:0").await?;
    let url: RelayUrl = format!("http://{}/", front.local_addr()?).parse()?;
    let mut relay = RelayConfig::new(([127, 0, 0, 1], 0));
    relay.access = Arc::new(Door::new(homes));
    relay.relay_urls = Some(RelayUrls::new([url.clone()])?);
    relay.min_protocol_version = ProtocolVersion::V3;
    let bytes = NonZeroU32::new(50 * 125_000).context("0")?;
    relay.limits.client_rx = Some(ClientRateLimit::new(bytes));
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    let server = Server::spawn(config).await?;
    let inner = server.http_addr().context("no address")?;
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
        _server: server,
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

    async fn device(&self, device: &SecretKey) -> Result<(Client, PublicKey)> {
        let key = SecretKey::generate();
        let (session, home) = (key.public(), self.home.public());
        let token = Token::Device {
            home,
            device: device.public(),
            pass: Pass::sign(&self.home, Some(&device.public()), crate::link::now()),
            proof: prove(device, &session, &home),
        };
        Ok((self.come(key, token).await?, session))
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "H3: a stranger holds 1 MB of the meeting server with each connection"]
async fn before_the_sign_in_nothing_large_is_kept() -> Result<()> {
    let meet = meet().await?;
    let before = memory();
    let mut all = Vec::new();
    // As many as nginx lets one address have.
    for _ in 0..100 {
        let mut s = TcpStream::connect(meet.inner).await?;
        s.write_all(
            b"GET /relay HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: upgrade\r\n\
              Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
              Sec-WebSocket-Protocol: iroh-relay-v3\r\nX-Real-IP: 203.0.113.5\r\n\r\n",
        )
        .await?;
        let mut b = [0; 1000];
        let n = s.read(&mut b).await?;
        assert!(b[..n].starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&b[..n]));
        // One binary frame of 1 MiB, of which the last byte never comes.
        s.write_all(&[0x82, 0xff, 0, 0, 0, 0, 0, 0x10, 0, 0, 1, 2, 3, 4]).await?;
        all.push(s);
    }
    let piece = vec![9; (1 << 20) - 1];
    for s in &mut all {
        let _ = tokio::time::timeout(Duration::from_secs(1), s.write_all(&piece)).await;
    }
    let mut most = 0;
    for _ in 0..20 {
        sleep(Duration::from_millis(200)).await;
        most = most.max(memory().saturating_sub(before));
    }
    println!("100 strangers from one address: {most} MB");
    assert!(most < 30, "{most} MB");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "M4: one paired or removed device fills the memory of the meeting server"]
async fn a_slow_reader_does_not_fill_the_server() -> Result<()> {
    let meet = meet().await?;
    let _home = meet
        .come(meet.home.clone(), Token::Home(meet.word.clone()))
        .await?;
    let device = SecretKey::generate();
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
    assert!(most < 100, "{most} MB");
    Ok(())
}
