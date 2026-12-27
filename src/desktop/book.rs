//! The saved computers. One per line, fields separated by tabs, never a password.
use crate::{Profile, trust, viewer::KeysGo};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// How the window of a computer starts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Start {
    /// As large as the screen allows, with its title bar. Versions before
    /// 0.7.3 had only this one, so a saved line without a word means it.
    Large,
    /// For a new computer, as with Windows' own client.
    #[default]
    Full,
    Size(usize, usize),
}

/// Everything a person can choose for a computer besides its name and user.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub profile: Profile,
    /// The clipboard is not shared.
    pub apart: bool,
    /// Its sound stays off.
    pub mute: bool,
    /// Keep pictures between sessions. Not chosen: if its password is saved.
    pub pictures: Option<bool>,
    /// Full screen covers all monitors.
    pub all: bool,
    pub fixed: bool,
    pub reconnect: bool,
    /// Fewer pictures and effects.
    pub saver: bool,
    pub start: Start,
    /// The first one is 1. Not chosen: the main one.
    pub monitor: Option<usize>,
    pub keys: KeysGo,
    pub udp: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            profile: Profile::Balanced,
            apart: false,
            mute: false,
            pictures: None,
            all: false,
            fixed: false,
            reconnect: false,
            saver: false,
            start: Start::Full,
            monitor: None,
            keys: KeysGo::FullScreen,
            udp: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Computer {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub choices: Choices,
}

const APART: &str = "no clipboard";
const MUTE: &str = "no sound";
const ALL: &str = "all monitors";
const FIXED: &str = "fixed size";
const RECONNECT: &str = "reconnect";
const SAVER: &str = "data saver";
const FULL: &str = "full screen";
const SIZE: &str = "window ";
const MONITOR: &str = "monitor ";
const UDP: &str = "udp";
const PICTURES: [&str; 2] = ["no pictures", "pictures"];
const KEYS: [(&str, KeysGo); 2] = [
    ("keys always", KeysGo::Always),
    ("keys never", KeysGo::Never),
];

impl Computer {
    pub fn parse(line: &str) -> Option<Self> {
        // The fields after these are missing in lines from older versions.
        let fields = line.split('\t').collect::<Vec<_>>();
        let [name, host, port, user, profile, ref rest @ ..] = fields[..] else {
            return None;
        };
        let value = |start| rest.iter().find_map(|field| field.strip_prefix(start));
        let size = value(SIZE).and_then(|s| crate::viewer::size(s).ok());
        Some(Self {
            name: name.into(),
            host: host.into(),
            port: port.parse().ok()?,
            user: user.into(),
            choices: Choices {
                profile: Profile::ALL.into_iter().find(|p| p.label() == profile)?,
                apart: rest.contains(&APART),
                mute: rest.contains(&MUTE),
                pictures: [false, true]
                    .into_iter()
                    .find(|on| rest.contains(&PICTURES[usize::from(*on)])),
                all: rest.contains(&ALL),
                fixed: rest.contains(&FIXED),
                reconnect: rest.contains(&RECONNECT),
                saver: rest.contains(&SAVER),
                start: if rest.contains(&FULL) {
                    Start::Full
                } else {
                    size.map_or(Start::Large, |(w, h)| Start::Size(w, h))
                },
                monitor: value(MONITOR).and_then(|n| n.parse().ok()),
                keys: KEYS
                    .into_iter()
                    .find(|(word, _)| rest.contains(word))
                    .map_or(KeysGo::FullScreen, |(_, keys)| keys),
                udp: rest.contains(&UDP),
            },
        })
    }

    pub fn line(&self) -> String {
        let field = |s: &str| s.replace(char::is_control, " ").trim().to_string();
        let c = &self.choices;
        let mut fields = vec![
            field(&self.name),
            field(&self.host),
            self.port.to_string(),
            field(&self.user),
            c.profile.label().into(),
        ];
        let mut add = |on: bool, word: &str| {
            if on {
                fields.push(word.into());
            }
        };
        add(c.apart, APART);
        add(c.mute, MUTE);
        if let Some(on) = c.pictures {
            add(true, PICTURES[usize::from(on)]);
        }
        add(c.all, ALL);
        add(c.fixed, FIXED);
        add(c.reconnect, RECONNECT);
        add(c.saver, SAVER);
        match c.start {
            Start::Large => {}
            Start::Full => add(true, FULL),
            Start::Size(w, h) => add(true, &format!("{SIZE}{w}x{h}")),
        }
        if let Some(n) = c.monitor {
            add(true, &format!("{MONITOR}{n}"));
        }
        for (word, keys) in KEYS {
            add(c.keys == keys, word);
        }
        add(c.udp, UDP);
        fields.join("\t") + "\n"
    }
}

/// Puts a newly paired computer in the list. What was saved before stays, also
/// under the same name.
pub fn paired(list: &mut Vec<Computer>, host: &str, name: &str) {
    if list.iter().any(|c| c.host == host) {
        return;
    }
    let names = std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name} {i}")));
    let free = |n: &String| list.iter().all(|c| c.name != *n);
    let name = names.into_iter().find(free).unwrap_or_default();
    list.push(Computer {
        name,
        host: host.into(),
        port: 3389,
        user: String::new(),
        choices: Choices::default(),
    });
}

/// The computers, and a copy of the file if a part of it could not be read:
/// the next save writes only what was understood.
pub fn load(path: &Path) -> Result<(Vec<Computer>, Option<PathBuf>)> {
    let text = trust::read(path)?;
    let lines = || text.lines().filter(|l| !l.trim().is_empty());
    let list: Vec<_> = lines().filter_map(Computer::parse).collect();
    let is_text = std::fs::read(path).is_ok_and(|bytes| String::from_utf8(bytes).is_ok());
    if list.len() == lines().count() && (is_text || text.is_empty()) {
        return Ok((list, None));
    }
    let aside = (1..)
        .map(|n| path.with_extension(format!("damaged-{n}.txt")))
        .find(|p| !p.exists())
        .context("No name left")?;
    std::fs::copy(path, &aside)
        .with_context(|| format!("Cannot copy {} to {}", path.display(), aside.display()))?;
    let text: String = list.iter().map(Computer::line).collect();
    trust::write(path, &text)?;
    Ok((list, Some(aside)))
}

pub fn damaged(aside: &Path) -> String {
    format!(
        "A part of the saved computers could not be read. The file was kept as {}",
        aside.display()
    )
}
