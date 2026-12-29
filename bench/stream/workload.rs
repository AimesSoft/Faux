//! 共用流处理测试输入。基础包和扩展的顺序都显式记录，掩码的每一位指向一个扩展。
use faux::SourceFile;

pub const MODS: [&str; 8] = [
    "bias", "boost", "derive", "monitor", "normalize", "ratio", "redirect", "source",
];

pub fn sources(mods: &[&str]) -> Vec<SourceFile> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench/stream");
    let read = |name: &str, is_mod| {
        let path = format!("{}/{name}.fx", if is_mod { "mods" } else { "base" });
        SourceFile {
            text: std::fs::read_to_string(root.join(&path)).unwrap(),
            path,
            is_mod,
        }
    };
    let base = ["commands", "data", "model", "report", "session", "transform"];
    let hosts = base.into_iter().map(|name| read(name, false));
    let addons = mods.iter().map(|name| {
        assert!(MODS.contains(name), "未知扩展 {name}");
        read(name, true)
    });
    // 同一流处理负载也能用于不嵌入运行器的工具链。
    let protocol = (!faux::library::MODULES.iter().any(|(name, _)| *name == "game")).then(|| SourceFile {
        path: "std/game.fx".into(),
        text: std::fs::read_to_string(root.join("../../std/game.fx")).unwrap(),
        is_mod: false,
    });
    faux::library::complete(protocol.into_iter().chain(hosts).chain(addons).collect())
}
