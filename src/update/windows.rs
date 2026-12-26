//! The part of the update that talks to Windows and to the person.
use super::*;
use crate::{native::system_program, trust};
use egui::Ui;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

enum News {
    None,
    Newer(Newer),
    /// Windows' installer has started and waits for this program to end.
    Started,
}

#[derive(Default)]
pub struct Updates {
    work: Option<Receiver<Result<News>>>,
    newer: Option<Newer>,
    says: String,
}

/// Windows' own curl. Only HTTPS, also after a redirect.
pub(super) fn fetch(name: &str, limit: u64, to: Option<&Path>) -> Result<Vec<u8>> {
    let mut curl = Command::new(system_program("curl.exe")?);
    // First, or a settings file of the user would count.
    curl.args(["-q", "--fail", "--silent", "--location", "--tlsv1.2"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "20", "--speed-time", "60"])
        .args(["--speed-limit", "1", "--max-filesize", &limit.to_string()]);
    if let Some(path) = to {
        curl.arg("--output").arg(path);
    }
    let output = curl
        .arg(format!("{HOME}/download/{name}"))
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000) // No console.
        .output()
        .context("Updates need curl.exe, which is part of Windows since 2018.")?;
    match output.status.code() {
        Some(0) => Ok(output.stdout),
        Some(22) => bail!("The latest release has no signed update."),
        code => bail!("GitHub was not reached (curl {}).", code.unwrap_or(-1)),
    }
}

fn folder() -> Result<PathBuf> {
    Ok(trust::local_folder()?.join("update"))
}

fn look() -> Result<News> {
    let _ = fs::remove_dir_all(folder()?); // Of the last update.
    let text = fetch("update.txt", 4096, None)?;
    let signature = fetch("update.sig", 4096, None)?;
    let signature = String::from_utf8_lossy(&signature);
    let newer = read(&text, &signature, KEY, env!("CARGO_PKG_VERSION"))?;
    Ok(newer.map_or(News::None, News::Newer))
}

pub(super) fn check(newer: &Newer, path: &Path) -> Result<fs::File> {
    // Others may read it now, but not change it.
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    let mut hash = Sha256::new();
    let size = std::io::copy(&mut (&mut file).take(newer.size + 1), &mut hash)?;
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(
        size == newer.size && hash == newer.hash,
        "The download is damaged. Nothing was installed."
    );
    file.rewind()?;
    Ok(file)
}

fn install(newer: &Newer) -> Result<News> {
    fs::create_dir_all(folder()?)?;
    let path = folder()?.join(&newer.file);
    fetch(&newer.file, newer.size, Some(&path))?;
    let file = check(newer, &path)?;
    // As its input, the checked file stays locked until the installer ends.
    Command::new(system_program("msiexec.exe")?)
        .arg("/i")
        .arg(&path)
        .arg("/passive")
        .stdin(file)
        .spawn()?;
    Ok(News::Started)
}

/// The portable program is not where the installer puts it.
fn installed() -> bool {
    let program = std::env::current_exe().unwrap_or_default();
    std::env::var_os("ProgramFiles")
        .is_some_and(|base| program.parent() == Some(&Path::new(&base).join("BreezeRDP")))
}

impl Updates {
    fn start(&mut self, work: impl FnOnce() -> Result<News> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || sender.send(work()));
        self.work = Some(receiver);
    }

    /// Beside the version number.
    pub fn button(&mut self, ui: &mut Ui) {
        let idle = self.work.is_none() && self.newer.is_none();
        if ui
            .add_enabled(idle, egui::Button::new("Check for updates"))
            .clicked()
        {
            self.says = "Asking GitHub…".into();
            self.start(look);
        }
    }

    /// `busy`: a session is open, which an installation would end.
    pub fn show(&mut self, ui: &mut Ui, busy: bool) {
        if let Some(work) = &self.work {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
            if let Ok(news) = work.try_recv() {
                self.work = None;
                self.says = match news {
                    Ok(News::None) => "This is the latest version.".into(),
                    Ok(News::Newer(newer)) => {
                        self.newer = Some(newer);
                        String::new()
                    }
                    Ok(News::Started) => {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        "Installing…".into()
                    }
                    Err(e) => e.to_string(),
                };
            }
        }
        if !self.says.is_empty() {
            ui.label(&self.says);
        }
        let Some(newer) = self.newer.clone() else {
            return;
        };
        let installed = installed();
        ui.label(
            format!("Version {} is available. ", newer.version)
                + if installed {
                    "BreezeRDP closes, and Windows asks for permission. Open it again afterwards."
                } else {
                    "This copy was not installed. Get the new one from the download page."
                },
        );
        ui.horizontal(|ui| {
            let label = if installed {
                "Install"
            } else {
                "Open download page"
            };
            if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                self.newer = None;
                if installed {
                    self.says = "Downloading…".into();
                    self.start(move || install(&newer));
                } else if let Err(e) = system_program("rundll32.exe").and_then(|program| {
                    let page = ["url.dll,FileProtocolHandler", HOME];
                    Ok(Command::new(program).args(page).spawn()?)
                }) {
                    self.says = e.to_string();
                }
            }
            if ui.button("Later").clicked() {
                self.newer = None;
            }
        });
    }
}
