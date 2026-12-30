fn main() {
    // 构建工具可以保留文本前端。只接收结构化程序和变更的运行器可以省掉它。
    println!("cargo:rustc-check-cfg=cfg(faux_structured_only)");
    println!("cargo:rerun-if-env-changed=FAUX_STRUCTURED_ONLY");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("FAUX_STRUCTURED_ONLY").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=faux_structured_only");
    }
}
