//! Explicit handoff for a Windows-to-Windows connection. No password is
//! passed to the process or stored in an .rdp file.
use anyhow::{Result, ensure};
use std::net::IpAddr;

#[derive(clap::Args)]
pub struct WindowsClient {
    /// DNS name or IP address. Omit to open Microsoft's connection dialog
    pub(crate) host: Option<String>,
    #[arg(long, default_value_t=3389,value_parser=clap::value_parser!(u16).range(1..))]
    pub(crate) port: u16,
    /// Start full-screen
    #[arg(long, conflicts_with = "multimon")]
    pub(crate) fullscreen: bool,
    /// Use the Windows client's multi-monitor mode
    #[arg(long)]
    pub(crate) multimon: bool,
}

impl WindowsClient {
    fn arguments(&self) -> Result<Vec<String>> {
        let mut args = Vec::new();
        if let Some(host) = &self.host {
            let name = match host.parse::<IpAddr>() {
                Ok(IpAddr::V6(v)) => format!("[{v}]"),
                Ok(IpAddr::V4(v)) => v.to_string(),
                Err(_) => {
                    ensure!(
                        host.len() <= 253
                            && host.split('.').all(|label| !label.is_empty()
                                && label.len() <= 63
                                && !label.starts_with('-')
                                && !label.ends_with('-')
                                && label
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')),
                        "Expected an IP address or DNS name. Pass the port separately."
                    );
                    host.clone()
                }
            };
            args.push(format!("/v:{name}:{}", self.port));
            args.push("/prompt".into());
        } else {
            ensure!(self.port == 3389, "Provide a host with --port");
        }
        if self.fullscreen {
            args.push("/f".into());
        }
        if self.multimon {
            args.push("/multimon".into());
        }
        Ok(args)
    }

    #[cfg(windows)]
    pub fn launch(&self) -> Result<()> {
        use anyhow::Context;
        let root = std::env::var_os("SystemRoot").context("Missing Windows system root")?;
        let path = std::path::PathBuf::from(root)
            .join("System32")
            .join("mstsc.exe");
        ensure!(
            path.is_absolute() && path.is_file(),
            "Microsoft Remote Desktop Connection is unavailable"
        );
        let args = self.arguments()?;
        std::process::Command::new(path)
            .args(args)
            .spawn()
            .context("Opening Microsoft Remote Desktop Connection")?;
        Ok(())
    }
}

#[test]
fn explicit_windows_handoff() {
    let mut c = WindowsClient {
        host: Some("workstation.local".into()),
        port: 3389,
        fullscreen: true,
        multimon: false,
    };
    assert_eq!(
        c.arguments().unwrap(),
        ["/v:workstation.local:3389", "/prompt", "/f"]
    );
    c.host = Some("fd00::1".into());
    assert_eq!(c.arguments().unwrap()[0], "/v:[fd00::1]:3389");
    for invalid in [
        "server /admin",
        "/restrictedAdmin",
        "host:3389",
        "host\nother",
        "-host",
        "..",
    ] {
        c.host = Some(invalid.into());
        assert!(c.arguments().is_err());
    }
}
