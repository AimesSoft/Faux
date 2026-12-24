mod common;

use common::programs;
use faux::SourceFile;
use faux_exec::{
    abi::Layout,
    ir::{Op as ExecOp, Program},
    reference::{Event, FrameMeter},
};
use faux_mid::{
    build,
    eval::{
        SessionDiffer,
        replay::{EntryKind, check_passes},
    },
    ir::*,
    verify,
};
use faux_pipeline::{Loaded, Script, load_modules};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn shape(program: &Program) -> Module {
    let module = build::module(program).unwrap();
    verify::verify(&module).unwrap();
    module
}

fn retarget(target: &mut Target, blocks: &BTreeMap<BlockId, BlockId>) {
    if let Some(next) = blocks.get(&target.block) {
        target.block = *next;
    }
}

/// 重编号非入口基本块，实际改变控制流标识而不改变语义。
fn rename_blocks(module: &Module) -> Module {
    let mut module = module.clone();
    for function in module.functions.values_mut() {
        let next = function
            .blocks
            .iter()
            .map(|block| block.id.0)
            .max()
            .unwrap()
            + 1;
        let blocks = function
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                (index != 0).then_some((block.id, BlockId(next + index as u32)))
            })
            .collect::<BTreeMap<_, _>>();
        for block in &mut function.blocks {
            if let Some(id) = blocks.get(&block.id) {
                block.id = *id;
            }
            match &mut block.end.term {
                Term::Br(_, yes, no) => {
                    retarget(yes, &blocks);
                    retarget(no, &blocks);
                }
                Term::Jump(target)
                | Term::Yield { next: target, .. }
                | Term::Call { next: target, .. }
                | Term::Next { next: target, .. } => retarget(target, &blocks),
                Term::RawTerm {
                    normal, exhausted, ..
                } => {
                    retarget(&mut normal.target, &blocks);
                    retarget(&mut exhausted.target, &blocks);
                }
                Term::Ret(_) => {}
            }
        }
    }
    module
}

/// 把每个返回拆成跳转加独立返回块，实际改变控制流而不改变语义。
fn split_returns(module: &Module) -> Module {
    let mut module = module.clone();
    for function in module.functions.values_mut() {
        let mut next = function
            .blocks
            .iter()
            .map(|block| block.id.0)
            .max()
            .unwrap()
            + 1;
        let mut added = vec![];
        for block in &mut function.blocks {
            if matches!(block.end.term, Term::Ret(_)) {
                let id = BlockId(next);
                next += 1;
                let term = std::mem::replace(
                    &mut block.end.term,
                    Term::Jump(Target {
                        block: id,
                        args: vec![],
                    }),
                );
                added.push(Block {
                    id,
                    params: vec![],
                    body: vec![],
                    end: Terminator { term, at: None },
                });
            }
        }
        function.blocks.extend(added);
    }
    module
}

fn promote_locals(module: &Module) -> Module {
    faux_mid::promote::apply(module).module
}

fn fold_constants(module: &Module) -> Module {
    faux_mid::fold::run(
        module,
        &Default::default(),
        faux_mid::fold::Options::closed(),
    )
    .unwrap()
}

fn wrong_const(module: &Module) -> Module {
    let mut module = module.clone();
    for function in module.functions.values_mut() {
        for block in &mut function.blocks {
            for inst in &mut block.body {
                if let Op::Const(Value::Number(number)) = &mut inst.op
                    && number.as_i64() == Some(5)
                {
                    *number = 6.into();
                }
            }
        }
    }
    module
}

fn drop_charges(module: &Module) -> Module {
    let mut module = module.clone();
    for function in module.functions.values_mut() {
        for block in &mut function.blocks {
            block.body.retain(|inst| !matches!(inst.op, Op::Charge(_)));
        }
    }
    module
}

fn skip_extern(module: &Module) -> Module {
    let mut module = module.clone();
    let mut changed = false;
    for function in module.functions.values_mut() {
        for block in &mut function.blocks {
            for inst in &mut block.body {
                if let Op::RawOp { raw, .. } = &mut inst.op
                    && let ExecOp::ExternCall(_, name, _, _) = &mut raw.op
                {
                    assert_eq!(name, "host.bump");
                    inst.op = Op::Const(json!(6));
                    inst.at = None;
                    changed = true;
                }
            }
        }
    }
    assert!(changed, "没有命中原样外部调用");
    module
}

fn charge_without_extern(module: &Module) -> Module {
    let mut module = module.clone();
    let mut changed = false;
    for function in module.functions.values_mut() {
        for block in &mut function.blocks {
            let mut replacement = vec![];
            for inst in std::mem::take(&mut block.body) {
                if let Op::RawOp { raw, .. } = &inst.op
                    && let ExecOp::ExternCall(_, _, _, true) = &raw.op
                {
                    let mut charge_at = inst.at.clone();
                    charge_at.as_mut().unwrap().site.ordinal += 1;
                    replacement.push(Inst {
                        results: vec![],
                        op: Op::Charge(ChargeClass::Inherited),
                        at: charge_at,
                    });
                    replacement.push(Inst {
                        results: inst.results.clone(),
                        op: Op::Const(json!(6)),
                        at: None,
                    });
                    changed = true;
                } else {
                    replacement.push(inst);
                }
            }
            block.body = replacement;
        }
    }
    assert!(changed, "没有命中带计费的原样外部调用");
    module
}

fn meter() -> FrameMeter {
    FrameMeter {
        budget: 100_000,
        fuel: 100_000,
    }
}

fn record_session(
    name: &str,
    program: &Program,
    frames: usize,
) -> (Module, faux_mid::eval::replay::Recording) {
    let module = shape(program);
    let mut differ = SessionDiffer::new(program, &module).unwrap();
    differ.tested.record_entries();
    for frame in 0..frames {
        let result = differ
            .step(&[program.config.entry.clone()], vec![], meter())
            .unwrap_or_else(|err| panic!("{name} 第 {frame} 帧：{err}"))
            .unwrap_or_else(|fault| panic!("{name} 第 {frame} 帧故障：{fault:?}"));
        assert!(result > 0);
    }
    let recording = differ.tested.take_recording().expect("没有记录器");
    assert!(!recording.entries().is_empty(), "{name} 没有截取入口");
    (module, recording)
}

#[test]
fn public_query_and_tasks_replay_after_each_pass() {
    for (name, frames) in [("query", 1), ("tasks", 3)] {
        let program = programs()
            .into_iter()
            .find(|(candidate, _)| candidate == &format!("loads/{name}"))
            .unwrap()
            .1;
        let (module, recording) = record_session(name, &program, frames);
        assert!(recording.count("tick") >= frames);
        if name == "tasks" {
            assert!(recording.count("worker") >= 64, "没有截到批量任务");
            assert!(
                recording
                    .entries()
                    .iter()
                    .any(|entry| entry.kind() == EntryKind::Resume),
                "没有截到任务恢复入口"
            );
        }
        let hot = recording.hot_regions(4);
        let entries = recording.select(&hot);
        check_passes(
            &program,
            &module,
            &[
                ("重编号基本块", rename_blocks),
                ("拆分返回", split_returns),
                ("提升局部", promote_locals),
                ("折叠常量", fold_constants),
            ],
            &entries,
        )
        .unwrap_or_else(|err| panic!("{name}：{err}"));
    }
}

fn read_sorted_fx(dir: &Path, is_mod: bool) -> Vec<SourceFile> {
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

fn compile_demo() -> Loaded {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let game = read_sorted_fx(&root.join("demo/src/game"), false);
    let count = game.len();
    let sources = faux::library::complete(game);
    let hosts = sources.len() - count;
    let artifacts =
        faux::emit_artifacts(&sources).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script =
        serde_json::from_value(json!({ "frames": 1, "budget": 400_000, "fuel": 40_000 })).unwrap();
    load_modules(artifacts, hosts, &script).unwrap_or_else(|err| panic!("装载失败：{err}"))
}

fn sample_value(program: &Program, layout: &str) -> Value {
    match &program.config.layouts[layout] {
        Layout::Record(fields) => Value::Object(
            fields
                .keys()
                .map(|field| (field.clone(), sample_value(program, &fields[field])))
                .collect(),
        ),
        Layout::Array(_) => json!([]),
        Layout::Map(_) => json!({}),
        Layout::Sum(cases) => {
            let (tag, payload) = cases.iter().next().unwrap();
            json!({ tag: sample_value(program, payload) })
        }
        Layout::FixedArray(element, len) => {
            Value::Array(vec![sample_value(program, element); *len])
        }
        Layout::RegistryId(values) => json!(values.first().unwrap()),
        Layout::RegistryMap(..) => json!({}),
        Layout::I32 | Layout::I64 | Layout::Entity | Layout::Number(_) | Layout::Snapshot => {
            json!(0)
        }
        Layout::Bool => json!(false),
        Layout::Text | Layout::SaveTicket => json!("replay"),
    }
}

fn command_event(program: &Program, tag: &str) -> Event {
    let layout = program
        .config
        .layouts
        .iter()
        .find_map(|(name, layout)| {
            let Layout::Sum(cases) = layout else {
                return None;
            };
            (name.ends_with("::Command")
                && cases.contains_key("Plant")
                && cases.contains_key("Save"))
            .then_some(name)
        })
        .unwrap();
    let Layout::Sum(cases) = &program.config.layouts[layout] else {
        panic!("Command 布局不是和类型");
    };
    let payload_layout = cases
        .get(tag)
        .unwrap_or_else(|| panic!("Command 缺少变体 {tag}"));
    let payload = sample_value(program, payload_layout);
    Event {
        layout: layout.into(),
        value: json!({ tag: payload }),
    }
}

#[test]
fn demo_hot_regions_replay_after_each_pass() {
    let loaded = compile_demo();
    let module = shape(&loaded.program);
    let mut differ = SessionDiffer::new(&loaded.program, &module).unwrap();
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let setup = loaded
        .program
        .regions
        .keys()
        .find(|name| name.ends_with("::new_game"))
        .unwrap();
    differ.root(setup, 0, false, meter()).unwrap().unwrap();
    differ.tested.record_entries();
    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    for frame in 0..12u64 {
        let inputs = match frame {
            5 => vec![command_event(&loaded.program, "Plant")],
            9 => vec![command_event(&loaded.program, "Save")],
            _ => vec![],
        };
        let segments = differ
            .step(&systems, inputs, meter())
            .unwrap_or_else(|err| panic!("重放采样第 {frame} 帧：{err}"))
            .unwrap_or_else(|fault| panic!("重放采样第 {frame} 帧故障：{fault:?}"));
        assert!(
            differ
                .views(&views, segments, meter())
                .unwrap()
                .iter()
                .all(|result| result.is_ok())
        );
    }
    let recording = differ.tested.take_recording().expect("没有记录器");
    let hot = recording.hot_regions(4);
    assert_eq!(hot.len(), 4, "热区域不足：{hot:?}");
    let entries = recording.select(&hot);
    check_passes(
        &loaded.program,
        &module,
        &[
            ("重编号基本块", rename_blocks),
            ("拆分返回", split_returns),
            ("提升局部", promote_locals),
            ("折叠常量", fold_constants),
        ],
        &entries,
    )
    .unwrap_or_else(|err| panic!("演示热区域重放：{err}"));
}

const CALLS: &str = r#"{"session":"replay_calls","entry":"main","layouts":{"i32":"I32","bool":"Bool","text":"Text","unit":{"Record":{}},"Snap":"Snapshot"},"resources":{"total":["i32",10]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"ext":{"Value":"i32"},"msg":{"Value":"text"},"snap":{"Value":"Snap"},"u":{"Value":"unit"},"ptr":{"Inout":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["a",5]
main:1 ! Charge {"node":"main","ordinal":1}
main:2 ! ExternCall ["ext","host.bump",["a"],false]
main:3 - Const ["msg","before"]
main:4 ! Builtin ["u","Print",["msg"],false]
main:5 ! Snapshot "snap"
main:6 - Resource ["ptr","total"]
main.call:0 ! Call ["r","worker",{"value":"a","ptr":"ptr"}]
main:7 - Return "r"
region worker {"signature":{"params":[["value",{"Value":"i32"}],["ptr",{"Inout":"i32"}]],"result":"i32"},"slots":{"cur":{"Value":"i32"},"next":{"Value":"i32"}},"owner":null,"lower":null}
worker:0 ! Read ["cur","ptr"]
worker:1 ! Add ["next","cur","value"]
worker:2 ! Write ["ptr","next"]
worker.pause:0 - Yield
worker:3 ! Read ["cur","ptr"]
worker:4 - Return "cur"
"#;

const FAULT: &str = r#"{"session":"replay_fault","entry":"faulty","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region faulty {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"ext":{"Value":"i32"},"z":{"Value":"i32"}},"owner":null,"lower":null}
faulty:0 - Const ["a",5]
faulty:1 ! ExternCall ["ext","host.bump",["a"],false]
faulty:2 - Const ["z",0]
faulty:3 ! Arithmetic32 ["a","Div","a","z"]
faulty:4 - Return "a"
"#;

fn bump(args: &[Value]) -> Result<Value, String> {
    Ok(json!(args[0].as_i64().unwrap() + 1))
}

#[test]
fn calls_and_resumptions_replay_from_real_states() {
    let program: Program = CALLS.parse().unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.register_extern("host.bump", bump);
    differ.tested.record_entries();
    differ.root("main", 0, false, meter()).unwrap().unwrap();
    differ.step(&[], vec![], meter()).unwrap().unwrap();
    let recording = differ.tested.take_recording().unwrap();
    assert!(
        recording
            .entries()
            .iter()
            .any(|entry| entry.kind() == EntryKind::Call)
    );
    assert!(
        recording
            .entries()
            .iter()
            .any(|entry| entry.kind() == EntryKind::Resume)
    );
    let hot = recording.hot_regions(4);
    let entries = recording.select(&hot);
    check_passes(
        &program,
        &module,
        &[
            ("重编号基本块", rename_blocks),
            ("拆分返回", split_returns),
            ("提升局部", promote_locals),
            ("折叠常量", fold_constants),
        ],
        &entries,
    )
    .unwrap();

    let err = check_passes(&program, &module, &[("改写常量", wrong_const)], &entries).unwrap_err();
    assert!(
        err.contains("结果不同") || err.contains("外部调用序列"),
        "{err}"
    );
    let err = check_passes(&program, &module, &[("删除计费", drop_charges)], &entries).unwrap_err();
    assert!(err.contains("余额"), "{err}");
}

#[test]
fn layer_entries_replay_from_real_states() {
    let program: Program = r#"{"session":"replay_layers","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"total":["i32",7]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"ptr":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["ptr","total"]
main.call:0 ! Call ["v","layer",{"ptr":"ptr"}]
main.out:0 - Return "v"
region layer {"signature":{"params":[["ptr",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":"mod","lower":"inner"}
layer.next:0 ! Next ["v",{"ptr":"ptr"}]
layer:1 - Return "v"
region inner {"signature":{"params":[["ptr",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inner:0 ! Read ["v","ptr"]
inner:1 - Return "v"
"#
    .parse()
    .unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.tested.record_entries();
    differ.root("main", 0, false, meter()).unwrap().unwrap();
    let recording = differ.tested.take_recording().unwrap();
    assert!(
        recording
            .entries()
            .iter()
            .any(|entry| entry.kind() == EntryKind::Layer)
    );
    let entries = recording.select(&recording.hot_regions(4));
    check_passes(
        &program,
        &module,
        &[
            ("重编号基本块", rename_blocks),
            ("拆分返回", split_returns),
            ("提升局部", promote_locals),
            ("折叠常量", fold_constants),
        ],
        &entries,
    )
    .unwrap();
}

#[test]
fn fault_replay_compares_callbacks_before_the_fault() {
    let program: Program = FAULT.parse().unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.register_extern("host.bump", bump);
    differ.tested.record_entries();
    let fault = differ
        .root("faulty", 0, false, meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::DivideZero);
    let recording = differ.tested.take_recording().unwrap();
    let entries = recording.select(&recording.hot_regions(1));
    let err = check_passes(
        &program,
        &module,
        &[("跳过外部调用", skip_extern)],
        &entries,
    )
    .unwrap_err();
    assert!(err.contains("外部调用序列"), "{err}");
}

#[test]
fn fault_replay_still_compares_meter_consumption() {
    let program: Program = r#"{"session":"replay_charged_fault","entry":"faulty","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region faulty {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"z":{"Value":"i32"}},"owner":null,"lower":null}
faulty:0 - Const ["a",5]
faulty:1 ! Charge {"node":"faulty","ordinal":1}
faulty:2 - Const ["z",0]
faulty:3 ! Arithmetic32 ["a","Div","a","z"]
faulty:4 - Return "a"
"#
    .parse()
    .unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.tested.record_entries();
    let fault = differ
        .root("faulty", 0, false, meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::DivideZero);
    let recording = differ.tested.take_recording().unwrap();
    let entries = recording.select(&recording.hot_regions(1));
    let err = check_passes(&program, &module, &[("删除计费", drop_charges)], &entries).unwrap_err();
    assert!(err.contains("余额"), "{err}");
}

const CHARGED_EXTERN: &str = r#"{"session":"replay_charged_extern","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":0,"fuel":100}
region main {"signature":{"params":[],"result":"i32"},"slots":{"ext":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! ExternCall ["ext","host.bump",[],true]
main:3 - Return "ext"
"#;

#[test]
fn failed_charge_does_not_record_an_external_call() {
    let program: Program = CHARGED_EXTERN.parse().unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.register_extern("host.bump", bump);
    differ.tested.record_entries();
    let fault = differ
        .root(
            "main",
            0,
            false,
            FrameMeter {
                budget: 0,
                fuel: 100,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::Abandoned);
    let recording = differ.tested.take_recording().unwrap();
    let entries = recording.select(&recording.hot_regions(1));
    check_passes(
        &program,
        &module,
        &[("只保留计费", charge_without_extern)],
        &entries,
    )
    .unwrap();
}

#[test]
fn replay_observes_success_and_suspension_results() {
    let program: Program = CALLS.parse().unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.register_extern("host.bump", bump);
    differ.tested.record_entries();
    differ.root("main", 0, false, meter()).unwrap().unwrap();
    assert_eq!(differ.reference.task_count(), 1);
    differ.step(&[], vec![], meter()).unwrap().unwrap();
    assert_eq!(differ.reference.task_count(), 0);
    let recording = differ.tested.take_recording().unwrap();
    assert!(
        recording
            .entries()
            .iter()
            .any(|entry| entry.kind() == EntryKind::Resume)
    );
    assert_eq!(recording.count("main"), 1);
    assert_eq!(recording.count("worker"), 2);
    assert_eq!(recording.entries()[0].kind(), EntryKind::Root);
    assert_eq!(recording.entries()[0].region(), "main");
    assert!(
        recording
            .entries()
            .iter()
            .all(|entry| !entry.point().to_string().is_empty())
    );
}

#[test]
fn view_execution_does_not_pollute_real_entry_recordings() {
    let program: Program = r#"{"session":"replay_views","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["v",1]
main:1 - Return "v"
region view {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
view:0 - Const ["v",2]
view:1 - Return "v"
"#
    .parse()
    .unwrap();
    let module = shape(&program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.tested.record_entries();
    differ.root("main", 0, false, meter()).unwrap().unwrap();
    differ.views(&["view".into()], 1, meter()).unwrap();
    let recording = differ.tested.take_recording().unwrap();
    assert_eq!(recording.count("main"), 1);
    assert_eq!(recording.count("view"), 0);
}
