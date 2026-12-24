//! 只在构建机上运行。本体和每个模组分别发制品；不枚举任何模组组合。

#[path = "../../src/content.rs"]
mod content;
#[path = "../../../../wgpu/src/layout.rs"]
mod layout;

use faux::{SourceFile, emit_artifacts};
use faux_native::bundle::StaticBundle;
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

/// 区域代码分成几份；与 `../build.rs` 里的同名常量一致。
const HOSTED_UNITS: usize = 8;

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    if let Some(config) = std::env::args_os().nth(1) {
        let spec: serde_json::Value = serde_json::from_slice(&fs::read(config)?)?;
        let files = |key: &str| serde_json::from_value::<Vec<PathBuf>>(spec[key].clone());
        let setup = spec["call"].as_str().ok_or("没有开局入口")?;
        let (pkg, name) = setup.rsplit_once('.').ok_or("入口须包含模块名")?;
        return pack(
            Path::new(spec["out"].as_str().ok_or("缺少输出目录")?),
            files("sources")?,
            files("mods")?,
            &format!("{pkg}::{name}"),
            layout::wgpu_load_options(),
        );
    }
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
    let files = game
        .map(|name| format!("demo/src/game/{name}.fx"))
        .into_iter()
        .map(|path| root.join(path))
        .collect();
    let mods = fs::read_dir(root.join("demo/src/mods"))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    pack(
        &root.join("shell/apple/out"),
        files,
        mods,
        "tidegarden.setup::new_game",
        Default::default(),
    )
}

fn pack(
    dir: &Path,
    sources: Vec<PathBuf>,
    extras: Vec<PathBuf>,
    setup: &str,
    options: faux_pipeline::LoadOptions,
) -> Result<(), Box<dyn Error>> {
    let out = dir.join("Static");
    let mods = dir.join("Mods");
    fs::create_dir_all(&out)?;
    fs::create_dir_all(&mods)?;
    fs::write(out.join("setup"), setup)?;
    let mut files = sources
        .into_iter()
        .map(|path| {
            Ok(SourceFile {
                text: fs::read_to_string(&path)?,
                path: path.file_name().unwrap().to_string_lossy().into_owned(),
                is_mod: false,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    for path in extras {
        if path.extension().is_none_or(|ext| ext != "fx") {
            continue;
        }
        files.push(SourceFile {
            path: path.file_name().unwrap().to_string_lossy().into_owned(),
            text: fs::read_to_string(&path)?,
            is_mod: true,
        });
    }
    // 随包模组用到的标准库模块也放进本体，装上时才找得到。
    let (addons, mut files): (Vec<_>, Vec<_>) = faux::library::complete(files)
        .into_iter()
        .partition(|file| file.is_mod);
    let emit = |files: &[SourceFile]| emit_artifacts(files).map_err(|errors| errors.join("\n"));
    let artifacts = emit(&files)?;
    fs::write(out.join("base.json"), serde_json::to_vec(&artifacts)?)?;
    let mut combined = artifacts.clone();
    let (base, domains) = content::load(artifacts, files.len(), options.clone())?;
    if !base.program.regions.contains_key(setup) {
        return Err(format!("入口不存在：{setup}").into());
    }
    let (bundle, image) = StaticBundle::build(&base, Some(setup), &domains)?;
    fs::write(out.join("bundle.json"), serde_json::to_vec(&bundle)?)?;
    let (header, _) = image.hosted_source().unwrap_or_default();
    fs::write(out.join("n3.h"), header)?;
    // 份数固定，构建脚本照名字同时编译；份数多于入口时后面的是空文件。
    let units = image.hosted_units(HOSTED_UNITS);
    for index in 0..HOSTED_UNITS {
        fs::write(out.join(format!("hosted{index}.c")), units.get(index).map_or("", String::as_str))?;
    }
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

    for addon in addons {
        files.push(addon);
        let module = emit(&files)?.pop().ok_or("没有生成模组制品")?;
        fs::write(
            mods.join(format!("{}.json", module.pkg)),
            serde_json::to_vec(&module)?,
        )?;
        files.pop();
        combined.push(module);
    }
    if let Err(error) = content::load(combined, files.len(), options) {
        eprintln!("所有模组一起装载失败：{error}");
    }
    Ok(())
}
