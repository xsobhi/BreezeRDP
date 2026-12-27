//! Link on Windows with nobody signed in: a service with an account of its own
//! that can do nothing else. It needs one yes of an administrator. After that
//! the person who turned it on changes everything without one.
use super::command;
use crate::native::system_program;
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
};

const NAME: &str = "BreezeRDPLink";

/// The settings and keys of the service. None: this program is not installed,
/// and whatever could replace it could then also run as the service.
pub fn folder() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let folder = program.parent()?;
    let text = folder.to_str()?.to_ascii_lowercase();
    text.ends_with(r":\program files\breezerdp")
        .then(|| folder.join("link-data"))
}

fn run(program: &str, args: &[&str]) -> Result<String> {
    use std::os::windows::process::CommandExt;
    let done = Command::new(system_program(program)?)
        .args(args)
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000) // No console window of its own.
        .output()?;
    let text = String::from_utf8_lossy(&done.stdout).into_owned();
    ensure!(done.status.success(), "{program}: {}", text.trim());
    Ok(text)
}

/// Is it there? If not, asks for an administrator once.
pub fn prepare() -> Result<()> {
    let Some(folder) = folder() else {
        return Ok(());
    };
    if folder.is_dir() {
        return Ok(());
    }
    let who = run("whoami.exe", &["/user", "/fo", "csv", "/nh"])?;
    let sid = who.trim().trim_matches('"').rsplit('"').next();
    let sid = sid.filter(|s| is_sid(s)).context("Who is signed in?")?;
    println!("Windows now asks once for an administrator, to run Link with nobody signed in.");
    let program = std::env::current_exe()?;
    // The path is the one `folder` allows, so it has no quotes in it.
    let ask = format!(
        "$p = Start-Process -Verb RunAs -WindowStyle Hidden -Wait -PassThru -FilePath '{}' -ArgumentList link,install,{sid}; exit $p.ExitCode",
        program.display()
    );
    let shell = r"WindowsPowerShell\v1.0\powershell.exe";
    run(shell, &["-NoProfile", "-NonInteractive", "-Command", &ask])
        .context("Link was not set up. It needs the yes of an administrator.")?;
    Ok(())
}

fn is_sid(text: &str) -> bool {
    let rest = text.strip_prefix("S-1-").unwrap_or_default();
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// As an administrator. `sid`: the person who may change the settings.
pub fn install(sid: &str) -> Result<()> {
    ensure!(is_sid(sid), "Not a person");
    let folder = folder().context("Install BreezeRDP first")?;
    if run("sc.exe", &["query", NAME]).is_err() {
        let program = format!("\"{}\" link service", std::env::current_exe()?.display());
        let account = format!(r"NT SERVICE\{NAME}");
        run(
            "sc.exe",
            &[
                "create",
                NAME,
                "binPath=",
                &program,
                "start=",
                "auto",
                "obj=",
                &account,
                "DisplayName=",
                "BreezeRDP Link",
            ],
        )?;
    }
    let again = "restart/2000/restart/10000/restart/60000";
    run(
        "sc.exe",
        &["failure", NAME, "reset=", "3600", "actions=", again],
    )?;
    std::fs::create_dir_all(&folder)?;
    let access = access(sid);
    let mut args = vec![
        folder.to_str().context("Path")?,
        "/inheritance:r",
        "/grant:r",
    ];
    args.extend(access.iter().map(String::as_str));
    if let Err(e) = run("icacls.exe", &args) {
        let _ = std::fs::remove_dir(&folder);
        return Err(e);
    }
    run("sc.exe", &["start", NAME])?;
    Ok(())
}

/// Windows itself, administrators, the service and that person. Nobody else
/// may even read there.
fn access(sid: &str) -> [String; 4] {
    [
        "*S-1-5-18:(OI)(CI)F".into(),
        "*S-1-5-32-544:(OI)(CI)F".into(),
        format!(r"NT SERVICE\{NAME}:(OI)(CI)M"),
        format!("*{sid}:(OI)(CI)M"),
    ]
}

/// As an administrator, before BreezeRDP itself is removed.
pub fn uninstall() -> Result<()> {
    let _ = run("sc.exe", &["stop", NAME]);
    let gone = run("sc.exe", &["delete", NAME]);
    if let Some(folder) = folder().filter(|f| f.is_dir()) {
        std::fs::remove_dir_all(folder)?;
    }
    gone.map(|_| ())
}

#[repr(C)]
struct Entry {
    name: *const u16,
    main: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}

#[repr(C)]
struct Status {
    kind: u32,
    state: u32,
    accepts: u32,
    exit: u32,
    special: u32,
    step: u32,
    wait: u32,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartServiceCtrlDispatcherW(table: *const Entry) -> i32;
    fn RegisterServiceCtrlHandlerW(
        name: *const u16,
        handler: unsafe extern "system" fn(u32),
    ) -> *mut u8;
    fn SetServiceStatus(service: *mut u8, status: *const Status) -> i32;
}

static SERVICE: AtomicPtr<u8> = AtomicPtr::new(null_mut());

fn name() -> Vec<u16> {
    NAME.encode_utf16().chain([0]).collect()
}

const STOPPED: u32 = 1;
const RUNNING: u32 = 4;

fn tell(state: u32) {
    let status = Status {
        kind: 0x10, // A program of its own.
        state,
        accepts: if state == RUNNING { 1 | 4 } else { 0 }, // Stop, shutdown.
        exit: 0,
        special: 0,
        step: 0,
        wait: 0,
    };
    // SAFETY: the handle is the one Windows gave to this service.
    unsafe { SetServiceStatus(SERVICE.load(Relaxed), &status) };
}

unsafe extern "system" fn control(what: u32) {
    if matches!(what, 1 | 5) {
        tell(STOPPED);
        // All files are written in one step, so nothing is half done.
        std::process::exit(0);
    }
}

unsafe extern "system" fn main(_: u32, _: *mut *mut u16) {
    // SAFETY: `name` ends with a zero, `control` stays for the whole process.
    let service = unsafe { RegisterServiceCtrlHandlerW(name().as_ptr(), control) };
    SERVICE.store(service, Relaxed);
    tell(RUNNING);
    if let Some(folder) = folder() {
        let _ = command::keep_serving(&folder);
    }
    // Not STOPPED: for Windows this is a failure, and it starts it again.
    std::process::exit(1);
}

/// What Windows starts.
pub fn serve() -> Result<()> {
    let name = name();
    let table = [
        Entry {
            name: name.as_ptr(),
            main: Some(main),
        },
        Entry {
            name: null(),
            main: None,
        },
    ];
    // SAFETY: the table ends with an empty entry and outlives the call.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        bail!("Only Windows starts this. Use: breezerdp link on");
    }
    Ok(())
}

#[test]
fn only_a_sid_goes_to_the_administrator_and_an_installed_program_only() {
    assert!(is_sid("S-1-5-21-1-2-3-1001"));
    for bad in ["", "S-1-", "Users", "S-1-5;calc", "S-1-5 & x"] {
        assert!(!is_sid(bad), "{bad}");
    }
    // The tests run from a build folder.
    assert!(folder().is_none() && install("S-1-5-32-544").is_err());
    assert!(serve().is_err());
}
