//! 供 pipeline/check_projects.py 逐例比较发布物、源码重建和编译器参考会话。
use faux::{SourceFile, run::Session};
use faux_pipeline::{Control, Script, link::Check, release::Release};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead},
};

#[derive(Deserialize)]
struct Case {
    name: String,
    hosts: Vec<String>,
    mods: Vec<String>,
    script: Script,
    controls: Vec<Control>,
}

fn reference(files: &[SourceFile], case: &Case) -> Check<Vec<Value>> {
    let script = &case.script;
    let built = faux::build(files).map_err(|errors| errors.join("\n"))?;
    let mut session = Session::with_limits(built.code, &[], script.budget, script.fuel)
        .map_err(|fault| fault.json())?;
    if let Some(call) = &script.call {
        session.call(call, vec![]).map_err(|fault| fault.json())?;
    }
    let mut frames = vec![];
    let mut snapshot = |s: &Session| -> Check<()> {
        frames.push(serde_json::from_str(&s.snapshot()).map_err(|e| e.to_string())?);
        Ok(())
    };
    if script.frames == 0 {
        snapshot(&session)?;
    }
    for inputs in &script.inputs {
        // 与 fauxc run 一样，拒绝非法输入，仍然推进该帧。
        let values = inputs
            .iter()
            .filter_map(|item| {
                session
                    .input(item["type"].as_str()?, &item["data"].to_string())
                    .ok()
            })
            .collect();
        let success = session.step(values);
        snapshot(&session)?;
        if !success {
            break;
        }
    }
    for op in &case.controls {
        match op {
            Control::BadLoad => {
                let bad = SourceFile {
                    path: "invalid.fox".into(),
                    text: "not a module".into(),
                    is_mod: false,
                };
                if faux::build(&[bad]).is_ok() {
                    return Err("参考编译器意外接受无效的新程序".into());
                }
                continue;
            }
            Control::Retry => {
                session.retry();
            }
            Control::Snapshot => {}
        }
        snapshot(&session)?;
    }
    Ok(frames)
}

fn run(program: &Release, case: &Case) -> Check<Vec<Value>> {
    let mut frames = vec![];
    program
        .load(&case.script)?
        .run_control(&case.script, &case.controls, |v| frames.push(v))?;
    Ok(frames)
}

// 无工程的结构化归档没有物理坐标。先核对诊断的归属，再逐帧比较其余所有字段。
fn check_diagnostics(program: &Release, frames: &mut [Value]) -> Check<()> {
    for frame in frames {
        let check = |fault: &mut Value| -> Check<()> {
            if fault.get("projectRevision").is_some() {
                if fault["projectRevision"].as_str() != program.project_revision()
                    || fault["version"] != program.version()
                {
                    return Err("故障来自不同版本或工程".into());
                }
                for key in [
                    "version",
                    "projectRevision",
                    "origin",
                    "projectSource",
                    "line",
                    "column",
                ] {
                    fault.as_object_mut().unwrap().remove(key);
                }
            }
            Ok(())
        };
        check(&mut frame["fault"])?;
        for fault in frame["viewErrors"]
            .as_array_mut()
            .ok_or("缺表现域故障列表")?
        {
            check(fault)?;
        }
    }
    Ok(())
}

// 同一份新源码经独立编译和历史修订分配的逻辑节点号可能不同。
fn site(program: &Release, fault: &Value) -> Check<Value> {
    let id =
        serde_json::from_value(fault["semanticSite"]["decl"].clone()).map_err(|e| e.to_string())?;
    let owner = faux_pipeline::link::key(&id);
    let key = &fault["semanticSite"]["key"];
    let numbered = key
        .as_str()
        .and_then(|s| s.split_at_checked(1))
        .is_some_and(|(kind, n)| matches!(kind, "e" | "s" | "b") && n.parse::<u32>().is_ok());
    if numbered {
        let info = program.project_info()?;
        for file in info["files"].as_array().ok_or("缺工程文件")? {
            if let Some(entries) = file["definitions"][&owner]["sites"].as_array()
                && let Some(entry) = entries.iter().find(|s| s["key"] == *key)
                && !entry["range"].is_null()
            {
                return Ok(json!([file["path"], entry["range"]]));
            }
        }
    }
    Err(format!("故障 {owner} @ {key} 没有可比的源码区间"))
}

fn roundtrip(program: &Release, case: &Case, revised: bool) -> Check<(Release, Value)> {
    let plain = Release::decode(&program.without_project().encode()?)?;
    if plain.version() != program.version()
        || plain.modules() != program.modules()
        || plain.project_revision().is_some()
    {
        return Err("结构化归档重开后不一致".into());
    }
    let full = program.encode()?;
    let attached = Release::decode(&full)?;
    let source = attached.encode_project()?;
    let record: Value = serde_json::from_str(&source).map_err(|e| e.to_string())?;
    if record.get("files").is_some() || record.get("modules").is_some() {
        return Err("源码归档携带了当前语法树或模块图".into());
    }
    let rebuilt = Release::decode_project(&source)?;
    let files = program.project_files()?;
    if attached.encode()? != full
        || rebuilt.encode()? != full
        || rebuilt.project_files()? != files
        || rebuilt.project_info()? != program.project_info()?
    {
        return Err("源码重建后发布物或工程索引不一致".into());
    }
    let mut frames = run(&rebuilt, case)?;
    check_diagnostics(&rebuilt, &mut frames)?;
    if run(&plain, case)? != frames {
        return Err("结构化归档与源码重建的执行结果不一致".into());
    }
    let expected = reference(&files, case)?;
    let mut mapped = vec![];
    if revised {
        for (i, (a, b)) in expected.iter().zip(&frames).enumerate() {
            let (x, y) = (&a["fault"], &b["fault"]);
            if x["semanticSite"]["key"] != y["semanticSite"]["key"] {
                let position = site(&Release::compile_project(&files)?, x)?;
                if position != site(&rebuilt, y)? {
                    return Err(format!("第 {i} 个快照的故障位置不一致"));
                }
                mapped.push(i);
            }
        }
    }
    Ok((
        rebuilt,
        json!({"frames":frames, "reference":expected, "mapped":mapped}),
    ))
}

fn replacements(text: &str) -> Vec<String> {
    match text {
        "true" => vec!["false".into()],
        "false" => vec!["true".into()],
        _ if let Ok(n) = text.parse::<u32>() => [n.checked_add(1), n.checked_sub(1)]
            .into_iter()
            .flatten()
            .map(|n| n.to_string())
            .collect(),
        _ if let Ok(s) = serde_json::from_str::<String>(text) => {
            vec![json!(format!("{s}2")).to_string()]
        }
        _ if text.contains('.') && text.parse::<f64>().is_ok() => vec![format!("1{text}")],
        _ if text.ends_with('!')
            || text.contains('.') && text.chars().all(|c| c.is_alphanumeric() || c == '.') =>
        {
            vec![format!("({text}) + 1")]
        }
        _ => vec![],
    }
}

// 只在一次编辑仅有一个子句且仅一个候选通过预检时显式选它。
fn confirmation(why: &str) -> Option<Value> {
    let report: Value = serde_json::from_str(why).ok()?;
    let [selector] = report["selectors"].as_array()?.as_slice() else {
        return None;
    };
    let mut valid = selector["candidates"]
        .as_array()?
        .iter()
        .filter(|v| v["valid"] == true);
    let first = valid.next()?;
    valid.next().is_none().then(|| {
        json!([{
            "retarget":selector["clause"], "target":selector["target"], "key":first["key"]
        }])
    })
}

fn change(base: &Release) -> Check<(Release, Value)> {
    let files = base.project_files()?;
    let mut last = String::new();
    let mut candidates = vec![];
    for (i, file) in files.iter().enumerate() {
        if file.path.starts_with("std/") {
            continue;
        }
        let (_, parsed) = faux::parse_with_ranges(&file.text)?;
        for span in parsed.nodes.into_values() {
            let text = &file.text[span.clone()];
            let literal = matches!(text, "true" | "false") || text.parse::<u32>().is_ok();
            candidates.push((literal, i, span.start, span.end));
        }
    }
    // 优先选整型或布尔字面量，覆盖跨模块引用的宿主函数和子句目标。
    candidates.sort_unstable();
    candidates.dedup();
    for (_, i, start, end) in candidates.into_iter().rev() {
        let file = &files[i];
        let span = start..end;
        let old = &file.text[span.clone()];
        for new in replacements(old) {
            if old == new {
                continue;
            }
            let mut draft = files.clone();
            draft[i].text.replace_range(span.clone(), &new);
            let apply = |edits| base.with_project_files(&draft, &Default::default(), &edits);
            let (next, confirmed) = match apply(json!([])) {
                Ok(v) => (v, false),
                Err(why) => {
                    let Some(extra) = confirmation(&why) else {
                        // 合法源码被工程编辑拒绝要立即报告，不能靠另选位置掩盖。
                        if Release::compile(&draft).is_ok() {
                            return Err(format!("{} {span:?} {old} → {new}。{why}", file.path));
                        }
                        last = why;
                        continue;
                    };
                    (apply(extra)?, true)
                }
            };
            if !confirmed && next.project_files()? != draft {
                return Err(format!("{} {span:?} 修订后的文件与输入不符", file.path));
            }
            let module = format!("{}::*", base.modules()[i].pkg);
            let origin = &base.inspect(&module)?["origin"];
            if next.version() == base.version()
                || next.project_revision() == base.project_revision()
                || next.project_parent() != Some((base.version(), base.project_revision().unwrap()))
                || origin.is_null()
                || *origin != next.inspect(&module)?["origin"]
            {
                return Err(format!("{module} 的修订没有产生新版本或丢失了原身份"));
            }
            return Ok((next, json!([file.path, span, old, new])));
        }
    }
    Err(format!("未找到能通过检查的修改。{last}"))
}

fn check(mut case: Case) -> Check<Value> {
    let mut files = vec![];
    for (is_mod, paths) in [(false, &case.hosts), (true, &case.mods)] {
        for path in paths {
            let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            files.push(SourceFile {
                path: path.clone(),
                text,
                is_mod,
            });
        }
    }
    let files = faux::library::complete(files);
    let project = Release::compile_project(&files);
    let basic = match Release::compile(&files) {
        Ok(v) => v,
        Err(why) => {
            if project.err().as_ref() != Some(&why) {
                return Err(format!("工程和独立编译拒绝不一致。{why}"));
            }
            let errors = faux::build(&files)
                .err()
                .ok_or("参考编译器意外接受了程序")?;
            return Ok(json!({"reject":errors.join("\n"),"pipeline":why}));
        }
    };
    let project = project?;
    if basic.version() != project.version()
        || basic.modules() != project.modules()
        || project.project_files()? != files
    {
        return Err("导入工程改变了原程序".into());
    }
    let (base, initial) = roundtrip(&project, &case, false)?;
    let (changed, edit) = change(&base)?;
    // 修改循环条件后仍能在有限工作量内比较两次执行。
    case.script.budget = 50_000;
    case.script.fuel = 50_000;
    let (_, modified) = roundtrip(&changed, &case, true)?;
    Ok(json!({"initial":initial, "modified":modified, "edit":edit}))
}

fn main() {
    for line in io::stdin().lock().lines() {
        let case: Case = serde_json::from_str(&line.unwrap()).unwrap();
        let name = case.name.clone();
        let result = check(case).unwrap_or_else(|error| json!({"error":error}));
        println!("{}", json!({"name":name,"result":result}));
    }
}
