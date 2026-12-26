#![allow(dead_code, unexpected_cfgs)]
#[path = "../../meet/src/door.rs"]
mod door;
#[path = "../../meet/src/front.rs"]
mod front;
#[path = "../../meet/src/homes.rs"]
mod homes;
#[path = "../../src/link/mod.rs"]
mod link;
#[path = "../../src/link/pass.rs"]
mod pass;

/// Stands in for the program's own; no test here writes there.
mod trust {
    use anyhow::{Result, bail};
    use std::path::{Path, PathBuf};
    pub fn local_folder() -> Result<PathBuf> {
        Ok(std::env::temp_dir().join("breezerdp-sec"))
    }
    pub fn config_file(_: &str) -> Result<PathBuf> {
        bail!("not here")
    }
    pub fn write(_: &Path, _: impl AsRef<[u8]>) -> Result<()> {
        bail!("not here")
    }
}

#[cfg(test)]
mod meet_tests;
