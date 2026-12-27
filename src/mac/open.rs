//! A port at the router, so that somebody outside reaches this Mac. The router
//! is asked over UPnP, as games do. It forgets the port within the hour unless
//! it is asked again, so nothing stays open after a crash.
use crate::{host::local_address, mac::allow};
use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::{Instant, sleep, timeout, timeout_at},
};

const LEASE: Duration = Duration::from_secs(3600);
const RENEW: Duration = Duration::from_secs(1200);
/// Routers forget their ports when they start again, and some at other times too.
const CHECK: Duration = Duration::from_secs(60);
/// After a failure.
const AGAIN: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(5);
/// No answer of a router is longer.
const LONGEST: u64 = 256 * 1024;
const SEARCH: &str = "239.255.255.250:1900";
/// "NoSuchEntryInArray": nobody has the port.
const FREE: &str = "714";

/// Where a router takes orders.
struct Router {
    at: SocketAddr,
    path: String,
    service: String,
    /// This Mac, as the router sees it.
    me: Ipv4Addr,
}

/// What stands between the first `<name>` and its end.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    Some(rest.split_once(&format!("</{name}>"))?.0.trim())
}

/// "http://192.168.1.1:5000/root.xml" as an address and a path.
fn place(url: &str) -> Option<(SocketAddr, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let at = match host.parse() {
        Ok(at) => at,
        Err(_) => SocketAddr::new(host.parse().ok()?, 80),
    };
    let path = if path.is_empty() { "/" } else { path };
    clean(path).then(|| (at, path.to_string()))
}

/// Safe in the head of a request.
fn clean(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_graphic())
}

/// The service that opens ports, and the path it listens on. Its orders go to
/// the address the description came from, whatever that says.
fn service(description: &str) -> Option<(String, String)> {
    description.split("<service>").skip(1).find_map(|part| {
        let kind = tag(part, "serviceType")?;
        let known = ["WANIPConnection:", "WANPPPConnection:"];
        if !known.iter().any(|k| kind.contains(k)) || !clean(kind) || kind.contains(['<', '"']) {
            return None;
        }
        let url = tag(part, "controlURL")?;
        let path = match place(url) {
            Some((_, path)) => path,
            None if url.starts_with('/') => url.to_string(),
            None => format!("/{url}"),
        };
        clean(&path).then(|| (kind.to_string(), path))
    })
}

/// The status and the body.
async fn ask(at: SocketAddr, request: String) -> Result<(u16, String)> {
    let talk = async {
        let mut line = TcpStream::connect(at).await?;
        line.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        line.take(LONGEST).read_to_end(&mut answer).await?;
        anyhow::Ok(String::from_utf8_lossy(&answer).into_owned())
    };
    let answer = timeout(PATIENCE, talk)
        .await
        .context("The router does not answer")??;
    let status = answer.split(' ').nth(1).and_then(|s| s.parse().ok());
    let (_, body) = answer
        .split_once("\r\n\r\n")
        .context("The router gave no proper answer")?;
    Ok((status.context("No status")?, body.to_string()))
}

#[derive(Clone, Copy)]
enum Over {
    Tcp,
    Udp,
}

impl Router {
    async fn find(me: Ipv4Addr) -> Result<Self> {
        let routers = allow::gateways()?;
        let socket = UdpSocket::bind((me, 0)).await?;
        for kind in ["InternetGatewayDevice:1", "InternetGatewayDevice:2"] {
            let search = format!(
                "M-SEARCH * HTTP/1.1\r\nHOST: {SEARCH}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\n\
                 ST: urn:schemas-upnp-org:device:{kind}\r\n\r\n"
            );
            socket.send_to(search.as_bytes(), SEARCH).await?;
        }
        let until = Instant::now() + PATIENCE;
        let mut answer = [0; 2048];
        while let Ok(got) = timeout_at(until, socket.recv_from(&mut answer)).await {
            let (len, from) = got?;
            let text = String::from_utf8_lossy(&answer[..len]);
            let location = text.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("location")
                    .then(|| place(value.trim()))?
            });
            // Only the router itself: any device can answer, and it would tell
            // where to type the password.
            if let Some((at, path)) = location
                && at.ip() == from.ip()
                && routers.contains(&at.ip())
                && local_address(at.ip())
                && let Ok(router) = Self::at(at, &path, me).await
            {
                return Ok(router);
            }
        }
        bail!("No router offers to open ports. Turn on UPnP in the router, or add the port there")
    }

    async fn at(at: SocketAddr, path: &str, me: Ipv4Addr) -> Result<Self> {
        let request = format!("GET {path} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n");
        let (_, description) = ask(at, request).await?;
        let (service, path) = service(&description).context("This router opens no ports")?;
        Ok(Self {
            at,
            path,
            service,
            me,
        })
    }

    /// The answer, or the number of the error.
    async fn order(
        &self,
        action: &str,
        values: &[(&str, String)],
    ) -> Result<Result<String, String>> {
        let service = &self.service;
        let values: String = values
            .iter()
            .map(|(name, value)| format!("<{name}>{value}</{name}>"))
            .collect();
        let body = format!(
            "<?xml version=\"1.0\"?>\r\n<s:Envelope \
             xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <u:{action} xmlns:u=\"{service}\">{values}</u:{action}></s:Body></s:Envelope>\r\n"
        );
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
             SOAPAction: \"{service}#{action}\"\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            self.path,
            self.at,
            body.len()
        );
        let (status, answer) = ask(self.at, request).await?;
        if status == 200 {
            return Ok(Ok(answer));
        }
        let code = tag(&answer, "errorCode").map_or_else(|| status.to_string(), Into::into);
        Ok(Err(code.chars().take(20).collect()))
    }

    fn port(outside: u16, over: Over) -> [(&'static str, String); 3] {
        [
            ("NewRemoteHost", String::new()),
            ("NewExternalPort", outside.to_string()),
            (
                "NewProtocol",
                match over {
                    Over::Tcp => "TCP".into(),
                    Over::Udp => "UDP".into(),
                },
            ),
        ]
    }

    /// The computer the port leads to now.
    async fn holder(&self, outside: u16, over: Over) -> Result<Option<String>> {
        let port = Self::port(outside, over);
        match self.order("GetSpecificPortMappingEntry", &port).await? {
            Ok(entry) => {
                let holder = tag(&entry, "NewInternalClient").unwrap_or("another computer");
                Ok(Some(holder.chars().take(45).collect()))
            }
            Err(code) if code == FREE => Ok(None),
            Err(code) => bail!("The router does not tell who has port {outside} (error {code})"),
        }
    }

    /// Where the Mac is reached now.
    async fn open(&self, outside: u16, inside: u16, over: Over) -> Result<SocketAddr> {
        // First, so that nothing is open when this fails.
        let address = self.order("GetExternalIPAddress", &[]).await?;
        let address = address.ok().and_then(|a| {
            let address = tag(&a, "NewExternalIPAddress")?;
            address.parse::<IpAddr>().ok()
        });
        let address = address.context("The router does not know its own address")?;
        ensure!(
            !local_address(address),
            "The router has no public address, only {address}. Another router or the provider is in between"
        );
        if let Some(holder) = self.holder(outside, over).await? {
            ensure!(
                holder == self.me.to_string(),
                "Port {outside} of the router belongs to {holder}. Choose another one"
            );
        }
        let mut values = Self::port(outside, over).to_vec();
        values.extend([
            ("NewInternalPort", inside.to_string()),
            ("NewInternalClient", self.me.to_string()),
            ("NewEnabled", "1".into()),
            ("NewPortMappingDescription", "BreezeRDP".into()),
            ("NewLeaseDuration", LEASE.as_secs().to_string()),
        ]);
        if let Err(code) = self.order("AddPortMapping", &values).await? {
            bail!("The router did not open port {outside} (error {code})");
        }
        Ok(SocketAddr::new(address, outside))
    }

    /// Looks every now and then whether the port still leads here. Says so as
    /// soon as it does not, or after `RENEW`.
    async fn watch(&self, outside: u16, open: &[Over], every: Duration) -> Result<()> {
        let end = Instant::now() + RENEW;
        while Instant::now() < end {
            sleep(every).await;
            for &over in open {
                let holder = self.holder(outside, over).await?;
                ensure!(
                    holder.as_ref() == Some(&self.me.to_string()),
                    "The router lost port {outside}"
                );
            }
        }
        Ok(())
    }

    async fn close(&self, outside: u16, over: Over) -> Result<()> {
        if self.holder(outside, over).await?.as_ref() == Some(&self.me.to_string()) {
            let gone = self
                .order("DeletePortMapping", &Self::port(outside, over))
                .await?;
            ensure!(gone.is_ok(), "The router keeps port {outside} open");
        }
        Ok(())
    }
}

/// Keeps `outside` open until this is dropped, and tells how it went whenever
/// that changes. `close` gives it back at once.
///
/// With `udp` the same port is open for that too. The desktop works without it.
pub async fn keep(
    outside: u16,
    inside: SocketAddr,
    udp: bool,
    tell: impl Fn(Result<SocketAddr, String>),
) {
    let mut last = None;
    let mut told = false;
    loop {
        let open = async {
            let router = Router::find(own(inside)?).await?;
            let at = router.open(outside, inside.port(), Over::Tcp).await?;
            let mut open = vec![Over::Tcp];
            if udp {
                match router.open(outside, inside.port(), Over::Udp).await {
                    Ok(_) => open.push(Over::Udp),
                    Err(e) if !std::mem::replace(&mut told, true) => {
                        eprintln!("No UDP from outside: {e:#}");
                    }
                    Err(_) => {}
                }
            }
            anyhow::Ok((at, router, open))
        };
        let (now, watched) = match open.await {
            Ok((at, router, open)) => (Ok(at), Some((router, open))),
            Err(e) => (Err(format!("{e:#}")), None),
        };
        if last.as_ref() != Some(&now) {
            tell(now.clone());
            last = Some(now);
        }
        let Some((router, open)) = watched else {
            sleep(AGAIN).await;
            continue;
        };
        if let Err(e) = router.watch(outside, &open, CHECK).await {
            eprintln!("{e:#}. Opening it again");
        }
    }
}

pub async fn close(outside: u16, inside: SocketAddr, udp: bool) -> Result<()> {
    let router = Router::find(own(inside)?).await?;
    let more = if udp {
        router.close(outside, Over::Udp).await
    } else {
        Ok(())
    };
    router.close(outside, Over::Tcp).await.and(more)
}

/// UPnP knows only IPv4, and leads only to the network of the router.
fn own(inside: SocketAddr) -> Result<Ipv4Addr> {
    match inside.ip() {
        IpAddr::V4(me) if !me.is_loopback() => Ok(me),
        other => bail!("A router cannot lead to {other}. Share an IPv4 address of your network"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[test]
    fn descriptions_are_read_with_care() {
        let at: SocketAddr = "192.168.1.1:5000".parse().unwrap();
        assert_eq!(
            place("http://192.168.1.1:5000/a.xml").unwrap(),
            (at, "/a.xml".into())
        );
        assert_eq!(place("http://192.168.1.1").unwrap().0.port(), 80);
        for bad in [
            "https://192.168.1.1/",
            "http://router/",
            "http://192.168.1.1/a b",
            "http://192.168.1.1/\r\nX: y",
        ] {
            assert!(place(bad).is_none(), "{bad:?}");
        }
        let one = |kind: &str, url: &str| {
            service(&format!(
                "<service><serviceType>urn:x:{kind}:1</serviceType><controlURL>{url}</controlURL></service>"
            ))
        };
        assert_eq!(one("WANIPConnection", "/ctl").unwrap().1, "/ctl");
        assert_eq!(one("WANIPConnection", "ctl").unwrap().1, "/ctl");
        // Never to another computer.
        let elsewhere = one("WANPPPConnection", "http://203.0.113.9/ctl");
        assert_eq!(elsewhere.unwrap().1, "/ctl");
        assert!(one("Layer3Forwarding", "/ctl").is_none());
        assert!(one("WANIPConnection", "/a\r\nX: y").is_none());
    }

    /// Knows one port, which `holder` has.
    async fn router(holder: Arc<Mutex<Option<String>>>, public: &'static str) -> Router {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut line, _) = listener.accept().await.unwrap();
                let mut text = String::new();
                while !text.contains("</s:Envelope>") {
                    let mut part = [0; 4096];
                    let n = line.read(&mut part).await.unwrap();
                    text += std::str::from_utf8(&part[..n]).unwrap();
                }
                let has = holder.lock().unwrap().clone();
                let (status, body) = if text.contains("#GetSpecificPortMappingEntry") {
                    match has {
                        Some(c) => (200, format!("<NewInternalClient>{c}</NewInternalClient>")),
                        None => (500, "<errorCode>714</errorCode>".into()),
                    }
                } else if text.contains("#AddPortMapping") {
                    assert!(text.contains("<NewExternalPort>53390</NewExternalPort>"));
                    assert!(text.contains("<NewInternalPort>3390</NewInternalPort>"));
                    assert!(text.contains("<NewLeaseDuration>3600</NewLeaseDuration>"));
                    let client = tag(&text, "NewInternalClient").unwrap();
                    *holder.lock().unwrap() = Some(client.into());
                    (200, String::new())
                } else if text.contains("#DeletePortMapping") {
                    *holder.lock().unwrap() = None;
                    (200, String::new())
                } else {
                    let address = format!("<NewExternalIPAddress>{public}</NewExternalIPAddress>");
                    (200, address)
                };
                let answer = format!("HTTP/1.1 {status} X\r\n\r\n{body}");
                line.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        Router {
            at,
            path: "/ctl".into(),
            service: "urn:x:WANIPConnection:1".into(),
            me: Ipv4Addr::new(192, 168, 1, 5),
        }
    }

    #[test]
    fn a_port_is_for_one_of_both() {
        let of = |over| Router::port(53390, over)[2].1.clone();
        assert_eq!((of(Over::Tcp), of(Over::Udp)), ("TCP".into(), "UDP".into()));
    }

    #[tokio::test]
    async fn a_port_the_router_lost_is_noticed() {
        let holder = Arc::new(Mutex::new(None));
        let box_ = router(holder.clone(), "203.0.113.4").await;
        box_.open(53390, 3390, Over::Tcp).await.unwrap();
        let often = Duration::from_millis(20);
        let watch = box_.watch(53390, &[Over::Tcp], often);
        let lose = async {
            sleep(Duration::from_millis(200)).await;
            *holder.lock().unwrap() = None;
        };
        let both = async { tokio::join!(watch, lose) };
        let end = timeout(PATIENCE, both).await.unwrap().0.unwrap_err();
        assert!(end.to_string().contains("lost port 53390"));
        assert!(holder.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn only_a_free_port_is_taken_and_only_the_own_one_given_back() {
        let holder = Arc::new(Mutex::new(None));
        let box_ = router(holder.clone(), "203.0.113.4").await;
        for _ in 0..2 {
            let open = box_.open(53390, 3390, Over::Tcp).await.unwrap();
            assert_eq!(open.to_string(), "203.0.113.4:53390");
        }
        assert_eq!(holder.lock().unwrap().as_deref(), Some("192.168.1.5"));
        box_.close(53390, Over::Tcp).await.unwrap();
        assert!(holder.lock().unwrap().is_none());

        *holder.lock().unwrap() = Some("192.168.1.9".into());
        let taken = box_.open(53390, 3390, Over::Tcp).await.unwrap_err();
        assert!(taken.to_string().contains("belongs to 192.168.1.9"));
        box_.close(53390, Over::Tcp).await.unwrap();
        assert_eq!(holder.lock().unwrap().as_deref(), Some("192.168.1.9"));

        let nobody = Arc::new(Mutex::new(None));
        let hidden = router(nobody.clone(), "100.70.1.1").await;
        let end = hidden.open(53390, 3390, Over::Tcp).await.unwrap_err();
        assert!(end.to_string().contains("no public address"));
        assert!(nobody.lock().unwrap().is_none(), "nothing was opened");
    }
}
