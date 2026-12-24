//! 在 Mac 上把同一份本体镜像编成各平台的目标文件，随 Rust 静态库交给 Xcode。

use std::{env, path::PathBuf, process::Command};

fn main() {
    let (sdk, target) = match env::var("TARGET").unwrap().as_str() {
        "aarch64-apple-darwin" => ("macosx", "arm64-apple-macos13.0"),
        "aarch64-apple-ios" => ("iphoneos", "arm64-apple-ios16.0"),
        "aarch64-apple-ios-sim" => ("iphonesimulator", "arm64-apple-ios16.0-simulator"),
        other => panic!("没有配置目标 {other}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let source = PathBuf::from("../out/Static");
    for file in ["base.ll", "hosted.c", "n3.h"] {
        println!("cargo:rerun-if-changed={}", source.join(file).display());
    }
    let run = |args: &[&str]| {
        let status = Command::new("xcrun")
            .args(["--sdk", sdk])
            .args(args)
            .current_dir(&out)
            .status()
            .expect("无法执行 xcrun");
        assert!(status.success(), "构建静态入口失败：{args:?}");
    };
    for (file, object) in [("base.ll", "base.o"), ("hosted.c", "hosted.o")] {
        let path = source.join(file).canonicalize().expect("请先运行打包器");
        run(&[
            "clang",
            "-target",
            target,
            "-O3",
            "-Wno-override-module",
            "-c",
            path.to_str().unwrap(),
            "-o",
            object,
        ]);
    }
    run(&["ar", "rcs", "libfaux_base.a", "base.o", "hosted.o"]);
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=faux_base");
}
