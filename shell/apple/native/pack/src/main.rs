//! 只在构建机上运行。本体和每个模组分别发制品；不枚举任何模组组合。

#[path = "../../src/content.rs"]
mod content;

use faux::{SourceFile, emit_artifacts};
use faux_native::bundle::StaticBundle;
use std::{error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let out = root.join("shell/apple/out/Static");
    let mods = root.join("shell/apple/out/Mods");
    fs::create_dir_all(&out)?;
    fs::create_dir_all(&mods)?;
    let game = [
        "data",
        "model",
        "currents",
        "production",
        "weather",
        "rays",
        "commands",
        "render",
        "setup",
    ];
    let mut files = ["std/core.fx".into(), "std/shell.fx".into()]
        .into_iter()
        .chain(game.map(|name| format!("demo/src/game/{name}.fx")))
        .map(|path| {
            Ok(SourceFile {
                text: fs::read_to_string(root.join(&path))?,
                path,
                is_mod: false,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let emit = |files: &[SourceFile]| emit_artifacts(files).map_err(|errors| errors.join("\n"));
    let artifacts = emit(&files)?;
    fs::write(out.join("base.json"), serde_json::to_vec(&artifacts)?)?;
    let (base, domains) = content::load(artifacts, files.len())?;
    let (bundle, image) = StaticBundle::build(&base, Some(content::SETUP), &domains)?;
    fs::write(out.join("bundle.json"), serde_json::to_vec(&bundle)?)?;
    let (header, source) = image.hosted_source().ok_or("本体缺少区域入口")?;
    fs::write(out.join("n3.h"), header)?;
    fs::write(out.join("hosted.c"), source)?;
    fs::write(out.join("base.ll"), image.ll)?;

    // 强引用使链接器保留所有候选；计时结束后的核对局可换用记录入口的静态包装。
    let mut bindings =
        String::from("fn symbol(name: &str, trace: bool) -> Option<*mut c_void> {\nmatch name {\n");
    for name in bundle.symbols() {
        let kind = if name.starts_with("region") {
            "bridge"
        } else if name.starts_with("n6_hosted_") {
            "hosted"
        } else {
            "helper"
        };
        bindings.push_str(&format!(
            "\"{name}\" => Some(address!({kind}, {name}, trace)),\n"
        ));
    }
    bindings.push_str("_ => None,\n}\n}\n");
    fs::write(out.join("symbols.rs"), bindings)?;

    for entry in fs::read_dir(root.join("demo/src/mods"))? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "fx") {
            continue;
        }
        files.push(SourceFile {
            path: path
                .strip_prefix(&root)?
                .to_str()
                .ok_or("模组路径编码无效")?
                .into(),
            text: fs::read_to_string(&path)?,
            is_mod: true,
        });
        let module = emit(&files)?.pop().ok_or("没有生成模组制品")?;
        fs::write(
            mods.join(format!("{}.json", module.pkg)),
            serde_json::to_vec(&module)?,
        )?;
        files.pop();
    }
    Ok(())
}
