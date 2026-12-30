//! 与参考执行器在同一份会话程序、输入和帧预算下逐帧对照。仅供 Mac 和模拟器无头运行。

use crate::{
    MODS,
    engine::{Game, Module, PAUSE, Paths, RESUME, SETUP, meter},
};
use faux_exec::{
    model::Fault,
    reference::{Event, ExecutionFault, Session},
};
use faux_vm::Failure;
use serde_json::{Value, json};

fn check(game: &Game<'_>, oracle: &Session<'_>) -> Result<(), String> {
    let session = &game.session;
    let state = session.snapshot();
    let expected = oracle.world.resource_snapshot();
    if state.resources != expected {
        let key = state
            .resources
            .keys()
            .chain(expected.keys())
            .find(|id| state.resources.get(*id) != expected.get(*id));
        return Err(format!("资源不同：{key:?}"));
    }
    if state.entities != oracle.world.entity_snapshot() {
        return Err("实体或组件不同".into());
    }
    if session.frame() != oracle.frame
        || session.task_count() != oracle.task_count()
        || state.events != oracle.events
    {
        return Err("帧号、挂起任务数或事件不同".into());
    }
    if session.output != oracle.output
        || session.log != oracle.log
        || game.reports()? != oracle.overlay
        || session.host_requests.len() != oracle.host_requests.len()
    {
        return Err("输出、存档日志或表现请求不同".into());
    }
    Ok(())
}

fn fault(f: &Failure) -> ExecutionFault {
    ExecutionFault {
        kind: f.kind,
        frame: f.frame,
        segment: f.segment,
        site: f.site.clone(),
    }
}

fn compare(game: &mut Game<'_>, oracle: &mut Session<'_>, input: Vec<Event>) -> Result<(), String> {
    let loaded = &game.module.loaded;
    let actual = game.advance(input.clone())?;
    match oracle.step(loaded.systems(), input, meter())? {
        Ok(segments) => {
            if actual != Some(segments) {
                return Err(format!(
                    "段数不同：{actual:?} ≠ {segments}，故障 {:?}",
                    game.fault
                ));
            }
            if !loaded.views().is_empty() {
                let mut view = oracle.clone();
                view.frame -= 1;
                for (offset, entry) in loaded.views().iter().enumerate() {
                    view.root(entry, segments + offset as u64, true, meter())?
                        .map_err(|e| format!("参考表现域故障：{e:?}"))?;
                }
                oracle.output = view.output;
                oracle.log = view.log;
                oracle.overlay = view.overlay;
                oracle.host_requests = view.host_requests;
            }
            if !game.view_errors.is_empty() {
                return Err(format!("表现域故障：{:?}", game.view_errors));
            }
        }
        Err(failure) => return Err(format!("意外的参考故障：{failure:?}")),
    }
    check(game, oracle)
}

fn retry_fault(game: &mut Game<'_>, oracle: &mut Session<'_>) -> Result<(), String> {
    let before = game.session.snapshot();
    if game.session.task_count() == 0 || game.session.export_save().is_ok() {
        return Err("有存活续体时不应导出仅含世界的存档".into());
    }
    let inputs = oracle
        .world
        .entity_candidates(&["stream.model::Channel".into()])
        .into_iter()
        .map(|(id, _)| game.command(&json!({"type":"Command","value":{"Remove":[id]}})))
        .collect::<Result<Vec<_>, _>>()?;
    let mut first = None;
    for retry in [false, true] {
        if retry {
            game.retry()?;
        } else {
            game.advance(inputs.clone())?;
        }
        let expected = oracle
            .step(game.module.loaded.systems(), inputs.clone(), meter())?
            .err()
            .ok_or("参考执行器未触发故意的故障")?;
        let after = game.session.snapshot();
        if expected.kind != Fault::DivideZero
            || expected.frame != 1000
            || game.fault.as_ref().map(fault).as_ref() != Some(&expected)
            || first.as_ref().is_some_and(|f| f != &expected)
            || before.resources != after.resources
            || before.entities != after.entities
            || before.events != after.events
        {
            return Err(format!("故障或回滚不同：{:?} ≠ {expected:?}", game.fault));
        }
        first = Some(expected);
        check(game, oracle)?;
    }
    Ok(())
}

fn round_trip(game: &mut Game<'_>, oracle: &mut Session<'_>) -> Result<(), String> {
    let saved = game.session.export_save()?;
    if saved.timers.len() != 1 || saved.dropped_tasks != 0 || oracle.task_count() != 0 {
        return Err("退还额度定时器缺失或仍有待排空任务".into());
    }
    game.session.save_slot_to_disk("verify")?;
    let mut checkpoint = oracle.clone();
    compare(game, oracle, vec![])?;
    let report = game.session.load_slot_from_disk("verify")?;
    if report.frame != checkpoint.frame
        || report.dropped_tasks != 0
        || report.saved_mods != game.module.loaded.mods()
        || game.session.export_save()?.timers != saved.timers
    {
        return Err("读档后帧号、模组、任务数或定时器不同".into());
    }
    checkpoint.events.clear();
    checkpoint.overlay.clear();
    checkpoint.host_requests.clear();
    *oracle = checkpoint;
    check(game, oracle)?;
    game.call(RESUME)?;
    oracle
        .root(RESUME, 0, false, meter())?
        .map_err(|e| format!("恢复后台任务失败：{e:?}"))?;
    if game.session.task_count() != 1 || oracle.task_count() != 1 {
        return Err("恢复后应只有一个后台任务".into());
    }
    for _ in 0..4 {
        compare(game, oracle, vec![])?;
    }
    Ok(())
}

fn scenario(paths: &Paths, mods: &[&str], fault_case: bool) -> Result<(), String> {
    let names: Vec<_> = mods.iter().map(|s| s.to_string()).collect();
    let module = Module::load(paths, &names)?;
    if (mods.is_empty() || mods == ["derive"] || mods == ["source"])
        && (module.metrics["interpreted"] != json!([])
            || module.metrics["bytecode_ms"] != 0.0
            || module.metrics["cache_hit"] != false)
    {
        return Err(format!("基础包或数据扩展触发了字节码准备：{}", module.metrics));
    }
    let loaded = &module.loaded;
    let mut game = module.start()?;
    game.session
        .set_save_dir(Some(paths.data.join("VerifySaves")));
    let mut oracle = Session::new(&loaded.program)?;
    oracle
        .root(SETUP, 0, false, meter())?
        .map_err(|e| format!("参考开局失败：{e:?}"))?;
    check(&game, &oracle)?;
    if fault_case {
        for frame in 0..1000 {
            compare(&mut game, &mut oracle, vec![]).map_err(|e| format!("第 {frame} 帧：{e}"))?;
            if frame % 100 == 99 {
                println!("故障场景已对照 {} 帧", frame + 1);
            }
        }
        return retry_fault(&mut game, &mut oracle);
    }
    let channel = oracle
        .world
        .entity_candidates(&["stream.model::Channel".into()])[0]
        .0;
    for frame in 0..40 {
        if frame == 3 {
            game.call(PAUSE)?;
            oracle
                .root(PAUSE, 0, false, meter())?
                .map_err(|e| format!("暂停后台任务失败：{e:?}"))?;
        }
        let command = match frame {
            0 => Some(json!({"Attach":[9,"raw"]})),
            1 => Some(json!({"Attach":[8,"scaled"]})),
            2 => Some(json!({"Configure":[channel,"scaled"]})),
            3 => Some(json!({"Remove":[channel]})),
            4 => Some(json!({"Save":["check"]})),
            _ => None,
        };
        let inputs = command
            .map(|value| game.command(&json!({"type":"Command","value":value})))
            .transpose()?
            .into_iter()
            .collect();
        compare(&mut game, &mut oracle, inputs).map_err(|e| format!("第 {frame} 帧：{e}"))?;
    }
    if mods.contains(&"monitor") && oracle.overlay.len() != 6 {
        return Err("未执行完整的通道报告".into());
    }
    if oracle.saves.len() != 1
        || oracle.saves[0].snapshot.is_none()
        || (oracle.saves[0].issued != oracle.saves[0].slot) != mods.contains(&"redirect")
    {
        return Err("快照或票据核对失败".into());
    }
    round_trip(&mut game, &mut oracle)
}

pub fn run(paths: &Paths) -> Result<Value, String> {
    for mods in std::iter::once(&[][..]).chain(MODS.chunks(1)).chain([MODS]) {
        scenario(paths, mods, false).map_err(|e| format!("{mods:?}：{e}"))?;
        println!("逐帧一致 {mods:?}：开局、40 帧、落盘后推进 1 帧、恢复后 4 帧");
    }
    scenario(paths, &["boost", "ratio"], true)?;
    Ok(json!({"cases": MODS.len()+2, "frames_per_case":45, "fault_frame":1000, "retry":true}))
}

#[test]
fn static_bundle_matches_reference() {
    let out = std::path::Path::new(env!("FAUX_STATIC")).parent().unwrap();
    let data = out.join(format!("verify-{}", std::process::id()));
    let paths = Paths {
        mods: out.join("Mods"),
        cache: data.join("Cache"),
        data,
    };
    run(&paths).unwrap();
}
