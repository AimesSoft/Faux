use faux_native::island::*;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, target, directory] = args.as_slice() else {
        panic!("用法：构建模式 目标 输出目录")
    };
    let dir = std::path::Path::new(directory);
    std::fs::create_dir_all(dir).unwrap();
    if mode == "reuse-experiment" {
        let (_, original) = build(true, target, 17);
        let changed = world(19);
        let decisions = original
            .as_array()
            .unwrap()
            .iter()
            .map(|cert| {
                (
                    cert["version"]["symbol"].as_str().unwrap(),
                    usable(cert, &changed, target),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let change = faux_exec::abi::Change {
            key: faux_exec::abi::Fact::Constant("factor".into()),
            before: "17".into(),
            after: "19".into(),
            patch: "base.edit".into(),
        };
        let report = serde_json::json!({"change":change,"available":decisions});
        std::fs::write(
            dir.join("reuse.json"),
            serde_json::to_string_pretty(&report).unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("changed.ll"), build(false, target, 19).0).unwrap();
        return;
    }
    let patch = match mode.as_str() {
        "sealed-only" => false,
        "patch-capable" => true,
        _ => panic!("未知构建模式"),
    };
    let (text, certs) = build(patch, target, 17);
    std::fs::write(dir.join("islands.ll"), text).unwrap();
    std::fs::write(
        dir.join("facts.json"),
        serde_json::to_string_pretty(&certs).unwrap(),
    )
    .unwrap();
}
