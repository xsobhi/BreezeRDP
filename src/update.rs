//! Updates: the latest release on GitHub names its installer in a text signed
//! with our own key. Nothing is fetched or installed before the person asks.
use anyhow::{Context, Result, bail, ensure};
use ring::signature::{ED25519, UnparsedPublicKey};

/// Its other half signs in `packaging/sign-update.sh` and is not in this repository.
const KEY: &str = "b2533fb52e661bee1a9801d844133ff455fa38b3b520c15ca0703abdcc1a4e3a";
const HOME: &str = "https://github.com/xsobhi/BreezeRDP/releases/latest";

type Version = [u32; 3];

/// A newer version that the key vouches for.
#[derive(Clone, Debug, PartialEq)]
pub struct Newer {
    pub version: String,
    file: String,
    size: u64,
    hash: String,
}

fn number(version: &str) -> Option<Version> {
    let parts: Vec<u32> = version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// None: this program is not older. An older text, however well signed, never
/// leads back to an older program.
fn read(text: &[u8], signature: &str, key: &str, own: &str) -> Result<Option<Newer>> {
    let bytes = |hex: &str| -> Option<Vec<u8>> {
        let hex = hex.trim().as_bytes();
        hex.chunks(2)
            .map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok())
            .collect()
    };
    let key = bytes(key).context("Unreadable key")?;
    let signature = bytes(signature).context("The update's signature is unreadable.")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(text, &signature)
        .map_err(|_| anyhow::anyhow!("The update has a wrong signature. Nothing was installed."))?;
    let words: Vec<&str> = std::str::from_utf8(text)?.split_whitespace().collect();
    let ["BreezeRDP", version, file, size, hash] = words[..] else {
        bail!("The update has an unknown format.");
    };
    let known = number(version).context("The update has no version.")?;
    ensure!(
        file == format!("BreezeRDP-{version}-x64.msi") && hash.len() == 64,
        "The update has an unknown format."
    );
    Ok((Some(known) > number(own)).then(|| Newer {
        version: version.into(),
        file: file.into(),
        size: size.parse().unwrap_or(0),
        hash: hash.to_lowercase(),
    }))
}

#[cfg(windows)]
pub use windows::Updates;

#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn only_newer_versions_with_our_signature() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let key = hex(pair.public_key().as_ref());
        let text = |version: &str| {
            let hash = "ab".repeat(32);
            format!("BreezeRDP {version}\nBreezeRDP-{version}-x64.msi 5000 {hash}\n")
        };
        let ask = |text: &str, own: &str| {
            let signature = hex(pair.sign(text.as_bytes()).as_ref());
            read(text.as_bytes(), &signature, &key, own)
        };
        let newer = ask(&text("0.10.0"), "0.9.9").unwrap().unwrap();
        assert_eq!((&*newer.version, newer.size), ("0.10.0", 5000));
        for own in ["0.10.0", "0.10.1", "1.0.0"] {
            assert_eq!(ask(&text("0.10.0"), own).unwrap(), None);
        }
        // Changed after signing, signed with another key, or no signature.
        let signature = hex(pair.sign(text("0.7.0").as_bytes()).as_ref());
        assert!(read(text("0.8.0").as_bytes(), &signature, &key, "0.6.0").is_err());
        assert!(read(text("0.7.0").as_bytes(), &signature, KEY, "0.6.0").is_err());
        for wrong in ["", "zz", "é"] {
            assert!(read(text("0.7.0").as_bytes(), wrong, &key, "0.6.0").is_err());
        }
        // A file name that leads elsewhere.
        let odd = text("0.7.0").replace("BreezeRDP-0", "..\\BreezeRDP-0");
        assert!(ask(&odd, "0.6.0").is_err());
        assert!(ask(&text("0.7"), "0.6.0").is_err() && ask("", "0.6.0").is_err());
    }

    #[test]
    #[cfg(windows)]
    fn a_checked_file_cannot_be_changed() {
        let path = std::env::temp_dir().join(format!("breeze-update-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let mut newer = Newer {
            version: String::new(),
            file: String::new(),
            size: 3,
            hash: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let file = windows::check(&newer, &path).unwrap();
        assert!(std::fs::write(&path, b"abd").is_err() && std::fs::remove_file(&path).is_err());
        drop(file);
        newer.size = 2;
        assert!(windows::check(&newer, &path).is_err());
        std::fs::write(&path, b"abd").unwrap();
        newer.size = 3;
        assert!(windows::check(&newer, &path).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    /// By hand: the internet as it is.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn github_answers() {
        println!("{:?}", windows::fetch("update.txt", 4096, None));
        println!("{:?}", windows::fetch("no-such-file", 4096, None));
    }
}
