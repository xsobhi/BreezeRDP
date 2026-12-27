//! Who may knock at all. The own network may, and from outside only the
//! addresses in `allowed.txt` in the settings folder. Everybody else is hung up
//! on before the first byte. The file is read for each visitor, so changes count
//! at once.
use crate::{host::local_address, trust};
use std::net::IpAddr;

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
fn admits(list: &str, address: IpAddr) -> bool {
    let address = address.to_canonical();
    let mut listed = local_address(address);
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
        Ok(list) => admits(&list, address),
        Err(e) => {
            eprintln!("{e:#}");
            local_address(address.to_canonical())
        }
    }
}

#[test]
fn only_listed_strangers_may_knock() {
    let list = "# home\n203.0.113.7\n198.51.100.0/25 # mobile\n!192.168.1.1\n\nnonsense\n2001:db8::/32\n0.0.0.0/0\n";
    let may = |a: &str| admits(list, a.parse().unwrap());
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
    ] {
        assert!(!may(a), "{a}");
    }
    assert!(!admits("", "203.0.113.7".parse().unwrap()));
    assert!(admits("", "10.1.2.3".parse().unwrap()));
    assert!(!admits("!oops", "10.1.2.3".parse().unwrap()));
}
