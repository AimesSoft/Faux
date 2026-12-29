use faux::emit_artifacts;
use faux_exec::{
    abi::Layout,
    ir::Program,
    model::Fault,
    reference::{Event, FrameMeter},
};
use faux_mid::{build, eval::SessionDiffer, ir::Module, verify};
use faux_pipeline::{Loaded, Script, load_modules};
use serde_json::{Map, Value, json};
#[path = "../../bench/stream/workload.rs"]
mod workload;

fn compile_demo(mods: &[&str], budget: u64, fuel: u64) -> Loaded {
    let sources = workload::sources(mods);
    let hosts = sources.len() - mods.len();
    let artifacts = emit_artifacts(&sources).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script =
        serde_json::from_value(json!({ "frames": 1, "budget": budget, "fuel": fuel })).unwrap();
    load_modules(artifacts, hosts, &script).unwrap_or_else(|err| panic!("装载失败：{err}"))
}

fn build_and_verify(name: &str, program: &Program) -> Module {
    let module = build::module(program).unwrap_or_else(|err| panic!("{name} 构形失败：{err}"));
    verify::verify(&module).unwrap_or_else(|errs| panic!("{name} 校验失败：{errs:#?}"));
    module
}

fn command_event(program: &Program, tag: &str, args: Vec<Value>) -> Event {
    let layout = "stream.commands::Command";
    let Layout::Sum(cases) = &program.config.layouts[layout] else {
        panic!("Command 布局不是和类型");
    };
    let payload_layout = cases
        .get(tag)
        .unwrap_or_else(|| panic!("Command 缺少变体 {tag}"));
    let payload = match &program.config.layouts[payload_layout] {
        Layout::Record(fields) if fields.is_empty() => json!({}),
        Layout::Record(fields) => {
            assert_eq!(
                args.len(),
                fields.len(),
                "Command.{tag} 参数个数与记录字段数不符，实际字段：{fields:?}"
            );
            let mut map = Map::new();
            for (field, value) in fields.keys().zip(args) {
                map.insert(field.clone(), value);
            }
            Value::Object(map)
        }
        _ => {
            assert_eq!(args.len(), 1, "Command.{tag} 需要单个负载值");
            args.into_iter().next().unwrap()
        }
    };
    Event {
        layout: layout.into(),
        value: json!({ tag: payload }),
    }
}

fn first_codec(program: &Program) -> String {
    let Layout::RegistryId(entries) = &program.config.layouts["Id<stream.data::Encodings>"]
    else {
        panic!("Encodings 布局不是注册表 ID");
    };
    entries[0].clone()
}

fn setup_differ<'a>(loaded: &'a Loaded, module: &'a Module, budget: u64, fuel: u64) -> SessionDiffer<'a> {
    let mut differ = SessionDiffer::new(&loaded.program, module).unwrap();
    differ
        .root(
            "stream.session::setup",
            0,
            false,
            FrameMeter { budget, fuel },
        )
        .unwrap()
        .unwrap();
    differ
}

#[test]
fn stream_base_and_inputs_match_exec() {
    let loaded = compile_demo(&[], 400_000, 40_000);
    let module = build_and_verify("stream_base", &loaded.program);
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let mut differ = setup_differ(&loaded, &module, 400_000, 40_000);

    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    let codec = first_codec(&loaded.program);
    let mut attached = None;
    for frame in 0..80u64 {
        let inputs = match frame {
            5 => vec![command_event(
                &loaded.program,
                "Attach",
                vec![json!(10), json!("raw")],
            )],
            15 => vec![command_event(
                &loaded.program,
                "Attach",
                vec![json!(12), json!("scaled")],
            )],
            20 => {
                let channels = differ
                    .reference
                    .world
                    .entity_candidates(&["stream.model::Channel".into()]);
                let id = channels[0].0;
                attached = Some(id);
                vec![command_event(
                    &loaded.program,
                    "Configure",
                    vec![json!(id), json!(codec)],
                )]
            }
            40 => vec![command_event(&loaded.program, "Save", vec![json!("slot-a")])],
            60 => vec![command_event(
                &loaded.program,
                "Remove",
                vec![json!(attached.expect("应当已经接入通道"))],
            )],
            _ => vec![],
        };
        let segs = differ
            .step(&systems, inputs, meter())
            .unwrap_or_else(|err| panic!("基础流第 {frame} 帧步进不一致：{err}"))
            .unwrap_or_else(|fault| panic!("基础流第 {frame} 帧故障：{fault:?}"));
        let view_res = differ
            .views(&views, segs, meter())
            .unwrap_or_else(|err| panic!("基础流第 {frame} 帧表现不一致：{err}"));
        assert!(view_res.iter().all(|res| res.is_ok()));
    }
    assert_eq!(differ.reference.frame, 80);
    assert!(!differ.reference.saves.is_empty());
    assert!(
        differ.reference.saves[0].snapshot.is_some(),
        "Save 命令应当生成完整世界快照"
    );

    // 基础包只消耗总预算。扩展燃料在下一组测试里核对。
    let fault = differ
        .step(
            &systems,
            vec![],
            FrameMeter {
                budget: 5,
                fuel: 40_000,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, Fault::Abandoned);
}

#[test]
fn stream_mods_and_views_match_exec() {
    let loaded = compile_demo(
        &[
            "derive",
            "source",
            "bias",
            "monitor",
            "redirect",
            "boost",
            "normalize",
        ],
        600_000,
        60_000,
    );
    let module = build_and_verify("stream_mods", &loaded.program);
    let meter = || FrameMeter {
        budget: 600_000,
        fuel: 60_000,
    };
    let mut differ = setup_differ(&loaded, &module, 600_000, 60_000);

    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    assert!(!views.is_empty(), "monitor 模组应当提供表现视图");

    let mut attached = None;
    for frame in 0..50u64 {
        let inputs = match frame {
            3 => vec![command_event(
                &loaded.program,
                "Attach",
                vec![json!(8), json!("scaled")],
            )],
            8 => vec![command_event(
                &loaded.program,
                "Attach",
                vec![json!(9), json!("raw")],
            )],
            20 => {
                let channels = differ
                    .reference
                    .world
                    .entity_candidates(&["stream.model::Channel".into()]);
                attached = Some(channels[0].0);
                vec![command_event(&loaded.program, "Save", vec![json!("slot-mod")])]
            }
            35 => vec![command_event(
                &loaded.program,
                "Remove",
                vec![json!(attached.expect("应当已经接入通道"))],
            )],
            _ => vec![],
        };
        let segs = differ
            .step(&systems, inputs, meter())
            .unwrap_or_else(|err| panic!("模组流第 {frame} 帧步进不一致：{err}"))
            .unwrap_or_else(|fault| panic!("模组流第 {frame} 帧故障：{fault:?}"));
        let view_res = differ
            .views(&views, segs, meter())
            .unwrap_or_else(|err| panic!("模组流第 {frame} 帧表现不一致：{err}"));
        assert!(view_res.iter().all(|res| res.is_ok()));
    }
    assert_eq!(differ.reference.frame, 50);
    assert!(!differ.reference.overlay.is_empty());
    assert!(!differ.reference.saves.is_empty());

    let before = differ.reference.world.resource_snapshot();
    let fault = differ.step(&systems, vec![], FrameMeter { budget: 600_000, fuel: 5 })
        .unwrap().unwrap_err();
    assert_eq!(fault.kind, Fault::FuelExhausted);
    assert_eq!(differ.reference.world.resource_snapshot(), before);

    // 表现视图预算耗尽时的会话级回滚一致性
    let view_errs = differ
        .views(
            &views,
            0,
            FrameMeter {
                budget: 5,
                fuel: 60_000,
            },
        )
        .unwrap();
    assert!(
        view_errs
            .iter()
            .any(|res| matches!(res, Err(fault) if fault.kind == Fault::Abandoned))
    );
}

#[test]
fn stream_ratio_mod_fault_and_rollback_match_exec() {
    let loaded = compile_demo(&["boost", "ratio"], 400_000, 40_000);
    let module = build_and_verify("stream_ratio", &loaded.program);
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let mut differ = setup_differ(&loaded, &module, 400_000, 40_000);

    // 移除所有通道，故障扩展在批次末触发除零。事务回滚也涵盖之前提交的系统段。
    let channels = differ.reference.world.entity_candidates(&["stream.model::Channel".into()]);
    let inputs = channels.iter().map(|(id, _)| command_event(
        &loaded.program, "Remove", vec![json!(id)],
    )).collect();
    let systems = loaded.systems().to_vec();
    let before = differ.reference.world.resource_snapshot();
    let fault = differ.step(&systems, inputs, meter()).unwrap().unwrap_err();
    assert_eq!(differ.reference.world.resource_snapshot(), before);
    assert_eq!(differ.reference.world.entity_candidates(&["stream.model::Channel".into()]), channels);
    assert_eq!(fault.kind, Fault::DivideZero);
}

/// 全速版的前提按"只并记录"取被内联者；在批处理程序（含模组）上与真正展开得到的记录逐函数相同。
#[test]
fn merged_full_records_match_real_inlining_on_the_demo() {
    use faux_mid::{facts::NoFacts, inline};
    use std::collections::BTreeSet;
    let loaded = compile_demo(&["normalize", "bias", "boost"], 1 << 20, 1 << 20);
    let (module, records) = build::module_with(&loaded.program, &NoFacts).unwrap();
    let merged = inline::full_records(&module, records.clone()).unwrap();
    let output = inline::run_with_records(&module, records, inline::Options::full()).unwrap();
    for (id, record) in &output.records {
        let summary = |record: &faux_mid::facts::Record| {
            (
                record.used().iter().cloned().collect::<BTreeSet<_>>(),
                record.sites().iter().cloned().collect::<BTreeSet<_>>(),
                record.identity_key().cloned(),
            )
        };
        assert_eq!(summary(record), summary(&merged[id]), "{id}");
    }
}
