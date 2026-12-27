//! The devices that may come in. One line each: key, since when, name.
use super::{keys, now, pass::DEVICES};
use anyhow::{Result, ensure};
use iroh_base::PublicKey;
use std::path::Path;

const FILE: &str = "devices";
const LONGEST: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub key: PublicKey,
    pub since: u64,
    pub name: String,
}

/// A name comes from the other side: letters, digits and a few signs.
pub fn clean(name: &str) -> String {
    let fine = |c: &char| c.is_alphanumeric() || " -_.'()".contains(*c);
    let name: String = name.chars().filter(fine).take(LONGEST).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        "Device".into()
    } else {
        name
    }
}

pub fn load(folder: &Path) -> Result<Vec<Device>> {
    let bytes = keys::read(&folder.join(FILE))?.unwrap_or_default();
    let line = |line: &str| {
        let mut parts = line.splitn(3, '\t');
        Some(Device {
            key: PublicKey::from_z32(parts.next()?).ok()?,
            since: parts.next()?.parse().ok()?,
            name: clean(parts.next()?),
        })
    };
    // A damaged line lets nobody in.
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(line)
        .take(DEVICES)
        .collect())
}

fn save(folder: &Path, list: &[Device]) -> Result<()> {
    let line = |d: &Device| format!("{}\t{}\t{}\n", d.key.to_z32(), d.since, d.name);
    let text: String = list.iter().map(line).collect();
    keys::write(&folder.join(FILE), text.as_bytes(), false)
}

/// The name it got: another one if there is a device of that name already.
pub fn add(folder: &Path, key: PublicKey, name: &str) -> Result<String> {
    let _lock = keys::lock(folder)?;
    let mut list = load(folder)?;
    list.retain(|d| d.key != key);
    ensure!(
        list.len() < DEVICES,
        "There are {DEVICES} devices already. Remove one of them first"
    );
    let wanted = clean(name);
    let mut name = wanted.clone();
    let mut number = 2;
    while list
        .iter()
        .any(|d| d.name.to_lowercase() == name.to_lowercase())
    {
        name = format!("{wanted} {number}");
        number += 1;
    }
    list.push(Device {
        key,
        since: now(),
        name: name.clone(),
    });
    save(folder, &list)?;
    Ok(name)
}

/// Whether there was one of that name.
pub fn remove(folder: &Path, name: &str) -> Result<bool> {
    let _lock = keys::lock(folder)?;
    let mut list = load(folder)?;
    let before = list.len();
    list.retain(|d| d.name.to_lowercase() != name.trim().to_lowercase());
    let gone = list.len() < before;
    if gone {
        save(folder, &list)?;
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh_base::SecretKey;

    #[test]
    fn devices_come_and_go() {
        let folder = crate::link::tests::scratch();
        let key = |n| SecretKey::from_bytes(&[n; 32]).public();
        assert!(load(&folder).unwrap().is_empty());
        assert_eq!(
            add(&folder, key(1), " My\tlap\ntop \u{202e}!").unwrap(),
            "Mylaptop"
        );
        assert_eq!(add(&folder, key(2), "MYLAPTOP").unwrap(), "MYLAPTOP 2");
        // Paired again: the same device, not one more.
        assert_eq!(add(&folder, key(1), "").unwrap(), "Device");
        let keys = |list: Vec<Device>| list.iter().map(|d| d.key).collect::<Vec<_>>();
        assert_eq!(keys(load(&folder).unwrap()), [key(2), key(1)]);
        assert!(remove(&folder, "device").unwrap() && !remove(&folder, "device").unwrap());
        assert_eq!(keys(load(&folder).unwrap()), [key(2)]);
        // Damage takes access away and gives none.
        let text = format!(
            "{}\t5\nx\t5\tname\n\n{}\t5\tgood\n",
            key(3).to_z32(),
            key(4).to_z32()
        );
        keys::write(&folder.join(FILE), text.as_bytes(), false).unwrap();
        assert_eq!(keys(load(&folder).unwrap()), [key(4)]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
