//! Who may knock at all. The own network may, and from outside only the
//! addresses in `allowed.txt` in the settings folder. Everybody else is hung up
//! on before the first byte. The file is read for each visitor, so changes count
//! at once.
use crate::{host::local_address, trust};
use anyhow::{Context, Result, ensure};
use std::{
    net::IpAddr,
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The table of routes is read again after this.
const FRESH: Duration = Duration::from_secs(10);

/// The routers in "netstat -rn". A line without an address is a VPN.
fn routers(table: &str) -> Vec<IpAddr> {
    let router = |line: &str| {
        line.strip_prefix("default")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    table.lines().filter_map(router).collect()
}

/// The routers this Mac uses now.
pub fn gateways() -> Result<Vec<IpAddr>> {
    static LAST: Mutex<Option<(Instant, Vec<IpAddr>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((at, found)) = &*last
        && at.elapsed() < FRESH
    {
        return Ok(found.clone());
    }
    let table = Command::new("/usr/sbin/netstat")
        .args(["-rn", "-f", "inet"])
        .output()
        .context("Could not read the routes")?;
    ensure!(table.status.success(), "Could not read the routes");
    let found = routers(&String::from_utf8_lossy(&table.stdout));
    *last = Some((Instant::now(), found.clone()));
    Ok(found)
}

/// Some routers put their own address in place of a stranger's, so the router
/// itself is not the own network.
fn own(address: IpAddr, routers: &[IpAddr]) -> bool {
    local_address(address) && !routers.contains(&address)
}

/// On the own network, and surely not from outside.
pub fn near(address: IpAddr) -> bool {
    let address = address.to_canonical();
    // No table is needed for a stranger, and without one nobody is near.
    local_address(address) && gateways().is_ok_and(|routers| own(address, &routers))
}

/// Addresses that start with these bits.
struct Range(IpAddr, u32);

impl Range {
    /// "10.0.0.0/8", or one address alone.
    fn read(text: &str) -> Option<Self> {
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits)),
            None => (text, None),
        };
        let address: IpAddr = address.trim().parse().ok()?;
        let most = if address.is_ipv4() { 32 } else { 128 };
        let bits = bits.map_or(Some(most), |b| b.trim().parse().ok())?;
        // "/0" would be everybody, which is not what a list is for.
        (1..=most).contains(&bits).then_some(Self(address, bits))
    }

    fn holds(&self, address: IpAddr) -> bool {
        match (self.0, address) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()) >> (32 - self.1) == 0,
            (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()) >> (128 - self.1) == 0,
            _ => false,
        }
    }
}

/// One address or range on a line, `!` in front refuses it, `#` starts a note.
fn admits(list: &str, address: IpAddr, near: bool) -> bool {
    let address = address.to_canonical();
    let mut listed = near;
    for line in list.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (refused, text) = match line.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, line),
        };
        if text.is_empty() {
            continue;
        }
        match Range::read(text) {
            Some(range) if range.holds(address) => {
                if refused {
                    return false;
                }
                listed = true;
            }
            Some(_) => {}
            // It might have been meant to keep this one out.
            None if refused => return false,
            None => eprintln!("allowed.txt: {text:?} is no address"),
        }
    }
    listed
}

/// Without a readable list only the own network.
pub fn admitted(address: IpAddr) -> bool {
    let list = trust::config_file("allowed.txt").and_then(|path| trust::read(&path));
    match list {
        Ok(list) => admits(&list, address, near(address)),
        Err(e) => {
            eprintln!("{e:#}");
            near(address)
        }
    }
}

#[test]
fn only_listed_strangers_may_knock() {
    let list = "# home\n203.0.113.7\n198.51.100.0/25 # mobile\n!192.168.1.1\n\nnonsense\n2001:db8::/32\n0.0.0.0/0\n";
    let router = "192.168.1.254".parse().unwrap();
    let may = |a: &str| {
        let a: IpAddr = a.parse().unwrap();
        admits(list, a, own(a.to_canonical(), &[router]))
    };
    for a in [
        "203.0.113.7",
        "::ffff:203.0.113.7",
        "198.51.100.0",
        "198.51.100.127",
        "2001:db8:1::1",
        "192.168.1.2",
        "127.0.0.1",
    ] {
        assert!(may(a), "{a}");
    }
    for a in [
        "203.0.113.8",
        "198.51.100.128",
        "8.8.8.8",
        "2001:db9::1",
        "192.168.1.1",
        "::ffff:192.168.1.1",
        "192.168.1.254",
        "::ffff:192.168.1.254",
    ] {
        assert!(!may(a), "{a}");
    }
    assert!(admits("192.168.1.254", router, false));
    assert!(!admits("", "203.0.113.7".parse().unwrap(), false));
    assert!(admits("", "10.1.2.3".parse().unwrap(), true));
    assert!(!admits("!oops", "10.1.2.3".parse().unwrap(), true));
}

#[test]
fn the_routers_are_found_in_the_table() {
    let table = "Routing tables\n\nInternet:\nDestination Gateway Flags Netif Expire\n\
        default            192.168.1.1        UGScg                 en0\n\
        default            link#22            UCSIg               utun4\n\
        default            10.0.0.1           UGScIg                en1\n\
        127                127.0.0.1          UCS                   lo0\n\
        192.168.1.9        0:1:2:3:4:5        UHLWI                 en0\n";
    let expected: [IpAddr; 2] = ["192.168.1.1", "10.0.0.1"].map(|a| a.parse().unwrap());
    assert_eq!(routers(table), expected);
    // The real one can be read as well.
    assert!(gateways().is_ok());
    assert!(near("127.0.0.1".parse().unwrap()));
}
