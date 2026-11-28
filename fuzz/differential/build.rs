fn main() {
    if std::env::var_os("CARGO_FEATURE_JIT").is_some() {
        println!("cargo:rerun-if-env-changed=LLVM_LIBDIR");
        let dir = std::env::var("LLVM_LIBDIR").expect("需要 LLVM 动态库目录");
        println!("cargo:rustc-link-search=native={dir}");
        println!("cargo:rustc-link-lib=dylib=LLVM");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}
