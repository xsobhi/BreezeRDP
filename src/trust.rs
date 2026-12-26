//! Which computers a person decided to trust, one line per address:
//! `host:port  sha256-or-dash  nla|tls`. No user names and no passwords.
use crate::auth::{self, Certificate};
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

type Pin = [u8; 32];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Known {
    /// None: the system trusted the certificate, so nobody was asked.
    pub pin: Option<Pin>,
    pub nla: bool,
}

/// What a look at the computer, without any sign-in, showed.
#[derive(Clone, Debug)]
pub struct Seen {
    pub certificate: Certificate,
    pub system: bool,
    pub nla: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Doubt {
    First,
    Changed(Pin),
    /// The certificate is fine, only the weaker sign-in is new.
    Downgrade,
}

/// A question only a person can answer. No secret leaves before the answer.
#[derive(Clone, Debug)]
pub struct Question {
    pub address: String,
    pub seen: Seen,
    pub doubt: Doubt,
    /// NLA was used here before and is not offered now.
    pub downgrade: bool,
    /// The list was unreadable in places: "first time" may not be true.
    pub damaged: bool,
}

/// For what need not follow a person to other computers.
pub fn local_folder() -> Result<PathBuf> {
    match std::env::var_os("LOCALAPPDATA") {
        Some(base) if cfg!(windows) && !base.is_empty() => {
            Ok(PathBuf::from(base).join("BreezeRDP"))
        }
        _ => config_file(""),
    }
}

pub fn config_file(name: &str) -> Result<PathBuf> {
    let var = |v: &str| std::env::var_os(v).filter(|s| !s.is_empty());
    let home = || var("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".config")))
    };
    Ok(base
        .context("No settings folder for this user")?
        .join("BreezeRDP")
        .join(name))
}

/// A missing file is empty. Any other failure is an error, never "empty".
pub fn read(path: &Path) -> Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

/// Replace the file in one step, so a crash leaves the old or the new list.
pub fn write(path: &Path, text: impl AsRef<[u8]>) -> Result<()> {
    let save = || {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let draft = path.with_extension(format!("{}.new", std::process::id()));
        fs::write(&draft, &text)?;
        fs::rename(&draft, path)
    };
    save().with_context(|| format!("Cannot save {}", path.display()))
}

pub fn address(host: &str, port: u16) -> String {
    let host = host.trim().to_ascii_lowercase();
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub struct Store {
    path: PathBuf,
    entries: Vec<(String, Known)>,
    damaged: bool,
}

impl Store {
    pub fn open() -> Result<Self> {
        Self::load(config_file("trusted.txt")?)
    }

    pub fn load(path: PathBuf) -> Result<Self> {
        let mut store = Self {
            entries: Vec::new(),
            damaged: false,
            path,
        };
        for line in read(&store.path)?.lines().filter(|l| !l.trim().is_empty()) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let entry = match fields.as_slice() {
                [address, pin, mode @ ("nla" | "tls")] => match *pin {
                    "-" => Some(None),
                    pin => auth::parse_pin(pin).ok().map(Some),
                }
                .map(|pin| {
                    let nla = *mode == "nla";
                    (address.to_string(), Known { pin, nla })
                }),
                _ => None,
            };
            match entry {
                Some(entry) => store.entries.push(entry),
                None => store.damaged = true,
            }
        }
        Ok(store)
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, address: &str) -> Option<Known> {
        // The last line wins, also in a file somebody edited by hand.
        let mut lines = self.entries.iter().rev();
        lines.find(|(a, _)| a == address).map(|(_, known)| *known)
    }

    fn set(&mut self, address: &str, known: Known) -> Result<()> {
        if self.get(address) == Some(known) {
            return Ok(());
        }
        self.entries.retain(|(a, _)| a != address);
        self.entries.push((address.into(), known));
        let mut text = String::new();
        for (address, known) in &self.entries {
            let pin = known.pin.map_or("-".into(), |p| auth::format_pin(&p));
            let mode = if known.nla { "nla" } else { "tls" };
            text += &format!("{address} {pin} {mode}\n");
        }
        write(&self.path, &text)
    }

    /// None: go on, nothing to ask.
    pub fn question(&self, address: &str, seen: &Seen) -> Option<Question> {
        let known = self.get(address);
        let pin = known.and_then(|k| k.pin);
        let downgrade = known.is_some_and(|k| k.nla) && !seen.nla;
        let doubt = match pin {
            Some(pin) if pin != seen.certificate.pin => Doubt::Changed(pin),
            None if !seen.system => Doubt::First,
            _ if downgrade => Doubt::Downgrade,
            _ => return None,
        };
        Some(Question {
            address: address.into(),
            seen: seen.clone(),
            doubt,
            downgrade,
            damaged: self.damaged && known.is_none(),
        })
    }

    /// Call only after a person said yes to the question.
    pub fn accept(&mut self, question: &Question) -> Result<()> {
        // A system-trusted certificate is renewed by its authority. Pinning it
        // because of a downgrade question would raise a false alarm later.
        let system = question.doubt == Doubt::Downgrade && question.seen.system;
        let kept = self.get(&question.address).and_then(|k| k.pin);
        let pin = if system {
            kept
        } else {
            Some(question.seen.certificate.pin)
        };
        let nla = question.seen.nla;
        self.set(&question.address, Known { pin, nla })
    }

    /// Remember NLA after a verified connection, so losing it is noticed.
    pub fn saw_nla(&mut self, address: &str) -> Result<()> {
        let pin = self.get(address).and_then(|k| k.pin);
        self.set(address, Known { pin, nla: true })
    }
}

/// "ab12 cd34 …" on two lines, to compare by eye.
pub fn readable(pin: &Pin) -> String {
    let hex = auth::format_pin(pin);
    let group = |s: &str| {
        let parts: Vec<&str> = (0..s.len()).step_by(4).map(|i| &s[i..i + 4]).collect();
        parts.join(" ")
    };
    format!("{}\n{}", group(&hex[..32]), group(&hex[32..]))
}

impl Question {
    pub fn title(&self) -> &'static str {
        match self.doubt {
            Doubt::First => "Do you trust this computer?",
            Doubt::Changed(_) => "Warning: the certificate has changed",
            Doubt::Downgrade => "Warning: weaker sign-in than before",
        }
    }

    pub fn is_warning(&self) -> bool {
        self.doubt != Doubt::First || self.downgrade || self.damaged
    }

    pub fn explain(&self) -> Vec<&'static str> {
        let mut lines = vec![match self.doubt {
            Doubt::First => {
                "First connection. Nobody has vouched for this certificate, which is normal for your own computers. If you can, compare the fingerprint with the one shown on that computer. Your password has not been sent."
            }
            Doubt::Changed(_) => {
                "This computer showed a different certificate last time. That happens after a reinstall or a renewed certificate, but also when somebody sits in between to catch your password. Trust it only if you know why it changed. Your password has not been sent."
            }
            Doubt::Downgrade => {
                "The certificate is the one you know. Your password has not been sent."
            }
        }];
        if self.damaged {
            lines.push(
                "The list of trusted computers was damaged, so BreezeRDP cannot tell whether you trusted this one before.",
            );
        }
        if self.downgrade {
            lines.push(
                "It used Network Level Authentication (NLA) before and does not offer it now. Go on only if you changed that setting on the computer.",
            );
        } else if !self.seen.nla {
            lines.push(
                "It does not offer NLA: after you trust it, it receives your password over the encrypted connection.",
            );
        }
        lines
    }
}

/// The same question in a terminal. Anything but a clear yes is a no.
pub fn ask_in_terminal(question: &Question) -> Result<bool> {
    use std::io::{IsTerminal, Write};
    let seen = &question.seen.certificate;
    eprintln!("\n{}\n", question.title());
    eprintln!("Computer     {}", question.address);
    eprintln!("Name         {}", seen.name);
    eprintln!("Issued by    {}", seen.issuer);
    eprintln!("Valid        {} to {}", seen.from, seen.until);
    eprintln!("SHA-256\n{}", readable(&seen.pin));
    if let Doubt::Changed(old) = &question.doubt {
        eprintln!("Trusted before\n{}", readable(old));
    }
    for line in question.explain() {
        eprintln!("\n{line}");
    }
    anyhow::ensure!(
        std::io::stdin().is_terminal(),
        "The certificate is not trusted yet. Connect once from a terminal or the window, or pass --pin."
    );
    eprint!("\nTrust this computer? Type yes to go on: ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(byte: u8, system: bool, nla: bool) -> Seen {
        Seen {
            certificate: Certificate {
                pin: [byte; 32],
                name: "CN=test".into(),
                issuer: "CN=test".into(),
                from: "2026-01-01".into(),
                until: "2027-01-01".into(),
            },
            system,
            nla,
        }
    }

    fn scratch() -> PathBuf {
        let id = rand::random::<u64>();
        std::env::temp_dir()
            .join(format!("breezerdp-test-{id:x}"))
            .join("trusted.txt")
    }

    fn cleanup(path: &Path) {
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn first_same_changed() {
        let path = scratch();
        let at = address("Desk.Example", 3389);
        let mut store = Store::load(path.clone()).unwrap();
        let q = store.question(&at, &seen(1, false, true)).unwrap();
        assert_eq!((&q.doubt, q.damaged), (&Doubt::First, false));
        store.accept(&q).unwrap();

        let mut store = Store::load(path.clone()).unwrap();
        assert!(store.question(&at, &seen(1, false, true)).is_none());
        // Another port is another computer.
        let other = address("desk.example", 3390);
        assert!(store.question(&other, &seen(1, false, true)).is_some());
        // A new certificate is always a question, even one the system trusts.
        for system in [false, true] {
            let q = store.question(&at, &seen(2, system, true)).unwrap();
            assert_eq!(q.doubt, Doubt::Changed([1; 32]));
        }
        // Asking alone changes nothing. Accepting does.
        assert_eq!(store.get(&at).unwrap().pin, Some([1; 32]));
        let q = store.question(&at, &seen(2, false, true)).unwrap();
        store.accept(&q).unwrap();
        let store = Store::load(path.clone()).unwrap();
        assert!(store.question(&at, &seen(2, false, true)).is_none());
        assert!(store.question(&at, &seen(1, false, true)).is_some());
        cleanup(&path);
    }

    #[test]
    fn losing_nla_is_a_question() {
        let path = scratch();
        let mut store = Store::load(path.clone()).unwrap();
        // Remembered with a trusted certificate from the system.
        assert!(store.question("a:3389", &seen(1, true, true)).is_none());
        store.saw_nla("a:3389").unwrap();
        // The authority renews certificates: no question.
        assert!(store.question("a:3389", &seen(9, true, true)).is_none());
        let q = store.question("a:3389", &seen(1, true, false)).unwrap();
        assert_eq!((&q.doubt, q.downgrade), (&Doubt::Downgrade, true));
        store.accept(&q).unwrap();
        assert_eq!(store.get("a:3389").unwrap(), Known::default());
        assert!(store.question("a:3389", &seen(1, true, false)).is_none());

        // The same with a self-signed certificate, and together with a change.
        let q = store.question("b:3389", &seen(3, false, true)).unwrap();
        store.accept(&q).unwrap();
        let q = store.question("b:3389", &seen(3, false, false)).unwrap();
        assert_eq!((&q.doubt, q.downgrade), (&Doubt::Downgrade, true));
        let q = store.question("b:3389", &seen(4, false, false)).unwrap();
        assert_eq!((&q.doubt, q.downgrade), (&Doubt::Changed([3; 32]), true));
        // Offering NLA again is no reason to ask.
        store.saw_nla("b:3389").unwrap();
        assert!(store.question("b:3389", &seen(3, false, true)).is_none());
        cleanup(&path);
    }

    #[test]
    fn damaged_file_never_trusts() {
        let path = scratch();
        let good = auth::format_pin(&[5; 32]);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = format!(
            "good:3389 {good} nla\nbad:3389 {} nla\nhalf:3389 ab\n",
            "5".repeat(63)
        );
        fs::write(&path, [text.as_bytes(), &[0xff, 0xfe, b'\n']].concat()).unwrap();
        let store = Store::load(path.clone()).unwrap();
        assert!(store.question("good:3389", &seen(5, false, true)).is_none());
        for host in ["bad:3389", "half:3389"] {
            let q = store.question(host, &seen(5, false, true)).unwrap();
            assert!(q.damaged && q.doubt == Doubt::First);
        }
        cleanup(&path);
        // A folder in the way is an error, not an empty list.
        fs::create_dir_all(&path).unwrap();
        assert!(Store::load(path.clone()).is_err());
        cleanup(&path);
    }

    #[test]
    fn addresses() {
        assert_eq!(address(" HOST ", 3389), "host:3389");
        assert_eq!(address("fd00::1", 3389), "[fd00::1]:3389");
        assert_eq!(readable(&[0xab; 32]).lines().count(), 2);
    }
}
