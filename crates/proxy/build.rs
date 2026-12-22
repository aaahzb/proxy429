fn main() {
    println!("cargo:rustc-check-cfg=cfg(windows_gui_subsystem)");
    println!("cargo:rerun-if-env-changed=P429_GUI_SUBSYSTEM");
    println!("cargo:rerun-if-env-changed=PROXY429_VERSION");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let gui = std::env::var("P429_GUI_SUBSYSTEM").unwrap_or_default();
    if os == "windows" && profile == "release" && gui == "1" {
        println!("cargo:rustc-cfg=windows_gui_subsystem");
    }
    let ver = std::env::var("PROXY429_VERSION").unwrap_or_else(|_| "dev".to_string());
    println!("cargo:rustc-env=PROXY429_VERSION={ver}");
}
