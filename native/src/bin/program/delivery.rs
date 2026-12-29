//! 以同一份修改后的定义图作参考。先从初版构建交付物，再从磁盘独立装入两个实例。
use super::{
    Control, Effects, ExecutionFault, MixedScheduler, Path, Presentation, Script, Value,
    compare_shared, json, read,
};
use faux::SourceFile;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::Loaded;
use faux_pipeline::release::Release;
use faux_vm::{Failure, extern_json::JsonExtern};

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
    let inputs = oracle.script_inputs(script)?;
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
            &oracle,
            script,
            kickoff.as_deref(),
            &inputs,
            controls,
            true,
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
    // 追加扩展时首次引入的标准库也有自己的包序和计量归属。
    // 源码解释器需要同一份输入清单，不能再次根据最终导入集合自动补库。
    let files = target.syntax().iter().map(|(path, _)| path).collect::<Vec<_>>();
    let mut results = json!({"version":target.version(), "counted":faux_vm::count::ENABLED,
        "files":files,"hosts":target.hosts()});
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

impl Effects {
    // 既要比较宿主请求的顺序，也要保留它们与内建表现操作的交错。
    pub(super) fn presentation(
        &self,
        requests: &[faux_exec::reference::HostRequest],
    ) -> Vec<Value> {
        self.overlay
            .iter()
            .map(|event| match event {
                Presentation::Builtin(overlay) => overlay.value(),
                Presentation::Host(index) => json!(requests[*index]),
            })
            .collect()
    }
}

pub(super) fn snapshot(
    loaded: &Loaded,
    scheduler: &MixedScheduler<'_>,
    codec: &JsonExtern,
    effects: &Effects,
    fault: Option<Failure>,
    view_errors: Vec<Failure>,
) -> Result<Value, String> {
    let describe = |failure: Failure| {
        let item = ExecutionFault {
            kind: failure.kind,
            frame: failure.frame,
            segment: failure.segment,
            site: failure.site,
        };
        let line = loaded.resolve_fault_info(&item).line;
        let mut value = loaded.dump_fault(item)?;
        value["line"] = json!(line);
        Ok::<_, String>(value)
    };
    let mut world = scheduler.session().snapshot();
    let mut result = loaded.dump_world(
        |id| {
            world
                .resources
                .remove(id)
                .ok_or_else(|| format!("缺少资源 {id}"))
        },
        world.entities,
        &world.events,
    )?;
    let requests = effects
        .requests
        .iter()
        .map(|request| codec.request(request))
        .collect::<Result<Vec<_>, _>>()?;
    let mut overlay = effects.presentation(&requests);
    for event in &mut overlay {
        if let Some(call) = event["call"].as_str() {
            event["call"] = Value::String(call.replace("::", "."));
        }
    }
    result["frame"] = json!(scheduler.frame());
    result["fault"] = json!(fault.map(describe).transpose()?);
    result["registries"] = json!(loaded.dump_registries()?);
    result["viewErrors"] = Value::Array(
        view_errors
            .into_iter()
            .map(describe)
            .collect::<Result<Vec<_>, _>>()?,
    );
    result["overlay"] = Value::Array(overlay);
    result["tasks"] = json!(scheduler.task_count());
    result["mods"] = json!(loaded.mods());
    result["output"] = json!(effects.output);
    result["log"] = json!(effects.log);
    Ok(result)
}
