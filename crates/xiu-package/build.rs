#[allow(
    dead_code,
    reason = "the drawing is needed here, not every file made of it"
)]
#[path = "src/icon.rs"]
mod icon;

/// Windows' name for the resource that says how it runs a program.
const MANIFEST: u16 = 24;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=src/bin/xiu-setup/xiu-setup.manifest");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").ok();
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").ok();
    if windows.as_deref() == Some("windows") && msvc.as_deref() == Some("msvc") {
        let mut resource = icon::resource();
        let manifest = include_bytes!("src/bin/xiu-setup/xiu-setup.manifest");
        icon::put(&mut resource, MANIFEST, 1, manifest);
        // the linker takes a compiled resource file as it is
        let file = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("setup.res");
        std::fs::write(&file, resource).unwrap();
        println!("cargo:rustc-link-arg-bin=xiu-setup={}", file.display());
        // libraries come from Windows' own folder alone, not from that of the downloads
        println!("cargo:rustc-link-arg-bin=xiu-setup=/DEPENDENTLOADFLAG:0x800");
    }
}
