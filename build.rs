//! Windows gets a manifest: without it every start from the Explorer or at
//! sign-in shows a console window for a moment.
fn main() {
    let file = "packaging/windows.manifest";
    println!("cargo:rerun-if-changed={file}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}/{file}");
    }
}
