#[allow(
    dead_code,
    reason = "the drawing is needed here, not every file made of it"
)]
#[path = "../xiu-package/src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../xiu-package/src/icon.rs");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").ok();
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").ok();
    if windows.as_deref() == Some("windows") && msvc.as_deref() == Some("msvc") {
        // First use is a screen reader's WM_GETOBJECT, not process start.
        println!("cargo:rustc-link-arg=/DELAYLOAD:UIAutomationCore.dll");
        println!("cargo:rustc-link-lib=delayimp");
        // the linker takes a compiled resource file as it is
        let file = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.res");
        std::fs::write(&file, icon::resource()).unwrap();
        println!("cargo:rustc-link-arg-bins={}", file.display());
    }
}
