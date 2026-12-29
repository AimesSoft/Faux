use std::env;

fn main() {
    // 构建脚本运行在开发机上，交付策略由目标平台决定。
    println!("cargo:rustc-check-cfg=cfg(faux_static_runtime)");
    println!("cargo:rerun-if-env-changed=FAUX_STATIC_RUNTIME");
    println!("cargo:rerun-if-changed=build.rs");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let vendor = env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    let family = env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    if matches!(
        os.as_str(),
        "ios" | "tvos" | "watchos" | "visionos" | "horizon" | "vita" | "psp"
    ) || matches!(vendor.as_str(), "sony" | "nintendo" | "uwp")
        || !family.split(',').any(|f| matches!(f, "unix" | "windows"))
        || env::var("FAUX_STATIC_RUNTIME").as_deref() == Ok("1")
    {
        println!("cargo:rustc-cfg=faux_static_runtime");
    }
}
