//! 修改后才出现的递归。旧调用方加入环时，验证整条调用链及撤回后的状态。
use faux::SourceFile;
use faux_exec::{model::Fault, reference::ExecutionFault};
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use faux_vm::count;
use serde_json::{Value, json};

const DEPTH: i32 = 12_000;
const BASE: &str = r#"
module scan : sim
var total:i32 = 0
fn walk(n:i32)->i32 { 0 }
fn left(n:i32, x:inout i32, seen:ref i32, divisor:i32)->i32 {
    if n == 0 { return seen / divisor }
    x += 1
    let child = right(n - 1, &x, &seen, divisor)
    child + n
}
fn right(n:i32, x:inout i32, seen:ref i32, divisor:i32)->i32 { seen }
fn run(n:i32, divisor:i32)->i32 { left(n, &total, &total, divisor) }
fn read_total()->i32 { total }
"#;

const WALK: &str = "{ if n == 0 { 0 } else { walk(n - 1) + 1 } }";
const RIGHT: &str = r#"{
    if n == 0 { return seen / divisor }
    x += 2
    let child = left(n - 1, &x, &seen, divisor)
    child + n
}"#;

fn increment(n: i32) -> i32 {
    // 奇数层从 left 多走一步，每一对 left、right 修改同一格三次。
    n / 2 * 3 + n % 2
}

fn exercise(
    mut work: impl FnMut(&str, &[Value]) -> Result<Option<Value>, Error>,
) -> Vec<ExecutionFault> {
    assert_eq!(work("scan::walk", &[json!(DEPTH)]), Ok(Some(json!(DEPTH))));
    let mut faults = vec![];
    // 两个深度分别在未改的 left 和新 right 出错，已经沿途写入的 total 必须回滚。
    for n in [DEPTH, DEPTH + 1] {
        let error = work("scan::run", &[json!(n), json!(0)]).unwrap_err();
        let Error::Fault(fault) = error else {
            panic!("{error:?}")
        };
        assert_eq!(fault.kind, Fault::DivideZero);
        faults.push(fault);
        assert_eq!(work("scan::read_total", &[]), Ok(Some(json!(0))));
    }
    assert_ne!(faults[0].site, faults[1].site);
    // 最深处的 ref 读到沿途 inout 的写入，逐层返回还需要本层的 n。
    let n = DEPTH + 1;
    let expected = increment(n) + n * (n + 1) / 2;
    assert_eq!(
        work("scan::run", &[json!(n), json!(1)]),
        Ok(Some(json!(expected)))
    );
    assert_eq!(work("scan::read_total", &[]), Ok(Some(json!(increment(n)))));
    faults
}

fn assert_all_aot(instance: &Instance) {
    let report = instance.executable().report();
    assert!(report.bytecode.is_empty());
    assert!(report.compiled.is_empty() && report.reused_jit.is_empty());
    for entry in ["scan::walk", "scan::left", "scan::right", "scan::run"] {
        assert!(report.aot.contains(entry), "{entry}");
    }
}

#[test]
fn self_recursion_and_a_new_back_edge_keep_their_arguments_faults_and_state() {
    let base = Release::compile(&[SourceFile {
        path: "scan.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let next = base
        .edit(&json!([
            {"revise":"scan::walk", "body":WALK},
            {"revise":"scan::right", "body":RIGHT}
        ]))
        .unwrap();
    let mut reference = next.instantiate().unwrap();
    let expected = exercise(|name, args| reference.work(name, args));
    let dir = std::env::temp_dir().join(format!("faux-recursion-{}", std::process::id()));
    let build = |release: &Release, profile| {
        Instance::new(
            Executable::build_program(release.clone(), Default::default(), &dir, profile).unwrap(),
        )
        .unwrap()
    };
    for delta in [None, Some(Profile::Interpreter), Some(Profile::Jit)] {
        let mut live = if let Some(profile) = delta {
            let mut live = build(&base, profile);
            assert_all_aot(&live);
            let plan = live.prepare(next.clone(), Default::default()).unwrap();
            live.adopt(plan).unwrap();
            live
        } else {
            let full = build(&next, Profile::Jit);
            assert_all_aot(&full);
            full
        };
        count::start();
        let faults = exercise(|name, args| live.work(name, args));
        let stats = count::take();
        assert_eq!(faults, expected, "{delta:?}");
        let report = live.executable().report();
        for changed in ["scan::walk", "scan::right"] {
            match delta {
                Some(Profile::Interpreter) => {
                    assert!(report.bytecode.contains_key(changed));
                    assert!(!count::ENABLED || stats.regions.contains_key(changed));
                }
                Some(Profile::Jit) => {
                    assert!(
                        report.compiled.contains(changed) || report.reused_jit.contains(changed)
                    );
                    assert!(!count::ENABLED || stats.jit_regions.contains_key(changed));
                }
                None => {}
            }
        }
        if delta != Some(Profile::Interpreter) {
            assert!(report.bytecode.is_empty());
            assert_eq!(stats.ops, 0);
        }
        if delta.is_some() {
            let undo = live.prepare(base.clone(), Default::default()).unwrap();
            live.adopt(undo).unwrap();
            assert_all_aot(&live);
            assert_eq!(live.invoke("scan::walk", &[json!(DEPTH)]).unwrap(), 0);
            // 撤回后 right 立即返回，不再读除数。旧版本继续使用已经提交的总数。
            let n = DEPTH + 1;
            let total = increment(n) + 1;
            assert_eq!(
                live.invoke("scan::run", &[json!(n), json!(0)]).unwrap(),
                total + n
            );
            assert_eq!(live.invoke("scan::read_total", &[]).unwrap(), total);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_changed_member_of_a_cycle_alternates_between_native_and_delta() {
    let source = BASE.replace("{ seen }", RIGHT);
    let base = Release::compile(&[SourceFile {
        path: "scan.fox".into(),
        text: source,
        is_mod: false,
    }])
    .unwrap();
    let changed = base
        .edit(&json!([{"revise":"scan::right", "body":RIGHT.replace("x += 2", "x += 2\n    x += 2")}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-cycle-{}", std::process::id()));
    let mut reference = changed.instantiate().unwrap();
    let fail = [json!(DEPTH + 1), json!(0)];
    let ok = [json!(DEPTH), json!(1)];
    let fault = reference.work("scan::run", &fail).unwrap_err();
    assert!(matches!(&fault, Error::Fault(f) if f.kind == Fault::DivideZero));
    let result = reference.work("scan::run", &ok).unwrap().unwrap();
    assert_eq!(result, DEPTH / 2 * 5 + DEPTH * (DEPTH + 1) / 2);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let baseline =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let edited = baseline.prepare(changed.clone()).unwrap();
        let mut live = Instance::new(edited).unwrap();
        live.executable().export(&dir).unwrap();
        let reopened = Executable::load(&dir, profile).unwrap();
        for instance in [&mut live, &mut Instance::new(reopened).unwrap()] {
            let plan = instance.executable().report();
            assert!(plan.aot.contains("scan::left"));
            assert!(plan.aot.contains("scan::run"));
            assert!(!plan.aot.contains("scan::right"));
            assert_eq!(instance.work("scan::run", &fail).unwrap_err(), fault);
            assert_eq!(instance.invoke("scan::read_total", &[]).unwrap(), 0);
            count::start();
            let actual = instance.invoke("scan::run", &ok).unwrap();
            let stats = count::take();
            assert_eq!(actual, result);
            if !count::ENABLED {
                continue;
            }
            let expected = (DEPTH as u64 / 2, DEPTH as u64 / 2);
            match profile {
                Profile::Interpreter => {
                    assert!(stats.ops > 0);
                    assert_eq!((stats.native_to_vm, stats.vm_to_native), expected);
                    assert_eq!((stats.aot_to_jit, stats.jit_to_aot), (0, 0));
                }
                Profile::Jit => {
                    assert_eq!(stats.ops, 0);
                    assert_eq!((stats.native_to_vm, stats.vm_to_native), (0, 0));
                    assert_eq!((stats.aot_to_jit, stats.jit_to_aot), expected);
                    assert_eq!(stats.jit_regions["scan::right"].calls, expected.0);
                    assert_eq!(stats.jit_regions["scan::right"].resumes, 0);
                }
            }
        }
        // 移除回边，保留 right 的已编译批次。现在 right 仍会经过调用恢复点。
        let no_cycle = changed
            .edit(&json!([
                {"revise":"scan::left","body":"{ seen }"},
                {"revise":"scan::run","body":"{ right(n, &total, &total, divisor) }"}
            ]))
            .unwrap();
        let acyclic = live.executable().prepare(no_cycle).unwrap();
        if profile == Profile::Jit {
            assert!(acyclic.report().reused_jit.contains("scan::right"));
        }
        let mut back = Instance::new(acyclic).unwrap();
        assert_eq!(back.invoke("scan::run", &[json!(2), json!(1)]).unwrap(), 6);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn old_catalog_rechecks_new_cycles_and_fixed_old_plan_requests_rebuild() {
    use faux_native::{aot::AotModule, bundle::StaticBundle};
    let release = Release::compile(&[SourceFile {
        path: "scan.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let baseline = release.load_program(Default::default()).unwrap();
    let domains = Default::default();
    let (table, _) = StaticBundle::build(&baseline, None, &domains).unwrap();
    let mut data = json!(table);
    assert!(data["image"].get("heap_calls").is_none());
    // 从目录删除旧 ABI 尚没有的前提。原 left 没有恢复点，增加回边后不能继续直接调用。
    for entry in data["versions"].as_object_mut().unwrap().values_mut() {
        entry["requires"]
            .as_array_mut()
            .unwrap()
            .retain(|p| p["key"].get("Recursive").is_none());
    }
    let changed = release
        .edit(&json!([{"revise":"scan::right","body":RIGHT}]))
        .unwrap();
    for old in ["faux.aot.bundle.abi.v8", "faux.aot.bundle.abi.v9"] {
        data["abi_version"] = json!(old);
        let catalog: StaticBundle = serde_json::from_value(data.clone()).unwrap();
        let mut original = release.load_program(Default::default()).unwrap();
        let selected = catalog.clone().publish(&mut original, &domains).unwrap();
        assert_eq!(selected.symbols.len(), original.program.regions.len());
        let mut current = changed.load_program(Default::default()).unwrap();
        let selected = catalog.publish(&mut current, &domains).unwrap();
        assert!(!selected.symbols.contains_key("scan::left"));
        assert!(selected.symbols.contains_key("scan::run"));
    }

    let dir = std::env::temp_dir().join(format!("faux-cycle-abi-{}", std::process::id()));
    let current = changed.load_program(Default::default()).unwrap();
    let module =
        AotModule::compile_program(&current.program, &["scan::run".into()], &[], &dir).unwrap();
    let manifest = module.export_bundle(&dir, &Default::default()).unwrap();
    let mut data: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    AotModule::load_bundle(&dir).unwrap();
    data["abi_version"] = json!("faux.aot.bundle.abi.v9");
    data["image"].as_object_mut().unwrap().remove("heap_calls");
    std::fs::write(manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let reason = AotModule::load_bundle(&dir).err().unwrap();
    assert!(
        reason.contains("scan::left") && reason.contains("重新构建"),
        "{reason}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
