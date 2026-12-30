//! 兼容运行器的测试在执行时读取真实协议。普通用例无需安装框架或图形外壳。
pub fn fixture(path: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(path);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("无法读取测试夹具 {}：{error}", path.display()))
}

pub fn runner() -> faux::SourceFile {
    faux::SourceFile {
        path: "std/game.fox".into(),
        text: fixture("std/game.fox"),
        is_mod: false,
    }
}
