//! “release” 处理单个完整版本，旧的模块目录接口保留。
use super::read;
use faux::SourceFile;
use faux_pipeline::release::{Change, Release};
use serde_json::Value;
use std::{fs, path::Path};

mod lsp;

fn sources(args: &[String], mut is_mod: bool) -> Result<Vec<SourceFile>, String> {
    let mut files = Vec::new();
    for path in args {
        if path == "--mods" {
            if is_mod || files.is_empty() {
                return Err("无效的扩展模块分界".into());
            }
            is_mod = true;
        } else {
            files.push(SourceFile {
                path: path.clone(),
                is_mod,
                text: read(Path::new(path))?,
            });
        }
    }
    Ok(files)
}

fn open(path: &str) -> Result<Release, String> {
    Release::decode(&read(Path::new(path))?)
}

fn write(path: &str, data: String) -> Result<(), String> {
    fs::write(path, data).map_err(|e| format!("无法写入 {path}：{e}"))
}

fn json(path: &str) -> Result<Value, String> {
    faux_pipeline::release::decode_document(read(Path::new(path))?.as_bytes())
}

pub fn run(args: &[String]) -> Result<(), String> {
    match args {
        [cmd, base] if cmd == "lsp" => lsp::run(base),
        [cmd, out, paths @ ..] if cmd == "pack" && !paths.is_empty() => {
            let files = faux::library::complete(sources(paths, false)?);
            write(out, Release::compile(&files)?.encode()?)
        }
        [cmd, base, out, paths @ ..] if cmd == "append" => {
            write(out, open(base)?.append(&sources(paths, true)?)?.encode()?)
        }
        [cmd, base, out, names @ ..] if cmd == "remove" => {
            let names = names.iter().map(String::as_str).collect::<Vec<_>>();
            write(out, open(base)?.remove(&names)?.encode()?)
        }
        [cmd, base, file] if cmd == "preview" => {
            let release = open(base)?;
            let result = match release.preview_with_conflicts(&json(file)?) {
                Ok((change, next)) => {
                    serde_json::json!({"version":release.version(),"change":change,"impact":release.impact(&next)})
                }
                Err(conflict) => conflict,
            };
            println!("{result}");
            Ok(())
        }
        [cmd, base, out, file] if cmd == "change" => {
            let change = open(base)?.change(&json(file)?)?;
            write(
                out,
                serde_json::to_string(&change).map_err(|e| e.to_string())?,
            )
        }
        [cmd, base, out, file] if cmd == "derive" => {
            let change: Change = serde_json::from_value(json(file)?).map_err(|e| e.to_string())?;
            write(out, open(base)?.derive(&change)?.encode()?)
        }
        [cmd, base, out, edits] if cmd == "edit" => {
            write(out, open(base)?.edit(&json(edits)?)?.encode()?)
        }
        [cmd, base, region] if cmd == "frames" => {
            println!("{}", open(base)?.inline_map(region)?);
            Ok(())
        }
        [cmd, base, field, observed] if cmd == "inspect" => {
            let observation = serde_json::from_value(json(observed)?).map_err(|e| e.to_string())?;
            println!("{}", open(base)?.inspect_observed(field, &observation)?);
            Ok(())
        }
        [cmd, base, name, values] if cmd == "observe" => {
            let args: Vec<Value> = serde_json::from_str(values).map_err(|e| e.to_string())?;
            let result = open(base)?.observe(name, &args)?;
            println!(
                "{}",
                serde_json::to_string(&result).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        [cmd, base, rest @ ..] if cmd == "inspect" && rest.len() <= 1 => {
            println!(
                "{}",
                open(base)?.inspect(rest.first().map_or("", String::as_str))?
            );
            Ok(())
        }
        [cmd, base, next] if cmd == "impact" => {
            println!("{}", open(base)?.impact(&open(next)?));
            Ok(())
        }
        [cmd, base, name, values] if cmd == "reference" => {
            let release = open(base)?;
            let args: Vec<Value> = serde_json::from_str(values).map_err(|e| e.to_string())?;
            let result = release
                .instantiate()
                .and_then(|mut instance| instance.invoke(name, &args))
                .map_err(|e| e.to_string())?;
            println!("{result}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

const USAGE: &str = "用法：faux-pipeline release pack 输出 源文件… [--mods 扩展…]
  append|remove 版本 输出 扩展文件或模块名…
  preview 版本 编辑.json
  change|edit 版本 输出 编辑.json
  derive 版本 输出 变更.json
  inspect 版本 [模块::定义]
  frames 版本 区域名
  observe 版本 模块::函数 参数数组
  inspect 版本 模块::记录.字段 观察.json
  impact 版本 候选
  lsp 版本
  reference 版本 模块::函数 参数数组";
