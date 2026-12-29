use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command.status().unwrap_or_else(|error| panic!("启动 {command:?}：{error}"));
    assert!(status.success(), "生成核心失败：{command:?}");
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    let ir = "../../exec/src/ir.rs";
    for path in [ir, "library_gen.py", "full.py", "full.c.in", "numeric.c.in", "resource_region.c.in", "../../runtime/include/n3.h"] {
        println!("cargo:rerun-if-changed={path}");
    }
    for key in ["PORTABLE_CLANG", "PORTABLE_AR", "PORTABLE_PYTHON", "SDKROOT"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let tool = |key, default: &str| env::var_os(key).unwrap_or_else(|| default.into());
    let region = env::var_os("CARGO_FEATURE_REGION_V2").is_some();
    let mut generate = Command::new(tool("PORTABLE_PYTHON", "python3"));
    // 生成器按 UTF-8 读源码；中文 Windows 上 Python 默认按 GBK 解码。
    generate.env("PYTHONDONTWRITEBYTECODE", "1").env("PYTHONUTF8", "1").arg("library_gen.py").arg(ir).arg(&out);
    if region { generate.arg("--region-v2"); }
    run(&mut generate);
    let obj = out.join("portable.o");
    let mut clang = Command::new(tool("PORTABLE_CLANG", "clang"));
    clang.args(["-target", &target, "-O3", "-Werror", "-fno-fast-math", "-ffp-contract=off", "-c"])
        .arg(out.join("portable.c")).arg("-o").arg(&obj);
    if region { clang.args(["-I", "../../runtime/include"]); }
    if let Some(sdk) = env::var_os("SDKROOT") { clang.arg("-isysroot").arg(sdk); }
    run(&mut clang);
    let archive = out.join(if target.ends_with("msvc") { "faux_portable_core.lib" } else { "libfaux_portable_core.a" });
    // 本机 Unix 由系统归档器处理相同目标格式。交叉构建仍须使用目标感知的工具。
    let local_unix = cfg!(unix) && target == env::var("HOST").unwrap();
    let archiver = tool("PORTABLE_AR", if local_unix { "ar" } else { "llvm-ar" });
    run(Command::new(archiver).arg("rcs").arg(archive).arg(obj));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=faux_portable_core");
}
