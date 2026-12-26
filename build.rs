//! The Windows program gets its icon and name, and a manifest: without that
//! every start from the Explorer shows a console window for a moment.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let manifest = "packaging/windows.manifest";
    let icon = "packaging/icon.ico";
    println!("cargo:rerun-if-changed={manifest}");
    println!("cargo:rerun-if-changed={icon}");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let folder = env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}/{manifest}");

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.replace('.', ",");
    let path = format!("{folder}/{icon}").replace('\\', "/");
    // 1 is also the number that `shell::icon` asks for.
    let script = format!(
        r#"1 ICON "{path}"
1 VERSIONINFO FILEVERSION {numbers},0 PRODUCTVERSION {numbers},0 FILEOS 0x40004 FILETYPE 1
{{ BLOCK "StringFileInfo" {{ BLOCK "040904B0" {{
VALUE "CompanyName", "xsobhi"
VALUE "ProductName", "BreezeRDP"
VALUE "FileDescription", "BreezeRDP"
VALUE "FileVersion", "{version}"
VALUE "ProductVersion", "{version}"
VALUE "InternalName", "breezerdp"
VALUE "OriginalFilename", "breezerdp.exe"
VALUE "LegalCopyright", "MIT License, xsobhi"
}} }} BLOCK "VarFileInfo" {{ VALUE "Translation", 0x409, 0x4B0 }} }}
"#
    );
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let (source, resource) = (out.join("breeze.rc"), out.join("breeze.res"));
    fs::write(&source, script).unwrap();
    let done = Command::new(compiler())
        .arg("/nologo")
        .arg("/fo")
        .args([&resource, &source])
        .status()
        .expect("rc.exe did not start");
    assert!(done.success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", resource.display());
}

/// The newest resource compiler of the Windows SDK, which the linker needs anyway.
fn compiler() -> PathBuf {
    let base = env::var("ProgramFiles(x86)").expect("No program folder");
    let kits = PathBuf::from(base).join(r"Windows Kits\10\bin");
    let host = if env::var("HOST").unwrap().starts_with("aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let found = fs::read_dir(&kits).into_iter().flatten().flatten();
    found
        .map(|kit| kit.path().join(host).join("rc.exe"))
        .filter(|program| program.is_file())
        .max()
        .unwrap_or_else(|| panic!("No rc.exe in {}", kits.display()))
}
