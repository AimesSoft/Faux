//! 在 Mac 上把同一份本体镜像编成各平台的目标文件，随 Rust 静态库交给 Xcode。

use std::{env, path::PathBuf, process::Command};

/// 打包器把区域代码分成几份；与 `pack/src/main.rs` 里的同名常量一致。
const HOSTED_UNITS: usize = 8;

fn main() {
    let target = env::var("TARGET").unwrap();
    let headless = env!("CARGO_PKG_NAME") == "faux-apple-headless";
    let (sdk, target) = match target.as_str() {
        host if headless && host == env::var("HOST").unwrap() => ("", host),
        "aarch64-apple-darwin" => ("macosx", "arm64-apple-macos13.0"),
        "aarch64-apple-ios" => ("iphoneos", "arm64-apple-ios16.0"),
        "aarch64-apple-ios-sim" => ("iphonesimulator", "arm64-apple-ios16.0-simulator"),
        other => panic!("没有配置目标 {other}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=FAUX_STATIC_DIR");
    let source = if headless || env::var_os("CARGO_FEATURE_GPU").is_some() {
        PathBuf::from(env::var_os("FAUX_STATIC_DIR").expect("请指定打包器生成的 Static 目录"))
    } else {
        PathBuf::from("../out/Static")
    }
    .canonicalize()
    .expect("请先运行打包器");
    println!("cargo:rustc-env=FAUX_STATIC={}", source.display());
    let units: Vec<String> = std::iter::once("base.ll".to_owned())
        .chain((0..HOSTED_UNITS).map(|index| format!("hosted{index}.c")))
        .collect();
    for file in units.iter().map(String::as_str).chain(["n3.h"]) {
        println!("cargo:rerun-if-changed={}", source.join(file).display());
    }
    let run = |args: &[&str]| {
        let mut command = if headless {
            Command::new(args[0])
        } else {
            let mut xcrun = Command::new("xcrun");
            xcrun.args(["--sdk", sdk, args[0]]);
            xcrun
        };
        let status = command
            .args(&args[1..])
            .current_dir(&out)
            .status()
            .expect("无法启动静态工具链");
        assert!(status.success(), "构建静态入口失败：{args:?}");
    };
    let objects: Vec<String> = units.iter().map(|unit| format!("{unit}.o")).collect();
    let jobs = env::var("NUM_JOBS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1usize)
        .max(1);
    for (files, targets) in units.chunks(jobs).zip(objects.chunks(jobs)) {
        std::thread::scope(|scope| {
            for (file, object) in files.iter().zip(targets) {
                let path = source.join(file).canonicalize().expect("请先运行打包器");
                let run = &run;
                scope.spawn(move || {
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
                });
            }
        });
    }
    // 归档会留住旧成员，先删掉再重建。
    let _ = std::fs::remove_file(out.join("libfaux_base.a"));
    let mut archive = vec!["ar", "rcs", "libfaux_base.a"];
    archive.extend(objects.iter().map(String::as_str));
    run(&archive);
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=faux_base");
}
