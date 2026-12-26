//! The computers that may use this server: a name and the hash of a secret
//! word for each, one per line.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

#[derive(Debug)]
pub struct Homes(pub PathBuf);

pub struct Home {
    pub name: String,
    hash: String,
}

fn hash(word: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(word))
}

impl Homes {
    pub fn load(&self) -> Result<Vec<Home>> {
        let text = match fs::read_to_string(&self.0) {
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            text => text.with_context(|| format!("Cannot read {}", self.0.display()))?,
        };
        let line = |l: &str| {
            let (name, hash) = l.split_once('\t')?;
            let (name, hash) = (name.into(), hash.into());
            Some(Home { name, hash })
        };
        Ok(text.lines().filter_map(line).collect())
    }

    /// The name of the computer that has this word.
    pub fn find(&self, word: &str) -> Option<String> {
        let hash = hash(word);
        let all = self.load().inspect_err(|e| eprintln!("{e:#}")).ok()?;
        Some(all.into_iter().find(|h| h.hash == hash)?.name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.load()
            .is_ok_and(|all| all.iter().any(|h| h.name == name))
    }

    /// Returns the word, which is kept nowhere.
    pub fn add(&self, name: &str) -> Result<String> {
        let mut all = self.load()?;
        ensure!(
            !name.is_empty() && name.len() <= 60 && !name.contains(char::is_control),
            "Give the computer a short name"
        );
        ensure!(
            all.iter().all(|h| h.name != name),
            "There is a computer called {name} already"
        );
        let word = data_encoding::BASE32_NOPAD
            .encode(&rand::random::<[u8; 15]>())
            .to_lowercase();
        let (name, hash) = (name.into(), hash(&word));
        all.push(Home { name, hash });
        self.save(&all)?;
        Ok(word)
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        let mut all = self.load()?;
        let before = all.len();
        all.retain(|h| h.name != name);
        ensure!(all.len() < before, "There is no computer called {name}");
        self.save(&all)
    }

    fn save(&self, all: &[Home]) -> Result<()> {
        let folder = self.0.parent().context("No folder")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let draft = self.0.with_extension("new");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&draft)?;
        for home in all {
            writeln!(file, "{}\t{}", home.name, home.hash)?;
        }
        file.sync_all()?;
        Ok(fs::rename(draft, &self.0)?)
    }
}

#[cfg(test)]
pub fn scratch() -> Homes {
    let name = format!("breezerdp-meet-{:x}", rand::random::<u64>());
    Homes(std::env::temp_dir().join(name).join("computers"))
}

#[test]
fn a_word_belongs_to_one_computer_until_it_is_removed() {
    let homes = scratch();
    let (a, b) = (homes.add("Home").unwrap(), homes.add("Work").unwrap());
    assert!(homes.add("Home").is_err() && homes.add("a\tb").is_err());
    assert!(a.len() == 24 && a != b);
    assert_eq!(homes.find(&a).as_deref(), Some("Home"));
    assert!(!fs::read_to_string(&homes.0).unwrap().contains(&a));
    homes.remove("Home").unwrap();
    assert!(homes.find(&a).is_none() && homes.find("").is_none());
    assert_eq!(homes.find(&b).as_deref(), Some("Work"));
    fs::remove_dir_all(homes.0.parent().unwrap()).unwrap();
}
