use faux::{SourceFile, emit_artifacts};
use faux_exec::{
    abi::Layout,
    ir::Program,
    model::{Fault, Place, Projection, Root},
    reference::{Event, FrameMeter},
};
use faux_mid::{build, eval::SessionDiffer, ir::Module, verify};
use faux_pipeline::{Loaded, Script, load_modules};
use serde_json::{Map, Value, json};
use std::{fs, path::PathBuf};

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

fn compile_demo(mods: &[&str], budget: u64, fuel: u64) -> Loaded {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let mut sources = vec![
        SourceFile {
            path: "core.fx".into(),
            text: fs::read_to_string(root.join("std/core.fx")).unwrap(),
            is_mod: false,
        },
        SourceFile {
            path: "shell.fx".into(),
            text: fs::read_to_string(root.join("std/shell.fx")).unwrap(),
            is_mod: false,
        },
        SourceFile {
            path: "tide.fx".into(),
            text: fs::read_to_string(root.join("std/tide.fx")).unwrap(),
            is_mod: false,
        },
    ];
    let game = read_sorted_fx(&root.join("demo/src/game"), false);
    let hosts = game.len();
    sources.extend(game);
    for name in mods {
        let path = root.join(format!("demo/src/mods/{name}.fx"));
        sources.push(SourceFile {
            path: format!("{name}.fx"),
            text: fs::read_to_string(&path).unwrap(),
            is_mod: true,
        });
    }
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
    let layout = "tidegarden.commands::Command";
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

fn first_nutrient(program: &Program) -> String {
    let Layout::RegistryId(entries) = &program.config.layouts["Id<tidegarden.data::Nutrients>"]
    else {
        panic!("Nutrients 布局不是注册表 ID");
    };
    entries[0].clone()
}

fn setup_differ<'a>(loaded: &'a Loaded, module: &'a Module, budget: u64, fuel: u64) -> SessionDiffer<'a> {
    let mut differ = SessionDiffer::new(&loaded.program, module).unwrap();
    differ
        .root(
            "tidegarden.setup::new_game",
            0,
            false,
            FrameMeter { budget, fuel },
        )
        .unwrap()
        .unwrap();
    differ
}

#[test]
fn tidegarden_base_and_inputs_match_exec() {
    let loaded = compile_demo(&[], 400_000, 40_000);
    let module = build_and_verify("tidegarden_base", &loaded.program);
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let mut differ = setup_differ(&loaded, &module, 400_000, 40_000);

    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    let nutrient = first_nutrient(&loaded.program);
    let mut planted = None;
    for frame in 0..80u64 {
        let inputs = match frame {
            5 => vec![command_event(
                &loaded.program,
                "Plant",
                vec![json!("filter"), json!({ "x": 10, "y": 10 })],
            )],
            15 => vec![command_event(
                &loaded.program,
                "Plant",
                vec![json!("refinery"), json!({ "x": 12, "y": 12 })],
            )],
            20 => {
                let reefs = differ
                    .reference
                    .world
                    .entity_candidates(&["tidegarden.model::Reef".into()]);
                let id = reefs[0].0;
                planted = Some(id);
                vec![command_event(
                    &loaded.program,
                    "SetFilter",
                    vec![json!(id), json!(nutrient)],
                )]
            }
            40 => vec![command_event(&loaded.program, "Save", vec![json!("slot-a")])],
            60 => vec![command_event(
                &loaded.program,
                "Remove",
                vec![json!(planted.expect("应当已经种下礁体"))],
            )],
            _ => vec![],
        };
        let segs = differ
            .step(&systems, inputs, meter())
            .unwrap_or_else(|err| panic!("基础局第 {frame} 帧步进不一致：{err}"))
            .unwrap_or_else(|fault| panic!("基础局第 {frame} 帧故障：{fault:?}"));
        let view_res = differ
            .views(&views, segs, meter())
            .unwrap_or_else(|err| panic!("基础局第 {frame} 帧表现不一致：{err}"));
        assert!(view_res.iter().all(|res| res.is_ok()));
    }
    assert_eq!(differ.reference.frame, 80);
    assert!(!differ.reference.saves.is_empty());
    assert!(
        differ.reference.saves[0].snapshot.is_some(),
        "Save 命令应当生成完整世界快照"
    );

    // 燃料不足时的会话级回滚一致性
    let fault = differ
        .step(
            &systems,
            vec![],
            FrameMeter {
                budget: 400_000,
                fuel: 5,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, Fault::FuelExhausted);
}

#[test]
fn tidegarden_mods_and_views_match_exec() {
    let loaded = compile_demo(
        &[
            "concentrate",
            "deepcurrent",
            "ebbtide",
            "flowmap",
            "overreach",
            "stormage",
            "symbiosis",
        ],
        600_000,
        60_000,
    );
    let module = build_and_verify("tidegarden_mods", &loaded.program);
    let meter = || FrameMeter {
        budget: 600_000,
        fuel: 60_000,
    };
    let mut differ = setup_differ(&loaded, &module, 600_000, 60_000);

    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    assert!(!views.is_empty(), "flowmap 模组应当提供表现视图");

    let mut planted = None;
    for frame in 0..50u64 {
        let inputs = match frame {
            3 => vec![command_event(
                &loaded.program,
                "Plant",
                vec![json!("filter"), json!({ "x": 8, "y": 8 })],
            )],
            8 => vec![command_event(
                &loaded.program,
                "Plant",
                vec![json!("shelter"), json!({ "x": 9, "y": 8 })],
            )],
            20 => {
                let reefs = differ
                    .reference
                    .world
                    .entity_candidates(&["tidegarden.model::Reef".into()]);
                planted = Some(reefs[0].0);
                vec![command_event(&loaded.program, "Save", vec![json!("slot-mod")])]
            }
            35 => vec![command_event(
                &loaded.program,
                "Remove",
                vec![json!(planted.expect("应当已经种下礁体"))],
            )],
            _ => vec![],
        };
        let segs = differ
            .step(&systems, inputs, meter())
            .unwrap_or_else(|err| panic!("模组局第 {frame} 帧步进不一致：{err}"))
            .unwrap_or_else(|fault| panic!("模组局第 {frame} 帧故障：{fault:?}"));
        let view_res = differ
            .views(&views, segs, meter())
            .unwrap_or_else(|err| panic!("模组局第 {frame} 帧表现不一致：{err}"));
        assert!(view_res.iter().all(|res| res.is_ok()));
    }
    assert_eq!(differ.reference.frame, 50);
    assert!(!differ.reference.overlay.is_empty());
    assert!(!differ.reference.saves.is_empty());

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
fn tidegarden_buggy_mod_fault_and_rollback_match_exec() {
    let loaded = compile_demo(&["stormage", "buggy"], 400_000, 40_000);
    let module = build_and_verify("tidegarden_buggy", &loaded.program);
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let mut differ = setup_differ(&loaded, &module, 400_000, 40_000);

    // 触发暴潮使射线全部进入 Flee，在 buggy.fx 的统计除零点处触发并比对回滚。
    for (field, value) in [("level", 1), ("remaining", 10)] {
        let root = Place {
            root: Root::Resource("tidegarden.model::storm".into()),
            path: vec![],
        };
        let ref_place = differ
            .reference
            .world
            .project(root.clone(), Projection::Field(field.into()))
            .unwrap();
        differ
            .reference
            .world
            .write(&ref_place, "i32", &json!(value), &loaded.program.config)
            .unwrap();
        let test_place = differ
            .tested
            .world
            .project(root, Projection::Field(field.into()))
            .unwrap();
        differ
            .tested
            .world
            .write(&test_place, "i32", &json!(value), &loaded.program.config)
            .unwrap();
    }

    let systems = loaded.systems().to_vec();
    let mut hit = None;
    for frame in 0..20u64 {
        match differ
            .step(&systems, vec![], meter())
            .unwrap_or_else(|err| panic!("缺陷模组第 {frame} 帧差分失败：{err}"))
        {
            Ok(segs) => {
                differ
                    .views(&loaded.views().to_vec(), segs, meter())
                    .unwrap_or_else(|err| panic!("缺陷模组第 {frame} 帧表现不一致：{err}"));
            }
            Err(fault) => {
                hit = Some(fault);
                break;
            }
        }
    }
    let fault = hit.expect("暴潮期应当触发 buggy 模组的除零故障");
    assert_eq!(fault.kind, Fault::DivideZero);
}

/// 全速版的前提按"只并记录"取被内联者；在示范游戏（含模组）上与真正展开得到的记录逐函数相同。
#[test]
fn merged_full_records_match_real_inlining_on_the_demo() {
    use faux_mid::{facts::NoFacts, inline};
    use std::collections::BTreeSet;
    let loaded = compile_demo(&["symbiosis", "ebbtide", "stormage"], 1 << 20, 1 << 20);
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
