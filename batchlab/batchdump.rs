use faux_pipeline::{Script, load_modules};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let directory = PathBuf::from(args.next().ok_or("缺少制品目录")?);
    let script: Script = serde_json::from_slice(&fs::read(args.next().ok_or("缺少脚本")?).map_err(|error| format!("无法读取脚本：{error}"))?).map_err(|error| format!("脚本格式错误：{error}"))?;
    let modules: Vec<_> = args.collect();
    let hosts = modules.iter().position(|module| module == "--mods").ok_or("缺少模组分界")?;
    let artifacts = modules.iter().filter(|module| *module != "--mods").map(|module| {
        let path = directory.join(format!("{module}.json"));
        faux::core::decode(&fs::read_to_string(path).map_err(|error| format!("无法读取制品：{error}"))?)
    }).collect::<Result<Vec<_>, String>>()?;
    println!("{}", load_modules(artifacts, hosts, &script)?.program);
    Ok(())
}
