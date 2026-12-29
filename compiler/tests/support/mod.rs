//! 兼容运行器的测试自行提供协议，编译器可以不嵌入这个模块。
pub fn runner() -> faux::SourceFile {
    faux::SourceFile {
        path: "std/game.fx".into(),
        text: std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../std/game.fx"))
            .unwrap(),
        is_mod: false,
    }
}
