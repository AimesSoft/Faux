//! 以同一份修改后的定义图作参考。先从初版构建交付物，再从磁盘独立装入两个实例。
use super::{
    Control, Path, Script, Value, compare_shared, json, link_modules, read, script_inputs,
};
use faux::SourceFile;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;

pub(super) fn compare(
    dir: &Path,
    script: &Script,
    output: &Path,
    paths: &[String],
    controls: &[Control],
) -> Result<(), String> {
    let split = paths
        .iter()
        .position(|p| p == "--mods")
        .unwrap_or(paths.len());
    let sources = |paths: &[String], is_mod| {
        paths
            .iter()
            .map(|path| {
                Ok(SourceFile {
                    path: path.clone(),
                    text: read(&dir.join(path))?,
                    is_mod,
                })
            })
            .collect::<Result<Vec<_>, String>>()
    };
    let required = paths[..split]
        .iter()
        .position(|p| p == "--required")
        .unwrap_or(split);
    let mut host = sources(&paths[..required], false)?;
    if required < split {
        host.extend(sources(&paths[required + 1..split], true)?);
    }
    let mods = sources(paths.get(split + 1..).unwrap_or_default(), true)?;
    let base = Release::compile(&faux::library::complete(host))?;
    let final_program = if mods.is_empty() {
        base.clone()
    } else {
        base.append(&mods)?
    };
    let target = Release::decode(&final_program.encode()?)?;
    let oracle = target.load(script)?;
    let linked = link_modules(target.modules().to_vec(), target.hosts(), None)?;
    let inputs = script_inputs(script, &oracle.program, &linked)?;
    let kickoff = script
        .call
        .as_deref()
        .map(|name| {
            name.rsplit_once('.')
                .map(|(pkg, name)| format!("{pkg}::{name}"))
                .ok_or("开局函数缺模块名")
        })
        .transpose()?;
    let check = |exe: &Executable, full: bool| -> Result<Value, String> {
        let report = exe.report();
        if report.version != target.version() {
            return Err("实际执行版本与对照不同".into());
        }
        if full && (!report.bytecode.is_empty() || !report.compiled.is_empty()) {
            return Err("全量原生版本产生了增量入口".into());
        }
        faux_vm::count::start();
        let result = compare_shared(
            exe.mixed_session()?,
            &oracle.program,
            script,
            oracle.systems(),
            oracle.views(),
            kickoff.as_deref(),
            &inputs,
            controls,
        );
        let counts = faux_vm::count::take();
        if (full || report.profile == Profile::Jit) && counts.ops != 0 {
            return Err(format!("机器码路径执行了解释指令：{counts:?}"));
        }
        Ok(
            json!({"outcome":result?, "counts":counts, "aot":report.aot.len(),
            "jit":report.compiled, "bytecode":report.bytecode, "execution":report.execution_id}),
        )
    };
    let cache = output.join("cache");
    let package = output.join("base");
    let initial = Executable::build(base, script.clone(), &cache, Profile::Interpreter)?;
    initial.export(&package)?;
    drop(initial);
    let mut results = json!({"version":target.version(), "counted":faux_vm::count::ENABLED});
    if !mods.is_empty() {
        let native =
            Executable::build(target.clone(), script.clone(), &cache, Profile::Interpreter)?;
        results["native"] = check(&native, true)?;
    }
    for (key, profile) in [("interpreter", Profile::Interpreter), ("jit", Profile::Jit)] {
        let original = Executable::load(&package, profile)?;
        if !original.report().compiled.is_empty() || !original.report().bytecode.is_empty() {
            return Err("未修改的发布物产生了增量入口".into());
        }
        results[key] = if mods.is_empty() {
            check(&original, true)?
        } else {
            let program = original.release().append(&mods)?;
            check(&original.prepare(program)?, false)?
        };
    }
    println!("{results}");
    Ok(())
}
