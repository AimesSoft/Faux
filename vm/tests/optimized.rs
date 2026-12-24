//! 装载时优化的字节码与参考执行器对照：样例和负载逐帧对照并做账本扫描；演示程序装上全部
//! 模组逐帧对照至少 300 帧，挂起任务在优化版、未优化版和参考执行器之间六个方向互相恢复；
//! 演示程序的一帧做账本扫描。

#[path = "../../mid/tests/common/mod.rs"]
#[allow(dead_code, unused_imports)]
mod common;

use faux::SourceFile;
use faux_exec::{
    abi::Layout,
    ir::Program,
    reference::{Event, ExecutionFault, FrameMeter, Session},
    resume::Saved,
};
use faux_pipeline::{Loaded, Script, load_modules};
use faux_vm::{Budget, Code, Failure, Passes, Simulation, compile, compile_optimized};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

type Fault = (faux_exec::model::Fault, u64, u64, String);

fn vm_fault(failure: &Failure) -> Fault {
    (failure.kind, failure.frame, failure.segment, failure.site.to_string())
}

fn exec_fault(fault: &ExecutionFault) -> Fault {
    (fault.kind, fault.frame, fault.segment, fault.site.to_string())
}

fn optimized(program: &Program) -> Code {
    let (code, report) = compile_optimized(program, Passes::ALL, Budget::default()).unwrap();
    assert!(!report.optimized.is_empty(), "没有函数被优化：{:?}", report.kept);
    code
}

/// 一帧之后两边可观察的状态。
fn same(name: &str, frame: usize, simulation: &Simulation<'_>, reference: &Session<'_>) {
    let at = format!("{name} 第 {frame} 帧");
    assert_eq!(simulation.frame(), reference.frame, "{at} 帧号");
    assert_eq!(simulation.resources(), reference.world.resource_snapshot(), "{at} 资源");
    assert_eq!(simulation.entities(), reference.world.entity_snapshot(), "{at} 实体");
    assert_eq!(simulation.events(), reference.events, "{at} 事件");
    assert_eq!(simulation.task_count(), reference.task_count(), "{at} 任务");
    assert_eq!(simulation.output, reference.output, "{at} 输出");
}

fn step_both(
    systems: &[String],
    inputs: Vec<Event>,
    meter: impl Fn() -> FrameMeter,
    simulation: &mut Simulation<'_>,
    reference: &mut Session<'_>,
) -> (Result<u64, Fault>, Result<u64, Fault>) {
    let actual = simulation.step::<true>(systems, inputs.clone(), meter()).unwrap().map_err(|failure| vm_fault(&failure));
    let expected = reference.step(systems, inputs, meter()).unwrap().map_err(|fault| exec_fault(&fault));
    (actual, expected)
}

#[test]
fn optimized_samples_match_exec_frame_by_frame() {
    for (name, program) in common::programs() {
        let entry = program.config.entry.clone();
        if !program.regions[&entry].header.signature.params.is_empty() {
            continue;
        }
        let meter = || FrameMeter { budget: program.config.budget, fuel: program.config.fuel };
        // 未优化版另有逐操作轨迹对照，这里只看优化版。
        for (label, code) in [("优化版", optimized(&program))] {
            let name = format!("{label} {name}");
            let mut simulation = code.simulation();
            let mut reference = Session::new(&program).unwrap();
            for frame in 0..6 {
                let (actual, expected) = step_both(std::slice::from_ref(&entry), vec![], meter, &mut simulation, &mut reference);
                assert_eq!(actual, expected, "{name} 第 {frame} 帧结果");
                same(&name, frame, &simulation, &reference);
            }
        }
    }
}

#[test]
fn optimized_samples_pass_the_ledger_sweep() {
    let mut faults = 0;
    for (name, program) in common::programs() {
        let entry = program.config.entry.clone();
        if !program.regions[&entry].header.signature.params.is_empty() {
            continue;
        }
        let code = optimized(&program);
        for (budget, fuel) in (0..=48).map(|budget| (budget, 1000)).chain((0..=48).map(|fuel| (1000, fuel))) {
            let meter = || FrameMeter { budget, fuel };
            let mut simulation = code.simulation();
            let mut reference = Session::new(&program).unwrap();
            for frame in 0..3 {
                let (actual, expected) = step_both(std::slice::from_ref(&entry), vec![], meter, &mut simulation, &mut reference);
                assert_eq!(actual, expected, "{name} 预算 {budget} 燃料 {fuel} 第 {frame} 帧");
                faults += usize::from(actual.is_err());
                same(&name, frame, &simulation, &reference);
            }
        }
    }
    assert!(faults > 100, "扫描只碰到 {faults} 次耗尽");
}

// —— 演示程序 ——

fn read_sorted_fx(dir: &std::path::Path, is_mod: bool) -> Vec<SourceFile> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("fx")).then_some(path)
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| SourceFile {
            path: path.file_name().unwrap().to_string_lossy().into_owned(),
            text: fs::read_to_string(&path).unwrap(),
            is_mod,
        })
        .collect()
}

/// 编译并装载演示程序，装上全部公开模组。
fn demo_with_mods() -> Loaded {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut sources = read_sorted_fx(&root.join("demo/src/game"), false);
    sources.extend(read_sorted_fx(&root.join("demo/src/mods"), true));
    let sources = faux::library::complete(sources);
    let hosts = sources.iter().filter(|source| !source.is_mod).count();
    let artifacts = faux::emit_artifacts(&sources).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script = serde_json::from_value(json!({ "frames": 1 })).unwrap();
    load_modules(artifacts, hosts, &script).unwrap_or_else(|err| panic!("装载失败：{err}"))
}

fn sample_value(program: &Program, layout: &str) -> Value {
    match &program.config.layouts[layout] {
        Layout::Record(fields) => Value::Object(
            fields.iter().map(|(field, ty)| (field.clone(), sample_value(program, ty))).collect(),
        ),
        Layout::Array(_) => json!([]),
        Layout::Map(_) | Layout::RegistryMap(..) => json!({}),
        Layout::Sum(cases) => {
            let (tag, payload) = cases.iter().next().unwrap();
            json!({ tag: sample_value(program, payload) })
        }
        Layout::FixedArray(element, len) => Value::Array(vec![sample_value(program, element); *len]),
        Layout::RegistryId(values) => json!(values.first().unwrap()),
        Layout::I32 | Layout::I64 | Layout::Entity | Layout::Number(_) | Layout::Snapshot => json!(0),
        Layout::Bool => json!(false),
        Layout::Text | Layout::SaveTicket => json!("optimized"),
    }
}

fn command(program: &Program, tag: &str) -> Event {
    let layout = program
        .config
        .layouts
        .iter()
        .find_map(|(name, layout)| {
            let Layout::Sum(cases) = layout else { return None };
            (name.ends_with("::Command") && cases.contains_key("Plant") && cases.contains_key("Save")).then_some(name)
        })
        .unwrap();
    let Layout::Sum(cases) = &program.config.layouts[layout] else { unreachable!() };
    Event { layout: layout.clone(), value: json!({ tag: sample_value(program, &cases[tag]) }) }
}

fn inputs(program: &Program, frame: usize) -> Vec<Event> {
    match frame {
        5 | 40 => vec![command(program, "Plant")],
        9 | 120 => vec![command(program, "Save")],
        _ => vec![],
    }
}

fn demo_meter() -> FrameMeter {
    FrameMeter { budget: 400_000, fuel: 40_000 }
}

struct Demo<'a> {
    loaded: &'a Loaded,
    setup: String,
}

impl<'a> Demo<'a> {
    fn new(loaded: &'a Loaded) -> Self {
        let setup = loaded.program.regions.keys().find(|name| name.ends_with("::new_game")).unwrap().clone();
        Self { loaded, setup }
    }

    fn start_vm(&self, code: &'a Code) -> Simulation<'a> {
        let mut simulation = code.simulation();
        simulation.root::<true>(&self.setup, demo_meter()).unwrap().unwrap();
        simulation
    }

    fn start_exec(&self) -> Session<'a> {
        let mut reference = Session::new(&self.loaded.program).unwrap();
        reference.root(&self.setup, 0, false, demo_meter()).unwrap().unwrap();
        reference
    }

    /// 一帧：模拟段之后跑表现段，两边比较结果、表现故障和叠加层。
    fn frame(&self, frame: usize, simulation: &mut Simulation<'_>, reference: &mut Session<'_>, label: &str) {
        let program = &self.loaded.program;
        let systems = self.loaded.systems().to_vec();
        let views = self.loaded.views().to_vec();
        let (actual, expected) = step_both(&systems, inputs(program, frame), demo_meter, simulation, reference);
        assert_eq!(actual, expected, "{label} 第 {frame} 帧结果");
        if let Ok(segments) = expected {
            let mut view = reference.clone();
            view.frame -= 1;
            let mut expected_views = vec![];
            for (index, target) in views.iter().enumerate() {
                if let Err(fault) = view.root(target, segments + index as u64, true, demo_meter()).unwrap() {
                    expected_views.push(exec_fault(&fault));
                }
            }
            reference.output = view.output;
            reference.overlay = view.overlay;
            let actual_views: Vec<Fault> =
                simulation.present::<true>(&views, segments, demo_meter()).unwrap().iter().map(vm_fault).collect();
            assert_eq!(actual_views, expected_views, "{label} 第 {frame} 帧表现故障");
            assert_eq!(simulation.overlay, reference.overlay, "{label} 第 {frame} 帧叠加层");
        }
        same(label, frame, simulation, reference);
        assert_eq!(simulation.log, reference.log, "{label} 第 {frame} 帧日志");
    }
}

fn exec_tasks(reference: &mut Session<'_>, program: &Program) -> Vec<Vec<u8>> {
    reference.save_suspended(|task| Saved::capture(task, program)?.encode()).unwrap()
}

fn restore_exec(reference: &mut Session<'_>, program: &Program, saved: &[Vec<u8>]) {
    let tasks = saved.iter().map(|bytes| Saved::decode(bytes).unwrap().restore(program).unwrap()).collect();
    reference.restore_suspended(tasks).unwrap();
}

/// 挂起任务按规范帧比较，见证号和激活号按一一对应（优化版提升了局部、内联了调用，编号与参考执行器不同）。
fn same_tasks(label: &str, frame: usize, simulation: &mut Simulation<'_>, reference: &Session<'_>, program: &Program) {
    let saved = simulation.save_suspended().unwrap();
    simulation.restore_suspended(saved.clone()).unwrap();
    let tested: Vec<_> = saved.iter().map(|bytes| Saved::decode(bytes).unwrap().restore(program).unwrap()).collect();
    assert_eq!(tested.len(), reference.tasks().len(), "{label} 第 {frame} 帧任务数");
    let mut pairing = faux_mid::eval::Pairing::default();
    for (expected, actual) in reference.tasks().iter().zip(&tested) {
        pairing.task(&expected.segments, &actual.segments).unwrap_or_else(|err| panic!("{label} 第 {frame} 帧任务：{err}"));
    }
}

#[test]
fn optimized_demo_with_all_mods_matches_exec_and_resumes_across_modes() {
    let loaded = demo_with_mods();
    let program = &loaded.program;
    let fast = optimized(program);
    let plain = compile(program).unwrap();
    let demo = Demo::new(&loaded);
    // 甲从优化版起步，乙从未优化版起步，各配一个参考执行器；挂起任务每帧按规范帧与参考执行器比较。
    // 两次在帧边界换字节码：挂起任务在同一个世界上由另一份字节码从规范帧恢复。
    let mut first = demo.start_vm(&fast);
    let mut second = demo.start_vm(&plain);
    let mut reference = demo.start_exec();
    let mut twin = demo.start_exec();
    let mut suspended = 0;
    for frame in 0..320 {
        demo.frame(frame, &mut first, &mut reference, "甲");
        demo.frame(frame, &mut second, &mut twin, "乙");
        same_tasks("甲", frame, &mut first, &reference, program);
        same_tasks("乙", frame, &mut second, &twin, program);
        suspended += first.task_count();
        if frame == 100 || frame == 200 {
            assert!(first.task_count() > 0, "第 {frame} 帧没有挂起任务可换手");
            // 第 100 帧：甲 优化→未优化，乙 未优化→优化；第 200 帧换回来。
            let (to_first, to_second) = if frame == 100 { (&plain, &fast) } else { (&fast, &plain) };
            first = first.switch_code(to_first).unwrap();
            second = second.switch_code(to_second).unwrap();
        }
    }
    assert!(suspended > 0, "演示程序没有挂起过任务");
}

/// 挂起任务在优化版与参考执行器之间直接换手：两边从同一个初态各自跑到第一次挂起，编号一致。
#[test]
fn optimized_continuations_resume_in_exec_and_back() {
    let meter = || FrameMeter { budget: 64, fuel: 64 };
    let finish_vm = |simulation: &mut Simulation<'_>| {
        for _ in 0..16 {
            if simulation.task_count() == 0 {
                return;
            }
            simulation.step::<true>(&[], vec![], meter()).unwrap().unwrap();
        }
        panic!("优化版未在预期帧数内结束");
    };
    let finish_exec = |reference: &mut Session<'_>| {
        for _ in 0..16 {
            if reference.task_count() == 0 {
                return;
            }
            reference.step(&[], vec![], meter()).unwrap().unwrap();
        }
        panic!("参考执行器未在预期帧数内结束");
    };
    let mut cases = 0;
    for (name, program) in common::programs() {
        let entry = program.config.entry.clone();
        if !program.regions[&entry].header.signature.params.is_empty() {
            continue;
        }
        let fast = optimized(&program);
        let plain = compile(&program).unwrap();
        // 先确认这个程序跑完开局后有挂起任务。
        let mut probe = Session::new(&program).unwrap();
        if probe.root(&entry, 0, false, meter()).unwrap().is_err() || probe.task_count() == 0 {
            continue;
        }
        cases += 1;
        let mut baseline = Session::new(&program).unwrap();
        baseline.root(&entry, 0, false, meter()).unwrap().unwrap();
        finish_exec(&mut baseline);
        for (label, code) in [("优化版", &fast), ("未优化版", &plain)] {
            // 优化版或未优化版存的续体交给参考执行器接着跑。
            let mut simulation = code.simulation();
            simulation.root::<true>(&entry, meter()).unwrap().unwrap();
            let saved = simulation.save_suspended().unwrap();
            let mut reference = Session::new(&program).unwrap();
            reference.root(&entry, 0, false, meter()).unwrap().unwrap();
            exec_tasks(&mut reference, &program);
            restore_exec(&mut reference, &program, &saved);
            finish_exec(&mut reference);
            assert_eq!(reference.world.resource_snapshot(), baseline.world.resource_snapshot(), "{name} {label}→exec 资源");
            assert_eq!(reference.output, baseline.output, "{name} {label}→exec 输出");
            // 参考执行器存的续体交给优化版或未优化版接着跑。
            let mut reference = Session::new(&program).unwrap();
            reference.root(&entry, 0, false, meter()).unwrap().unwrap();
            let saved = exec_tasks(&mut reference, &program);
            let mut simulation = code.simulation();
            simulation.root::<true>(&entry, meter()).unwrap().unwrap();
            simulation.save_suspended().unwrap();
            simulation.restore_suspended(saved).unwrap();
            finish_vm(&mut simulation);
            assert_eq!(simulation.resources(), baseline.world.resource_snapshot(), "{name} exec→{label} 资源");
            assert_eq!(simulation.output, baseline.output, "{name} exec→{label} 输出");
        }
        // 优化版与未优化版之间：同一个世界上换字节码。
        for (from, to) in [(&fast, &plain), (&plain, &fast)] {
            let mut simulation = from.simulation();
            simulation.root::<true>(&entry, meter()).unwrap().unwrap();
            let mut simulation = simulation.switch_code(to).unwrap();
            finish_vm(&mut simulation);
            assert_eq!(simulation.resources(), baseline.world.resource_snapshot(), "{name} 换字节码后资源");
        }
    }
    assert!(cases > 0, "没有带挂起任务的样例");
}

#[test]
fn optimized_demo_frame_passes_the_ledger_sweep() {
    let loaded = demo_with_mods();
    let program = &loaded.program;
    let fast = optimized(program);
    let plain = compile(program).unwrap();
    let demo = Demo::new(&loaded);
    let systems = loaded.systems().to_vec();
    let mut optimized = demo.start_vm(&fast);
    let mut unoptimized = demo.start_vm(&plain);
    let mut reference = demo.start_exec();
    let mut twin = demo.start_exec();
    for frame in 0..12 {
        demo.frame(frame, &mut optimized, &mut reference, "预热");
        demo.frame(frame, &mut unoptimized, &mut twin, "预热");
    }
    // 同一帧从零往上试预算（燃料充足），再试燃料（预算充足）；故障整帧回滚，所以可以在同一个会话上重试。
    for budget_sweep in [true, false] {
        let mut value = 0u64;
        let mut faults = 0;
        loop {
            let meter = || if budget_sweep {
                FrameMeter { budget: value, fuel: 1_000_000 }
            } else {
                FrameMeter { budget: 1_000_000, fuel: value }
            };
            let actual = optimized.step::<true>(&systems, vec![], meter()).unwrap().map_err(|failure| vm_fault(&failure));
            let expected = unoptimized.step::<true>(&systems, vec![], meter()).unwrap().map_err(|failure| vm_fault(&failure));
            assert_eq!(actual, expected, "{} {value}", if budget_sweep { "预算" } else { "燃料" });
            if value % 97 == 0 || actual.is_ok() {
                let exec = reference.step(&systems, vec![], meter()).unwrap().map_err(|fault| exec_fault(&fault));
                assert_eq!(actual, exec, "参考执行器 {} {value}", if budget_sweep { "预算" } else { "燃料" });
            }
            if actual.is_ok() {
                same("扫描后", 0, &optimized, &reference);
                break;
            }
            faults += 1;
            value += 1 + value / 48;
        }
        assert!(faults > 10, "扫描只碰到 {faults} 次耗尽");
    }
}


// —— 装载时管线：确定性、校验与缓存 ——

#[test]
fn load_time_pipeline_is_deterministic_and_verifies() {
    let loaded = demo_with_mods();
    let mut programs = common::programs();
    programs.push(("演示程序".into(), loaded.program.clone()));
    for (name, program) in &programs {
        let (first, _) = compile_optimized(program, Passes::ALL, Budget::default()).unwrap();
        let (second, _) = compile_optimized(program, Passes::ALL, Budget::default()).unwrap();
        assert_eq!(first.bytes(), second.bytes(), "{name} 两次装载的字节码不同");
        faux_vm::verify_optimized(program, &first.bytes()).unwrap_or_else(|err| panic!("{name} 校验不过：{err}"));
    }
}

fn cache_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("faux-vm-cache-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// 改写缓存里的字节码并重算摘要：只有字节码校验能拒绝它。
fn forge(path: &std::path::Path, change: impl FnOnce(&mut Value) -> bool) -> bool {
    let bytes = fs::read(path).unwrap();
    let at = bytes.iter().position(|byte| *byte == b'\n').unwrap();
    let body = &bytes[at + 1..];
    let split = body.iter().position(|byte| *byte == b'\n').unwrap();
    let mut code: Value = serde_json::from_slice(&body[split + 1..]).unwrap();
    if !change(&mut code) {
        return false;
    }
    let body = [body[..=split].to_vec(), serde_json::to_vec(&code).unwrap()].concat();
    let file = [faux_exec::resume::digest(&body).into_bytes(), b"\n".to_vec(), body].concat();
    fs::write(path, file).unwrap();
    true
}

#[test]
fn bytecode_cache_rejects_damaged_or_forged_entries() {
    let loaded = demo_with_mods();
    let program = &loaded.program;
    let dir = cache_dir("demo");
    let (fresh, _, hit) = faux_vm::compile_cached(program, Passes::ALL, Budget::default(), &dir).unwrap();
    assert!(!hit, "空缓存不该命中");
    let (cached, _, hit) = faux_vm::compile_cached(program, Passes::ALL, Budget::default(), &dir).unwrap();
    assert!(hit, "第二次装载应命中缓存");
    assert_eq!(cached.bytes(), fresh.bytes());
    let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    // 任一字节改动：摘要不符，重算并覆盖。
    let original = fs::read(&path).unwrap();
    for position in [0, 70, original.len() / 2, original.len() - 2] {
        let mut damaged = original.clone();
        damaged[position] ^= 0x01;
        fs::write(&path, &damaged).unwrap();
        let (code, _, hit) = faux_vm::compile_cached(program, Passes::ALL, Budget::default(), &dir).unwrap();
        assert!(!hit, "第 {position} 字节改动后仍命中缓存");
        assert_eq!(code.bytes(), fresh.bytes());
    }
    // 摘要相符但内容被改：字节码校验拒绝。
    let optimized_function = |code: &mut Value| -> Option<usize> {
        code["funcs"].as_array().unwrap().iter().position(|func| func["optimized"] == json!(true)
            && func["ops"].as_array().unwrap().iter().any(|op| op.get("Opt").is_some_and(|op| op.get("Charge").is_some())))
    };
    let forgeries: Vec<(&str, Box<dyn Fn(&mut Value) -> bool>)> = vec![
        ("位点不属于任何规范区域", Box::new(|code: &mut Value| {
            let Some(index) = optimized_function(code) else { return false };
            code["funcs"][index]["sites"][1]["node"] = json!("[\"伪造\",\"0\",[]]");
            true
        })),
        ("寄存器越界", Box::new(|code: &mut Value| {
            let Some(index) = optimized_function(code) else { return false };
            let ops = code["funcs"][index]["ops"].as_array_mut().unwrap();
            let Some(op) = ops.iter_mut().find(|op| op.get("Opt").is_some_and(|op| op.get("Move").is_some())) else { return false };
            op["Opt"]["Move"][1] = json!(100_000);
            true
        })),
        ("去掉回边的计费", Box::new(|code: &mut Value| {
            let Some(index) = optimized_function(code) else { return false };
            let ops = code["funcs"][index]["ops"].as_array_mut().unwrap();
            for op in ops.iter_mut().filter(|op| op.get("Opt").is_some_and(|op| op.get("Charge").is_some())) {
                *op = json!("Mark");
            }
            true
        })),
        ("恢复点改到别处", Box::new(|code: &mut Value| {
            let funcs = code["funcs"].as_array_mut().unwrap();
            let Some(func) = funcs.iter_mut().find(|func| func["resume"].as_array().is_some_and(|resume| resume.len() > 1)) else { return false };
            func["resume"][1]["point"] = func["sites"][0].clone();
            true
        })),
    ];
    for (what, change) in forgeries {
        faux_vm::compile_cached(program, Passes::ALL, Budget::default(), &dir).unwrap();
        assert!(forge(&path, change), "{what}：找不到可改的地方");
        let (code, _, hit) = faux_vm::compile_cached(program, Passes::ALL, Budget::default(), &dir).unwrap();
        assert!(!hit, "{what}：被改过的字节码没有被拒绝");
        assert_eq!(code.bytes(), fresh.bytes());
    }
    let _ = fs::remove_dir_all(&dir);
}

/// 未优化版在每个样例上逐帧的结果（含故障种类与位点）必须与参考执行器完全一致。
#[test]
fn unoptimized_samples_match_exec_fault_kind_and_site() {
    for (name, program) in common::programs() {
        let entry = program.config.entry.clone();
        if !program.regions[&entry].header.signature.params.is_empty() {
            continue;
        }
        let meter = || FrameMeter { budget: program.config.budget, fuel: program.config.fuel };
        let code = compile(&program).unwrap();
        let mut simulation = code.simulation();
        let mut reference = Session::new(&program).unwrap();
        for frame in 0..6 {
            let (actual, expected) = step_both(std::slice::from_ref(&entry), vec![], meter, &mut simulation, &mut reference);
            assert_eq!(actual, expected, "未优化版 {name} 第 {frame} 帧结果");
            same(&name, frame, &simulation, &reference);
        }
    }
}

/// 和型载荷里带文本的值：构造、匹配、比较、跨循环传递、当实参和存进资源，
/// 逐帧与参考执行器一致；再扫描预算，故障的种类与位点也一致。
#[test]
fn text_in_sum_payloads_matches_exec() {
    const TEXT: &str = r#"
module probe : sim; use std.game.*

enum Word { Empty, Say(Text), Pair(Text, i32) }

struct LogState { last: Word, hits: i32, turn: i32 }; var log: LogState = default

fn weigh(word: Word, depth: i32) -> i32 {
    var total = depth
    for step in 0..3 {
        total += match word {
            Word.Empty => 1
            Word.Say(text) => if text == "three" { 30 } else { 2 }
            Word.Pair(text, count) => if text == "pair" { count + step } else { 5 }
        }
    }
    total
}

phase update

system talk in update {
    alias l = log
    l.turn += 1
    var word = Word.Empty
    for index in 0..6 {
        if index == 3 { word = Word.Say("three") }
        if index == 4 { word = Word.Pair("pair", l.turn) }
        if index == 5 { word = Word.Say("other") }
        l.hits += weigh(word, index)
        if word == l.last { l.hits += 100 }
        if index % 2 == l.turn % 2 { l.last = word }
    }
}
"#;
    let source = SourceFile { path: "probe.fx".into(), text: TEXT.into(), is_mod: false };
    let artifacts = faux::emit_artifacts(&[source]).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script = serde_json::from_value(json!({ "frames": 1 })).unwrap();
    let loaded = load_modules(artifacts, 1, &script).unwrap_or_else(|err| panic!("装载失败：{err}"));
    let program = &loaded.program;
    let (code, report) = compile_optimized(program, Passes::ALL, Budget::default()).unwrap();
    assert!(report.kept.is_empty(), "有函数没有优化：{:?}", report.kept);
    let systems = ["probe::talk".to_owned()];
    for budget in (0..160).chain([100_000]) {
        let meter = || FrameMeter { budget, fuel: 100_000 };
        let mut simulation = code.simulation();
        let mut reference = Session::new(program).unwrap();
        for frame in 0..5 {
            let (actual, expected) = step_both(&systems, vec![], meter, &mut simulation, &mut reference);
            assert_eq!(actual, expected, "预算 {budget} 第 {frame} 帧");
            assert!(budget < 100_000 || actual.is_ok(), "预算充足却失败：{actual:?}");
            same("文本载荷", frame, &simulation, &reference);
        }
    }
}

/// 编译一段程序，优化版与参考执行器逐帧对照；`budgets` 里每个预算各跑一遍。
fn compare_source(text: &str, system: &str, frames: usize, budgets: impl Iterator<Item = u64>) {
    let source = SourceFile { path: "probe.fx".into(), text: text.into(), is_mod: false };
    let core = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../std/core.fx");
    let core = SourceFile { path: "core.fx".into(), text: fs::read_to_string(core).unwrap(), is_mod: false };
    let artifacts = faux::emit_artifacts(&[core, source]).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script = serde_json::from_value(json!({ "frames": 1 })).unwrap();
    let loaded = load_modules(artifacts, 2, &script).unwrap_or_else(|err| panic!("装载失败：{err}"));
    let program = &loaded.program;
    let (code, report) = compile_optimized(program, Passes::ALL, Budget::default()).unwrap();
    assert!(report.kept.is_empty(), "有函数没有优化：{:?}", report.kept);
    let systems = [system.to_owned()];
    for budget in budgets {
        let meter = || FrameMeter { budget, fuel: 1_000_000 };
        let mut simulation = code.simulation();
        let mut reference = Session::new(program).unwrap();
        for frame in 0..frames {
            let (actual, expected) = step_both(&systems, vec![], meter, &mut simulation, &mut reference);
            assert_eq!(actual, expected, "预算 {budget} 第 {frame} 帧");
            assert!(budget < 1_000_000 || actual.is_ok(), "预算充足却失败：{actual:?}");
            same("对照", frame, &simulation, &reference);
        }
    }
}

/// 查询行上的组件直接访问：遍历途中销毁别的实体、卸下再装回组件、经别名写字段和整记录。
#[test]
fn components_through_query_rows_match_exec() {
    compare_source(r#"
module probe : sim; use std.game.*

struct Spot { x: fix, y: fix }
struct Body { at: Spot, kind: i16, weight: i32 }; impl Component for Body {}
struct Mark { hits: i32, last: Entity? }; impl Component for Mark {}

struct LogState { seen: i32, sum: fix, turn: i32 }; var log: LogState = default

phase update

system crowd in update {
    alias l = log
    l.turn += 1
    if l.turn == 1 {
        for index in 0..6 {
            let id = spawn(Body { at: Spot { x: fix(index), y: 0.5 }, kind: i16(index % 3), weight: index * 7 })
            if index % 2 == 0 { id.add(Mark { hits: index, last: none }) }
        }
    }
    for (id, body, mark) in query2::<&Body, &Mark>() {
        l.seen += 1
        for (other, seen) in query1::<Body>() {
            guard seen.kind == body.kind else { continue }
            l.sum += abs(seen.at.x - body.at.x) + seen.at.y
            mark.hits += i32(seen.kind) + seen.weight
            if other != id and l.turn == 3 { destroy(other) }
        }
        body.at = Spot { x: body.at.y, y: body.at.x * 0.5 }
        body.weight -= 3
        mark.last = id
    }
    if l.turn == 2 {
        for (id, body) in query1::<&Body>() {
            if body.kind == 1 {
                id.add(Mark { hits: 100, last: id })
            }
            if let old = id[Mark]?, old.hits > 100 {
                id.remove::<Mark>()
                id.add(Mark { hits: 1, last: none })
            }
        }
    }
}
"#, "probe::crowd", 6, (0..400).step_by(7).chain([1_000_000]));
}

/// 资源数组元素的字和记录直接访问，越界的下标在投影处报错。
#[test]
fn array_elements_match_exec() {
    compare_source(r#"
module probe : sim; use std.game.*

struct Flow { dy: fix, dx: fix }

struct GridState { flows: [Flow], cells: [i32], turn: i32, total: fix }; var grid: GridState = default

phase update

system flow in update {
    alias g = grid
    g.turn += 1
    if g.turn == 1 {
        for index in 0..70 {
            g.flows.push(Flow { dy: fix(index), dx: 0.25 })
            g.cells.push(index * index)
        }
    }
    for index in 0..70 {
        let flow = g.flows[index]
        g.total += flow.dx - flow.dy * 0.5
        g.flows[index].dx += 1.0
        g.flows[69 - index] = Flow { dy: flow.dx, dx: g.flows[index].dx }
        g.cells[index] = g.cells[(index * 3) % 70] / 2 + index
    }
}
"#, "probe::flow", 4, (0..900).step_by(53).chain([1_000_000]));
}

/// 与 `i32::MAX` 比较大小时，更宽的数可以超过它。
#[test]
fn wide_numbers_compare_with_the_largest_small_constant() {
    compare_source(r#"
module probe : sim; use std.game.*

struct LogState { value: i64, over: i32, under: i32 }; var log: LogState = default

phase update

system grow in update {
    alias l = log
    l.value += 1500000000
    if l.value > 2147483647 { l.over += 1 }
    if l.value <= 2147483647 { l.under += 1 }
}
"#, "probe::grow", 4, [1_000_000].into_iter());
}
