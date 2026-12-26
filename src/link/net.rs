//! One way onto the network, which knows our own meeting server and nobody
//! else: no discovery, no relays and no name servers of iroh's makers.
use super::{ALPN, floor::Floor, names::Names, pass::Token};
use anyhow::{Context, Result};
use iroh::{
    Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, Watcher,
    endpoint::{Connection, PortmapperConfig, QuicTransportConfig, presets},
};
use iroh_base::{PublicKey, SecretKey};
use iroh_relay::{RelayConfig, RelayQuicConfig};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

/// While somebody waits, tries start this often.
pub const AGAIN: Duration = Duration::from_millis(1200);

/// What the far computer keeps of a visitor who has not shown yet who he is:
/// the first message has 160 bytes at most.
const FIRST: u32 = 8 << 10;
/// And of a device's session. noq lets one stream have as much.
const SESSION: u32 = 1_250_000;

/// The way to our meeting server.
#[derive(Clone)]
pub struct Net {
    server: RelayUrl,
    /// It tells a device its outside address on UDP 7842.
    udp: bool,
    names: Names,
}

impl Net {
    pub fn new(server: &str, udp: bool) -> Result<Self> {
        let server = server
            .parse()
            .context("The address of the meeting server is not valid")?;
        Ok(Self {
            server,
            udp,
            names: Names::default(),
        })
    }

    pub fn address(&self, id: PublicKey) -> EndpointAddr {
        EndpointAddr::new(id).with_relay_url(self.server.clone())
    }

    async fn open(&self, key: SecretKey, token: &Token) -> Result<Endpoint> {
        let quic = QuicTransportConfig::builder()
            .max_idle_timeout(Some(Duration::from_secs(20).try_into()?))
            .default_path_max_idle_timeout(Duration::from_secs(4))
            .default_path_keep_alive_interval(Duration::from_secs(1))
            // A lost first packet is sent again after 0.3 s, not 1 s.
            .initial_rtt(Duration::from_millis(100))
            // A connection has one stream, and the viewer opens it.
            .max_concurrent_bidi_streams(1u32.into())
            .max_concurrent_uni_streams(0u32.into())
            .datagram_receive_buffer_size(None)
            .receive_window(match token {
                Token::Home { .. } => FIRST.into(),
                _ => SESSION.into(),
            })
            .congestion_controller_factory(Arc::new(Floor));
        let udp = self.udp.then(RelayQuicConfig::default);
        let server = RelayConfig::new(self.server.clone(), udp).with_auth_token(token.text());
        let builder = Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(RelayMode::Custom(
                [server].into_iter().collect::<RelayMap>(),
            ))
            .clear_address_lookup()
            .dns_resolver(self.names.resolver())
            .portmapper_config(PortmapperConfig::Disabled)
            .transport_config(quic.build());
        // For the tests in network namespaces, never in a release.
        #[cfg(feature = "lab")]
        let builder =
            match std::env::var("LINK_LAB_CA") {
                Ok(file) => builder.ca_tls_config(iroh_relay::tls::CaTlsConfig::custom_roots([
                    std::fs::read(file)?.into(),
                ])),
                Err(_) => builder,
            };
        #[cfg(windows)]
        super::com::keep();
        Ok(builder.bind().await?)
    }

    /// An endpoint that has met the meeting server. `who` gives the key and
    /// the token for each try.
    pub async fn meet(
        &self,
        every: impl Fn() -> Duration,
        who: impl Fn() -> (SecretKey, Token),
    ) -> Endpoint {
        race(every, || {
            let (net, (key, token)) = (self.clone(), who());
            async move {
                let e = net.open(key, &token).await?;
                while !met(&e) {
                    sleep(Duration::from_millis(20)).await;
                }
                Ok(e)
            }
        })
        .await
    }
}

/// Starts the same thing again and again, and takes the first that works. The
/// earlier ones may go on meanwhile: a line that is back is found soon, and a
/// slow one still gets its time.
pub async fn race<T: Send + 'static, F>(every: impl Fn() -> Duration, start: impl Fn() -> F) -> T
where
    F: Future<Output = Result<T>> + Send + 'static,
{
    let mut tries = JoinSet::new();
    loop {
        tries.spawn(timeout(Duration::from_secs(8), start()));
        let next = sleep(every());
        tokio::pin!(next);
        loop {
            tokio::select! {
                Some(done) = tries.join_next() => if let Ok(Ok(Ok(t))) = done { return t },
                () = &mut next => break,
            }
        }
    }
}

/// The other side is a device on the list.
pub fn known(c: &Connection) {
    c.set_receive_window(SESSION.into());
}

pub fn met(e: &Endpoint) -> bool {
    e.home_relay_status().get().iter().any(|s| s.is_connected())
}

/// Whether the bytes go directly to the other side. None: no way at all now.
pub fn direct(c: &Connection) -> Option<bool> {
    c.paths()
        .iter()
        .find(|p| p.is_selected())
        .map(|p| !p.is_relay())
}

/// What may be under way, and the time of a round trip. More only stands in a
/// queue, and what a person typed waits behind it. The meeting server is
/// reached over TCP, which has a queue of its own.
pub fn line(c: &Connection) -> (usize, Duration) {
    c.paths()
        .iter()
        .find(|p| p.is_selected())
        .map_or((0, Duration::ZERO), |p| {
            let s = p.stats();
            let (percent, more) = if p.is_relay() {
                (60, 4096)
            } else {
                (100, 4096)
            };
            (
                (s.cwnd as usize).saturating_mul(percent) / 100 + more,
                s.rtt,
            )
        })
}

/// Never waited for: on a dead line it would take seconds.
pub fn close(e: Endpoint) {
    tokio::spawn(async move { timeout(Duration::from_millis(500), e.close()).await });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    #[tokio::test(start_paused = true)]
    async fn a_slow_try_is_not_cut_off_and_a_late_one_can_win() {
        let every = || Duration::from_secs(1);
        let begin = tokio::time::Instant::now();
        // Each takes 3 s, longer than the time between two starts.
        race(every, || async { Ok(sleep(Duration::from_secs(3)).await) }).await;
        assert_eq!(begin.elapsed().as_secs(), 3);
        // The first two fail or hang, the third works at once.
        let n = Arc::new(AtomicU32::new(0));
        let won = race(every, || {
            let n = n.fetch_add(1, Relaxed);
            async move {
                match n {
                    0 => anyhow::bail!("no"),
                    1 => std::future::pending().await,
                    _ => Ok(n),
                }
            }
        });
        assert_eq!(won.await, 2);
        assert_eq!(begin.elapsed().as_secs(), 5);
    }

    /// Ends and decoders come and go for 20 s. Without `keep` in `open` every
    /// fourth run or so ends with an access violation.
    #[cfg(windows)]
    #[test]
    #[ignore = "to be run many times"]
    fn a_decoder_that_goes_does_not_take_com_along() {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        let decoders = std::thread::spawn(move || {
            while std::time::Instant::now() < end {
                drop(crate::client::h264());
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // Nobody is there.
            let net = Net::new("http://127.0.0.1:1/", false).unwrap();
            let key = SecretKey::generate();
            let lane = || async {
                while std::time::Instant::now() < end {
                    let own = SecretKey::generate();
                    let token = Token::device(&key, own.public(), key.public());
                    let e = net.open(own, &token).await.unwrap();
                    sleep(Duration::from_millis(50)).await;
                    e.close().await;
                }
            };
            tokio::join!(lane(), lane(), lane(), lane());
        });
        decoders.join().unwrap();
    }
}
