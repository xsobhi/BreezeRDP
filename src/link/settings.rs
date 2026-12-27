//! What the owner set on the far computer, in one private file.
use super::{keys, list, target::Target};
use anyhow::{Context, Result};
use std::path::Path;

const SETTINGS: &str = "settings";

/// How this computer is reached, and what its visitors get.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub server: String,
    pub udp: bool,
    /// What the owner of the meeting server gave to this computer.
    pub word: String,
    pub to: Target,
    /// The name that devices see.
    pub name: String,
}

/// The settings as they are in the file, and whether Link is on.
pub fn load(folder: &Path) -> Result<Option<(Settings, bool)>> {
    let Some(bytes) = keys::read(&folder.join(SETTINGS))? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    let get = |key: &str| {
        let mut lines = text.lines().filter_map(|l| l.split_once('='));
        lines.find(|l| l.0 == key).map(|l| l.1.to_owned())
    };
    let read = || {
        let to = match get("to")?.as_str() {
            "host" => Target::Host,
            port => Target::Port(port.parse().ok()?),
        };
        let settings = Settings {
            server: get("server")?,
            udp: get("udp")? == "yes",
            word: get("word")?,
            to,
            name: list::clean(&get("name")?),
        };
        Some((settings, get("on")? == "yes"))
    };
    read()
        .map(Some)
        .context("The settings of Link are damaged. Run: breezerdp link on --new-server")
}

pub fn save(folder: &Path, s: &Settings, on: bool) -> Result<()> {
    let yes = |b| if b { "yes" } else { "no" };
    let to = match s.to {
        Target::Host => "host".into(),
        Target::Port(port) => port.to_string(),
    };
    let (server, udp, word, name, on) = (&s.server, yes(s.udp), &s.word, &s.name, yes(on));
    let text = format!("server={server}\nudp={udp}\nword={word}\nto={to}\nname={name}\non={on}\n");
    keys::write(&folder.join(SETTINGS), text.as_bytes(), false)
}

/// The line the meeting server's owner gives out: `https://name/#word`, with
/// `#udp` behind it if that server also answers on UDP 7842.
pub fn server_line(line: &str) -> Option<(String, String, bool)> {
    let mut parts = line.trim().split('#');
    let (server, word, more) = (parts.next()?, parts.next()?, parts.next());
    let fine = server.starts_with("https://")
        && !server.contains(|c: char| c.is_whitespace() || c.is_control())
        && server.len() <= 200
        && word.len() >= 16
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && matches!(more, None | Some("udp"))
        && parts.next().is_none();
    fine.then(|| (server.into(), word.into(), more.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn settings_come_back_and_bad_lines_do_not_pass() {
        let folder = crate::link::tests::scratch();
        assert!(load(&folder).unwrap().is_none());
        for (to, on) in [(Target::Host, true), (Target::Port(3389), false)] {
            let settings = Settings {
                server: "https://meet.example/".into(),
                udp: on,
                word: "w".repeat(20),
                to,
                name: "My PC".into(),
            };
            save(&folder, &settings, on).unwrap();
            assert_eq!(load(&folder).unwrap(), Some((settings, on)));
        }
        fs::remove_dir_all(&folder).unwrap();
        let word = "abcdefghij-LMNOP_1";
        let good = server_line(&format!(" https://meet.example/#{word}#udp\n")).unwrap();
        assert_eq!(good, ("https://meet.example/".into(), word.into(), true));
        assert!(
            !server_line(&format!("https://meet.example/#{word}"))
                .unwrap()
                .2
        );
        for bad in [
            "",
            "https://meet.example/",
            "https://meet.example/#short",
            "https://a/#abcdefghijklmnop#tcp",
        ] {
            assert!(server_line(bad).is_none(), "{bad}");
        }
        assert!(server_line(&format!("http://meet.example/#{word}")).is_none());
        assert!(server_line(&format!("https://meet.example/ x=y#{word}")).is_none());
    }
}
