//! Embeds res/app.rc (Windows manifest: per-monitor DPI v2, long paths; the
//! app icon).
//!
//! MSVC: embed-resource, as PixelPerch does. GNU (this PC's toolchain): run
//! windres ourselves from inside res/ with relative inputs, because windres'
//! preprocessor breaks on paths with spaces ("My Project").
fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/totthodhara.ico");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default() == "msvc";
    if msvc {
        // Its DLLs come from System32 only: the setup may run in the downloads
        // folder, where anyone's DLL may lie.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        embed_resource::compile("res/app.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to compile res/app.rc");
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("app_res.o");
    let res = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("res");
    let status = std::process::Command::new("windres")
        .current_dir(&res)
        .args(["app.rc", "-O", "coff", "-o"])
        .arg(&out)
        .status()
        .expect("windres not found (needs MinGW on PATH)");
    assert!(status.success(), "windres failed to compile res/app.rc");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
