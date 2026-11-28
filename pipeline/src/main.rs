use faux_pipeline::{Control, Script, load_modules};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))
}
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [dir, script, rest @ ..] = args.as_slice() else {
        return Err("用法：faux-pipeline 制品目录 脚本.json [--facts] 本体模块 [模组模块…]".into());
    };
    let script: Script = serde_json::from_str(&read(Path::new(script))?)
        .map_err(|error| format!("输入脚本格式错误：{error}"))?;
    let (controls, rest) = if let [flag, file, modules @ ..] = rest
        && flag == "--control"
    {
        let controls: Vec<Control> = serde_json::from_str(&read(Path::new(file))?)
            .map_err(|error| format!("会话脚本格式错误：{error}"))?;
        (controls, modules)
    } else {
        (vec![], rest)
    };
    let facts = rest.first().is_some_and(|a| a == "--facts");
    let modules = &rest[usize::from(facts)..];
    if modules.is_empty() {
        return Err("需要本体模块和有序的模组列表".into());
    }
    let hosts = modules
        .iter()
        .position(|module| module == "--mods")
        .unwrap_or(1);
    let mut artifacts = vec![];
    for module in modules {
        if module == "--mods" {
            if artifacts.len() != hosts
                || modules.iter().filter(|arg| *arg == "--mods").count() != 1
            {
                return Err("模组分界重复".into());
            }
            continue;
        }
        if module.contains('/') || module.is_empty() {
            return Err("模块名不能是路径".into());
        }
        let path = PathBuf::from(dir).join(format!("{module}.json"));
        let artifact = faux::core::decode(&read(&path)?)?;
        if &artifact.pkg != module {
            return Err("制品模块名与文件名不符".into());
        }
        artifacts.push(artifact)
    }
    let mut loaded = load_modules(artifacts, hosts, &script)?;
    if facts {
        eprintln!("{}", serde_json::to_string(&loaded.changes).unwrap())
    }
    loaded.run_control(&script, &controls, |snapshot| println!("{snapshot}"))
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
