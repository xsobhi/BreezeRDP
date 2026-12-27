//! Two-step sign-in: a six-digit code (TOTP, RFC 6238) from an app on the
//! phone, asked after the password. The key is in a private file, and so is
//! the time of the last code used, because no code may count twice.
use crate::{
    guests::Visitor,
    session::{read_private, write_private},
};
use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::Sha256;
use std::{
    fmt::Write as _,
    fs,
    io::{BufRead, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// Each code belongs to that many seconds.
const STEP: u64 = 30;
/// Clocks may be one step apart.
const DRIFT: u64 = 1;
/// Hours an address is not asked again after a right code.
const REMEMBER: u32 = 12;
/// Begins the line of the file with another number.
const HOURS: &str = "remember ";

/// Addresses like 10.0.0.0/8.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Net(IpAddr, u32);

impl std::str::FromStr for Net {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let (address, bits) = text.split_once('/').unwrap_or((text, ""));
        let address: IpAddr = address.parse().map_err(|_| "Not an IP address")?;
        // Of IPv6 only the /64 of a client is looked at.
        let most = if address.is_ipv4() { 32 } else { 64 };
        let bits = match bits {
            "" => most,
            bits => bits.parse().map_err(|_| "Not a number of bits")?,
        };
        if bits > most {
            return Err(format!("At most /{most}"));
        }
        Ok(Self(address, bits))
    }
}

impl std::fmt::Display for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.0, self.1)
    }
}

impl Net {
    fn has(&self, address: IpAddr) -> bool {
        let differ = match (self.0, address) {
            (IpAddr::V4(a), IpAddr::V4(b)) => u128::from(a.to_bits() ^ b.to_bits()) << 96,
            (IpAddr::V6(a), IpAddr::V6(b)) => a.to_bits() ^ b.to_bits(),
            _ => return false,
        };
        differ.leading_zeros() >= self.1
    }
}

pub struct Codes {
    folder: PathBuf,
    key: Zeroizing<Vec<u8>>,
    /// Nobody there is asked.
    trusted: Vec<Net>,
    /// Hours an address is not asked again. 0: every time.
    remember: u32,
}

impl Codes {
    /// None if it was never set up. A file that cannot be read is an error,
    /// and nobody gets in.
    pub fn load(folder: &Path) -> Result<Option<Self>> {
        let path = folder.join("code");
        if !path.try_exists()? {
            return Ok(None);
        }
        let text = Zeroizing::new(String::from_utf8(read_private(&path)?)?);
        let mut lines = text.lines();
        let key = lines.next().context("The file with the code is empty")?;
        let key = BASE32_NOPAD
            .decode(key.as_bytes())
            .context("The file with the code is damaged")?;
        ensure!(key.len() >= 16, "The key for the codes is too short");
        let mut lines = lines.peekable();
        let remember = match lines.next_if(|l| l.starts_with(HOURS)) {
            Some(line) => line[HOURS.len()..]
                .parse()
                .context("Not a number of hours")?,
            None => REMEMBER,
        };
        let trusted = lines.map(str::parse).collect::<Result<_, String>>();
        Ok(Some(Self {
            folder: folder.into(),
            key: Zeroizing::new(key),
            trusted: trusted.map_err(anyhow::Error::msg)?,
            remember,
        }))
    }

    fn save(&self) -> Result<()> {
        let mut text = Zeroizing::new(BASE32_NOPAD.encode(&self.key));
        if self.remember != REMEMBER {
            write!(text, "\n{HOURS}{}", self.remember)?;
        }
        for net in &self.trusted {
            write!(text, "\n{net}")?;
        }
        write_private(&self.folder.join("code"), text.as_bytes())
    }

    /// A device has no address that could be trusted.
    pub fn asks(&self, from: Visitor) -> bool {
        match from {
            Visitor::Address(address) => !self.trusted.iter().any(|net| net.has(address)),
            Visitor::Device(_) => true,
        }
    }

    /// Stands for the key where the key itself should not be.
    pub fn mark(&self) -> [u8; 32] {
        use sha2::Digest as _;
        Sha256::digest(&*self.key).into()
    }

    /// Whether a right code from then, for the key with this mark, still does.
    /// After the clock was set back it does not.
    pub fn spares(&self, (mark, then): ([u8; 32], SystemTime), now: SystemTime) -> bool {
        let hours = Duration::from_secs(u64::from(self.remember) * 3600);
        mark == self.mark() && now.duration_since(then).is_ok_and(|past| past < hours)
    }

    /// Whether this code is right and was not used before. Then it is used up.
    /// Two calls must not overlap.
    pub fn accepts(&self, code: &str, now: SystemTime) -> Result<bool> {
        let path = self.folder.join("code-used");
        let used: u64 = match fs::read_to_string(&path) {
            Ok(text) => text.trim().parse().context("code-used is damaged")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        let step = now.duration_since(UNIX_EPOCH)?.as_secs() / STEP;
        let right = (step.saturating_sub(DRIFT)..=step + DRIFT)
            .filter(|s| *s > used)
            // All are compared, whichever is right.
            .fold(None, |found, s| {
                let same = same(&digits(&self.key, s), code);
                if same { Some(s) } else { found }
            });
        let Some(step) = right else {
            return Ok(false);
        };
        write_private(&path, step.to_string().as_bytes())?;
        Ok(true)
    }
}

fn digits(key: &[u8], step: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("any length will do");
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash[19] & 15);
    let number = u32::from_be_bytes([hash[at], hash[at + 1], hash[at + 2], hash[at + 3]]);
    format!("{:06}", (number & 0x7fff_ffff) % 1_000_000)
}

/// Takes as long for a wrong code that starts right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | a ^ b) == 0
}

/// `breezerdp session code`: show the key once, and keep it when the app has
/// proved that it knows it.
pub fn setup(
    folder: &Path,
    user: &str,
    trusted: Vec<Net>,
    remember: Option<u32>,
    off: bool,
) -> Result<()> {
    if off {
        for file in ["code", "code-used"] {
            match fs::remove_file(folder.join(file)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        println!("Signing in takes only the password now.");
        return Ok(());
    }
    ensure!(
        !folder.join("sign-in").exists(),
        "Codes work together with the password of the Linux user. Run first: breezerdp session setup --system-password"
    );
    let list = |codes: &Codes| {
        let nets: Vec<String> = codes.trusted.iter().map(Net::to_string).collect();
        match nets.as_slice() {
            [] => println!("Everybody is asked for a code."),
            nets => println!("Everybody but {} is asked for a code.", nets.join(", ")),
        }
        match codes.remember {
            0 => println!("Every time."),
            hours => println!("After a right one, not again from that address for {hours} hours."),
        }
    };
    if let Some(mut codes) = Codes::load(folder)? {
        ensure!(
            !trusted.is_empty() || remember.is_some(),
            "Codes are set up already. Give --trust or --remember to change who is asked, or --off first for a new key"
        );
        if !trusted.is_empty() {
            codes.trusted = trusted;
        }
        codes.remember = remember.unwrap_or(codes.remember);
        codes.save()?;
        list(&codes);
        return Ok(());
    }
    let key: [u8; 20] = rand::random();
    let codes = Codes {
        folder: folder.into(),
        key: Zeroizing::new(key.to_vec()),
        trusted,
        remember: remember.unwrap_or(REMEMBER),
    };
    let text = Zeroizing::new(BASE32_NOPAD.encode(&key));
    let link = Zeroizing::new(format!(
        "otpauth://totp/BreezeRDP:{user}?secret={}&issuer=BreezeRDP",
        text.as_str()
    ));
    println!("Add this key to an app for codes, for example Google Authenticator:");
    // The key must not be in the arguments, where others can read it.
    let drawn = Command::new("qrencode")
        .args(["-t", "ANSIUTF8"])
        .stdin(Stdio::piped())
        .spawn();
    if let Ok(mut qr) = drawn {
        let _ = qr.stdin.take().expect("piped").write_all(link.as_bytes());
        qr.wait()?;
    }
    println!("{}\n{}", link.as_str(), text.as_str());
    let mut lines = std::io::stdin().lock().lines();
    for _ in 0..3 {
        print!("The code it shows now: ");
        std::io::stdout().flush()?;
        let Some(line) = lines.next() else { break };
        let code: String = line?.split_whitespace().collect();
        if codes.accepts(&code, SystemTime::now())? {
            codes.save()?;
            println!("\nFrom the next sign-in on, a code is needed after the password.");
            list(&codes);
            println!("Without the app: breezerdp session code --off, on this computer.");
            return Ok(());
        }
        println!("That is not right. Is the clock of this computer?");
    }
    bail!("Nothing was changed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_count_once_and_only_in_their_time() {
        // From RFC 6238, with the last six of its eight digits.
        let key = b"12345678901234567890";
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(digits(key, time / STEP), code);
        }
        let folder = std::env::temp_dir().join(format!("breeze-code-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(Codes::load(&folder).unwrap().is_none());
        let new = Codes {
            folder: folder.clone(),
            key: Zeroizing::new(key.to_vec()),
            trusted: vec![
                "10.0.0.0/8".parse().unwrap(),
                "2001:db8::/48".parse().unwrap(),
            ],
            remember: 2,
        };
        new.save().unwrap();
        let codes = Codes::load(&folder).unwrap().unwrap();
        let at = |time| UNIX_EPOCH + Duration::from_secs(time);
        let ask = |code: &str, time| codes.accepts(code, at(time)).unwrap();
        assert!(!ask("", 59) && !ask("28708", 59) && !ask("287083", 59));
        assert!(!ask("287082", 59 + 61), "too late");
        assert!(ask("287082", 59 + 30), "a slow clock");
        assert!(!ask("287082", 59), "used");
        // Also after a restart, and nothing from before it.
        let codes = Codes::load(&folder).unwrap().unwrap();
        assert!(!codes.accepts("287082", at(59)).unwrap());
        assert!(!codes.accepts(&digits(key, 0), at(29)).unwrap());
        assert!(codes.accepts(&digits(key, 2), at(61)).unwrap());

        let spares = |then, now| codes.spares((codes.mark(), at(then)), at(now));
        assert!(spares(60, 60 + 7199) && !spares(60, 60 + 7200) && !spares(60, 59));
        assert!(!codes.spares(([0; 32], at(60)), at(60)), "another key");
        assert!(
            !Codes {
                remember: 0,
                ..codes
            }
            .spares((new.mark(), at(60)), at(60))
        );
        let codes = new;

        let asks = |a: &str| codes.asks(Visitor::Address(a.parse().unwrap()));
        assert!(!asks("10.255.0.1") && asks("11.0.0.1") && asks("::a00:1"));
        assert!(!asks("2001:db8:0:9::") && asks("2001:db8:1::"));
        assert!("10.0.0.0/33".parse::<Net>().is_err() && "home".parse::<Net>().is_err());
        assert_eq!(
            "10.0.0.1".parse::<Net>().unwrap().to_string(),
            "10.0.0.1/32"
        );

        // Whatever is wrong with the files, nobody gets in.
        fs::write(folder.join("code-used"), "x").unwrap();
        assert!(codes.accepts(&digits(key, 9), at(270)).is_err());
        write_private(&folder.join("code"), b"no key").unwrap();
        assert!(Codes::load(&folder).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}
