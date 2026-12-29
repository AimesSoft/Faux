mod release_cli;
use faux_pipeline::{Control, Script, load_modules_with_ledger};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))
}
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "release") { return release_cli::run(&args[1..]); }
    if args.first().is_some_and(|arg| arg == "compat") { return compat(&args[1..]); }
    let [dir, script, rest @ ..] = args.as_slice() else {
        return Err("用法：faux-pipeline 制品目录 脚本.json [--facts] [--counts 输出.json] 本体模块 [--mods 模组模块…]".into());
    };
    let script: Script = serde_json::from_str(&read(Path::new(script))?)
        .map_err(|error| format!("输入脚本格式错误：{error}"))?;
    let mut controls: Vec<Control> = vec![];
    let mut counts: Option<&str> = None;
    let mut facts = false;
    let mut rest = rest;
    loop {
        match rest {
            [flag, file, tail @ ..] if flag == "--control" => {
                controls = serde_json::from_str(&read(Path::new(file))?)
                    .map_err(|error| format!("会话脚本格式错误：{error}"))?;
                rest = tail;
            }
            [flag, file, tail @ ..] if flag == "--counts" => {
                counts = Some(file.as_str());
                rest = tail;
            }
            [flag, tail @ ..] if flag == "--facts" => {
                facts = true;
                rest = tail;
            }
            _ => break,
        }
    }
    let modules = rest;
    if modules.is_empty() {
        return Err("需要本体模块和有序的模组列表".into());
    }
    let hosts = modules
        .iter()
        .position(|module| module == "--mods")
        .unwrap_or(1);
    let mut artifacts = vec![];
    let mut publications = vec![];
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
        let text = read(&path)?;
        let artifact = if artifacts.len() < hosts {
            let host = publication_read(&text)?;
            let artifact = host.artifact.clone();
            publications.push(host);
            artifact
        } else { faux::core::decode(&text)? };
        if &artifact.pkg != module {
            return Err("制品模块名与文件名不符".into());
        }
        artifacts.push(artifact)
    }
    let ledger = faux_pipeline::compat::Ledgers(&publications);
    let mut loaded = if publications.iter().any(|publication| !publication.revisions.is_empty()) {
        let (loaded, rejected) = faux_pipeline::load_modules_isolated(artifacts, hosts, &script, &ledger)?;
        for (name, error) in rejected {
            eprintln!("模组 {name} 未装载：{error}");
        }
        loaded
    } else {
        load_modules_with_ledger(artifacts, hosts, &script, Some(&ledger))?
    };
    if facts {
        eprintln!("{}", serde_json::to_string(&loaded.changes).unwrap())
    }
    if let Some(path) = counts {
        #[cfg(feature = "count")]
        {
            // 稳态口径：N 帧与 2N 帧各跑一次相减，把开局固定开销消掉。
            let counts = loaded.count_steady_operations(&script)?;
            let text = serde_json::to_string_pretty(&counts)
                .map_err(|error| format!("不能编码操作计数：{error}"))?;
            fs::write(path, text).map_err(|error| format!("不能写 {path}：{error}"))?;
            return Ok(());
        }
        #[cfg(not(feature = "count"))]
        {
            let _ = path;
            return Err("当前构建未启用 count 特性".into());
        }
    }
    loaded.run_control(&script, &controls, |snapshot| println!("{snapshot}"))
}
fn publication_read(text: &str) -> Result<faux::lineage::Publication, String> {
    serde_json::from_str(text).map_err(|error| format!("制品或身份账格式错误：{error}"))
}
fn publications_read(path: &Path) -> Result<Vec<faux::lineage::Publication>, String> {
    if !path.is_dir() { return Ok(vec![publication_read(&read(path)?)?]); }
    let mut paths = fs::read_dir(path).and_then(|entries| entries.map(|entry| entry.map(|entry| entry.path())).collect::<Result<Vec<_>, _>>())
        .map_err(|error| format!("无法读取本体目录 {}：{error}", path.display()))?;
    paths.sort();
    let publications = paths.iter().filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| publication_read(&read(path)?)).collect::<Result<Vec<_>, _>>()?;
    if publications.is_empty() { return Err("本体目录没有制品".into()); }
    Ok(publications)
}
fn compat(args: &[String]) -> Result<(), String> {
    let [old, new, mods @ ..] = args else { return Err("用法：faux-pipeline compat 旧本体.json 新本体.json [模组.json…]".into()); };
    let old = publications_read(Path::new(old))?;
    let new = publications_read(Path::new(new))?;
    let reports = mods.iter().map(|module| {
        let artifact = faux::core::decode(&read(Path::new(module))?)?;
        Ok(faux_pipeline::compat::report_modules(&old, &new, artifact))
    }).collect::<Result<Vec<_>, String>>()?;
    println!("{}", serde_json::to_string_pretty(&reports).map_err(|error| format!("不能编码兼容报告：{error}"))?);
    Ok(())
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
