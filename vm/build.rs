use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("无法启动 {command:?}：{error}"));
    assert!(status.success(), "命令失败：{command:?}");
}

fn main() {
    if env::var_os("CARGO_FEATURE_PORTABLE").is_none() {
        return;
    }
    for input in ["../exec/src/ir.rs", "codegen/portable"] {
        println!("cargo:rerun-if-changed={input}");
    }
    for key in ["FAUX_VM_CLANG", "FAUX_VM_LLVM_AR", "FAUX_VM_PYTHON"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let clang = env::var_os("FAUX_VM_CLANG").unwrap_or_else(|| "clang".into());
    let ar = env::var_os("FAUX_VM_LLVM_AR").unwrap_or_else(|| "llvm-ar".into());
    let python = env::var_os("FAUX_VM_PYTHON").unwrap_or_else(|| "python3".into());
    run(Command::new(python)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        // 生成器按 UTF-8 读源码；中文 Windows 上 Python 默认按 GBK 解码。
        .env("PYTHONUTF8", "1")
        .args(["codegen/portable/vm.py", "../exec/src/ir.rs"])
        .arg(&out));
    let object = out.join("portable.o");
    run(Command::new(clang)
        .arg(format!("--target={}", env::var("TARGET").unwrap()))
        .args(["-std=c11", "-O3", "-Werror", "-c"])
        .arg(out.join("portable.c"))
        .arg("-o")
        .arg(&object));
    let archive = if env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc" {
        "faux_portable.lib"
    } else {
        "libfaux_portable.a"
    };
    run(Command::new(ar)
        .arg("crs")
        .arg(out.join(archive))
        .arg(object));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=faux_portable");
}
