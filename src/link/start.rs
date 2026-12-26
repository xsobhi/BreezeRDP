//! Keeps `breezerdp link run` going without a window.
use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "linux")]
pub fn on(_: &Path) -> Result<()> {
    use anyhow::{Context, ensure};
    let program = std::env::current_exe()?;
    let program = program
        .to_str()
        .context("The path of this program is not usable")?;
    ensure!(
        !program.contains(['\n', '\r', '"', '\\', '%', '$']),
        "Move BreezeRDP to a folder with a plain name first"
    );
    let text = format!(
        "[Unit]
Description=BreezeRDP Link, for paired devices
StartLimitIntervalSec=0

[Service]
ExecStart=\"{program}\" link run
Restart=always
RestartSec=2
UMask=0077
NoNewPrivileges=yes

[Install]
WantedBy=default.target
"
    );
    crate::trust::write(&unit()?, text)?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT])?;
    systemctl(&["restart", UNIT])?;
    println!("On, also after a restart. Pair a device with: breezerdp link show");
    let user = std::env::var("USER").unwrap_or_default();
    if !Path::new("/var/lib/systemd/linger").join(user).exists() {
        println!("It runs while you are signed in. For always, run: loginctl enable-linger");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn off() -> Result<()> {
    if !unit()?.exists() {
        return Ok(());
    }
    systemctl(&["disable", "--now", UNIT])
}

#[cfg(target_os = "linux")]
const UNIT: &str = "breezerdp-link.service";

#[cfg(target_os = "linux")]
fn unit() -> Result<std::path::PathBuf> {
    // systemd looks next to our settings folder.
    let ours = crate::trust::config_file("")?;
    let base = ours.parent().unwrap_or(&ours);
    Ok(base.join("systemd/user").join(UNIT))
}

#[cfg(target_os = "linux")]
fn systemctl(args: &[&str]) -> Result<()> {
    let done = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?;
    anyhow::ensure!(done.success(), "systemctl --user {} failed", args.join(" "));
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn on(#[cfg_attr(not(windows), allow(unused_variables))] folder: &Path) -> Result<()> {
    #[cfg(windows)]
    if super::service::folder().is_some() {
        for _ in 0..40 {
            if super::command::running(folder) {
                println!("On, also with nobody signed in. Pair a device with: breezerdp link show");
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        anyhow::bail!("The service \"BreezeRDP Link\" does not run. Start it in services.msc.");
    }
    println!("On. Keep this running in a window: breezerdp link run");
    println!("Then pair a device with: breezerdp link show");
    Ok(())
}

/// A running one notices by itself.
#[cfg(not(target_os = "linux"))]
pub fn off() -> Result<()> {
    Ok(())
}

/// Before the first settings are written.
pub fn prepare() -> Result<()> {
    #[cfg(windows)]
    super::service::prepare()?;
    Ok(())
}
