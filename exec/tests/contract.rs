use faux_exec::{
    abi::Layout,
    ir::Program,
    model::{Fault, Place, Projection, Root, World},
    reference::{Operand, Status},
};
use serde_json::json;

macro_rules! golden {
    ($name:ident) => {
        #[test]
        fn $name() {
            let source = include_str!(concat!("../samples/", stringify!($name), ".exec"));
            let expected = include_str!(concat!("../samples/", stringify!($name), ".trace"));
            let program: Program = source.parse().unwrap();
            assert_eq!(program.to_string().parse::<Program>().unwrap(), program);
            assert_eq!(program.run().unwrap().0.join("\n"), expected.trim_end());
        }
    };
}
golden!(add);
golden!(default);
golden!(fields);
golden!(array);
golden!(map);
golden!(query);
golden!(reinsert);
golden!(whole);

const ADD: &str = include_str!("../samples/add.exec");
const ARRAY: &str = include_str!("../samples/array.exec");
const DEFAULT: &str = include_str!("../samples/default.exec");

#[test]
fn structured_charge_fault() {
    let program: Program = DEFAULT.parse().unwrap();
    let mut state = program.start().unwrap();
    let checkpoint = state.clone();
    let mut meter = faux_exec::reference::FrameMeter { budget: 0, fuel: 0 };
    let failure = state
        .advance_metered(&program, &mut vec![], &mut meter, 7)
        .unwrap()
        .unwrap_err();
    assert_eq!(failure.kind, Fault::Abandoned);
    assert_eq!((failure.frame, failure.segment), (0, 7));
    assert_eq!(failure.site.to_string(), "args.default:1");
    assert_eq!(state, checkpoint);
}

#[test]
fn adjustment_charges_use_the_shared_meter_and_their_own_site() {
    let text = r#"{"session":"adjust","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":2}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"out":{"Inout":"i32"}}}
main:0 - Int ["n",1]
main:1 - Resource ["out","out"]
main:2 ! Write ["out","n"]
mod-a:0 ! Charge {"node":"mod-a","ordinal":0}
mod-b:0 ! Charge {"node":"mod-b","ordinal":0}
main:3 - Return "n""#;
    let program: Program = text.parse().unwrap();
    assert_eq!(program.to_string().parse::<Program>().unwrap(), program);
    let mut state = program.start().unwrap();
    let checkpoint = state.clone();
    let mut meter = faux_exec::reference::FrameMeter { budget: 4, fuel: 3 };
    assert!(state.advance_metered(&program, &mut vec![], &mut meter, 6).unwrap().is_ok());
    assert_eq!((meter.budget, meter.fuel), (2, 1));
    let mut state = checkpoint.clone();
    let failure = state.advance_metered(&program, &mut vec![], &mut meter, 7).unwrap().unwrap_err();
    assert_eq!(failure.kind, Fault::FuelExhausted);
    assert_eq!((failure.frame, failure.segment), (0, 7));
    assert_eq!(failure.site.to_string(), "mod-b:0");
    assert_eq!(state, checkpoint);

    let mut meter = faux_exec::reference::FrameMeter { budget: 0, fuel: 0 };
    let failure = state.advance_metered(&program, &mut vec![], &mut meter, 8).unwrap().unwrap_err();
    assert_eq!(failure.kind, Fault::Abandoned);
    assert_eq!((failure.frame, failure.segment), (0, 8));
    assert_eq!(failure.site.to_string(), "mod-a:0");
    assert_eq!(state, checkpoint);

    let forged: Program = text.replace(r#""node":"mod-b""#, r#""node":"mod-a""#).parse().unwrap();
    assert!(forged.check().unwrap_err().contains("计费位点与操作位点不一致"));
}

#[test]
fn moving_a_whole_slot_invalidates_its_saved_place() {
    let program: Program = ADD.parse().unwrap();
    let mut world = World::new(&program.config);
    let place = world.local(7, "i32", &json!(9), &program.config);
    assert_eq!(world.take_local(8, &place), Err(Fault::InvalidLocation));
    assert_eq!(world.take_local(7, &place), Ok(json!(9)));
    assert_eq!(world.read(&place), Err(Fault::InvalidLocation));
}

#[test]
fn consuming_on_one_branch_invalidates_a_borrow_at_the_join() {
    let text = r#"{"session":"own","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"test":["bool",false]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"p":{"Inout":"i32"},"alias":{"ReadOnly":"i32"},"flag":{"Inout":"bool"},"test":{"Value":"bool"}}}
a:0 - Int ["value",9]
a:1 - Local ["p","value"]
a:2 - BorrowRead ["alias","p"]
a:3 - Resource ["flag","test"]
a:4 ! Read ["test","flag"]
a:5 - Branch ["test","move:0","join:0"]
move:0 ! TakeLocal ["value","p"]
join:0 ! Read ["value","alias"]
join:1 - Return "value""#;
    let program: Program = text.parse().unwrap();
    assert!(
        program
            .check()
            .unwrap_err()
            .contains("读取未初始化的槽 alias")
    );
    let valid: Program = text
        .replace(
            "join:0 ! Read [\"value\",\"alias\"]",
            "join:0 - Int [\"value\",7]",
        )
        .parse()
        .unwrap();
    assert_eq!(valid.run().unwrap().1, Status::Done(json!(7)));
}

#[test]
fn inline_next_guards_the_window_before_charging() {
    let program: Program = r#"{"session":"guard","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"n":["i32",1]},"components":{},"installed":[],"before_resume":null,"budget":0,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"first":{"Inout":"i32"},"second":{"Inout":"i32"},"v":{"Value":"i32"}}}
a:0 - Resource ["first","n"]
a:1 - Resource ["second","n"]
next:0 ! GuardInout [["first","second"],true]
a:2 - Int ["v",0]
a:3 - Return "v""#.parse().unwrap();
    let mut state = program.start().unwrap();
    let mut meter = faux_exec::reference::FrameMeter { budget: 0, fuel: 0 };
    let fault = state
        .advance_metered(&program, &mut vec![], &mut meter, 0)
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, Fault::OverlappingInout);
    assert_eq!(fault.site.to_string(), "next:0");
}

#[test]
fn numeric_modes_and_conversions_keep_their_width() {
    use faux_exec::number::{Number, NumericOp, Overflow};
    let checked = Number::integer(64, false, Overflow::Check);
    assert_eq!(
        checked.binary(NumericOp::Add, &json!(u64::MAX), &json!(1)),
        Err(Fault::Overflow)
    );
    assert_eq!(
        Number::integer(8, true, Overflow::Wrap).binary(NumericOp::Add, &json!(120), &json!(10)),
        Ok(json!(-126))
    );
    assert_eq!(
        Number::integer(8, true, Overflow::Saturate).binary(
            NumericOp::Add,
            &json!(120),
            &json!(10)
        ),
        Ok(json!(127))
    );
    let wide = Number::integer(32, true, Overflow::Check);
    assert_eq!(
        wide.convert(&json!(16777217), Number::F32),
        wide.convert(&json!(16777216), Number::F32)
    );
}

#[test]
fn output_from_an_earlier_segment_rolls_back() {
    use faux_exec::reference::{FrameMeter, Session};
    let program: Program = r#"{"session":"print","entry":"print","layouts":{"i32":"I32","bool":"Bool","text":"Text","unit":{"Record":{}}},"resources":{"line":["text","尚未提交"]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":4}
region print {"signature":{"params":[],"result":"unit"},"slots":{"p":{"Inout":"text"},"line":{"Value":"text"},"unit":{"Value":"unit"}}}
print:0 - Resource ["p","line"]
print:1 ! Read ["line","p"]
print:2 ! Builtin ["unit","Print",["line"],true]
print:5 - Return "unit"
region fail {"signature":{"params":[],"result":"i32"},"slots":{"zero":{"Value":"i32"},"result":{"Value":"i32"}}}
fail:0 - Int ["zero",0]
fail:1 ! Arithmetic32 ["result","Div","zero","zero"]
fail:2 - Return "result""#.parse().unwrap();
    let mut session = Session::new(&program).unwrap();
    let meter = || FrameMeter { budget: 4, fuel: 4 };
    let fault = session
        .step(&["print".into(), "fail".into()], vec![], meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(
        (fault.kind, fault.frame, fault.segment),
        (Fault::DivideZero, 0, 1)
    );
    assert!(session.output.is_empty());
    assert_eq!(session.frame, 0);
    session
        .step(&["print".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert_eq!(session.output, ["尚未提交"]);
}

#[test]
fn next_checks_the_replaced_window_before_charging() {
    let text = r#"{"session":"alias","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"a":["i32",1],"b":["i32",2]},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"i32"},"b":{"Inout":"i32"},"v":{"Value":"i32"}}}
m:0 - Resource ["a","a"]
m:1 - Resource ["b","b"]
m.call:0 ! Call ["v","old",{"first":"a","second":"b"}]
m:2 - Return "v"
region old {"signature":{"params":[["first",{"Inout":"i32"}],["second",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":"old","lower":"body"}
old.next:0 ! Next ["v",{"second":"first"}]
old:0 - Return "v"
region body {"signature":{"params":[["first",{"Inout":"i32"}],["second",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}}}
body:0 ! Read ["v","second"]
body:1 - Return "v""#;
    let (trace, status) = text.parse::<Program>().unwrap().run().unwrap();
    assert_eq!(status, Status::Failed(Fault::OverlappingInout));
    assert!(
        trace
            .iter()
            .any(|line| line.contains("old.next:0 Disjoint ! OverlappingInout"))
    );
    assert!(!trace.iter().any(|line| line.contains("old.next:1")));
}

#[test]
fn premise_causes_are_optional_in_serialized_form() {
    use faux_exec::abi::{Fact, Premise};
    let legacy: Premise = serde_json::from_value(json!({
        "key": {"Field": ["Item", "hp"]},
        "expected": "16"
    }))
    .unwrap();
    assert!(legacy.because.is_empty());
    assert_eq!(
        serde_json::to_value(legacy).unwrap(),
        json!({"key": {"Field": ["Item", "hp"]}, "expected": "16"})
    );
    let caused = Premise::with_causes(
        Fact::Field("Item".into(), "hp".into()),
        "16".into(),
        vec![Fact::Layout("Item".into())],
    );
    assert_eq!(
        serde_json::to_value(caused).unwrap(),
        json!({
            "key": {"Field": ["Item", "hp"]},
            "expected": "16",
            "because": [{"Layout": "Item"}]
        })
    );
}

#[test]
fn facts_and_metered_entries() {
    use faux_exec::abi::*;
    use std::collections::BTreeMap;
    let base = EntryKey {
        region: "read_hp".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    };
    let mut metered = base.clone();
    metered.meter = Meter::Inherited;
    let offset = Fact::Field("Item".into(), "hp".into());
    let requires = vec![Premise::new(offset.clone(), "16".into())];
    let version = Version {
        symbol: "native".into(),
        entry: base.clone(),
        requires,
        direct_edges: vec![(base.clone(), "native".into())],
    };
    let versions = Names::from([("native".into(), version)]);
    let plan = SessionPlan {
        session: "extended".into(),
        entries: vec![
            (base, Binding::Signed("native".into())),
            (metered, Binding::CheckedCode("metered".into())),
        ],
    };
    let mut facts = BTreeMap::from([
        (offset.clone(), "16".into()),
        (Fact::Layout("Item".into()), "larger".into()),
    ]);
    assert!(plan.check(&facts, &versions).is_ok());
    facts.insert(offset, "24".into());
    assert!(plan.check(&facts, &versions).is_err());
}
#[test]
fn backend_changes_distinguish_missing_targets_and_abi_plans() {
    use faux_exec::abi::*;
    let entry = EntryKey {
        region: "tick".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    };
    let mut plan = SessionPlan {
        session: "game".into(),
        entries: vec![(entry.clone(), Binding::Bridge("tick_bridge".into()))],
    };
    let mut shapes = Names::from([(
        "Item".into(),
        AbiShape {
            merged_layout: "Item".into(),
            target_layout: "base".into(),
            size_bytes: 8,
            alignment_bytes: 8,
            fields: Names::new(),
            copy_plan: "copy".into(),
            drop_plan: "drop".into(),
            compare_plan: "compare".into(),
            hash_plan: "hash".into(),
            save_plan: "save".into(),
        },
    )]);
    let handlers = Names::from([("print".into(), "null".into())]);
    let previous = BackendFacts::freeze(&shapes, &handlers, &plan).unwrap();
    assert!(previous.changes_from(&previous, "mod").is_empty());
    shapes.get_mut("Item").unwrap().save_plan = "save_extended".into();
    plan.entries[0].1 = Binding::CheckedCode("tick".into());
    let current = BackendFacts::freeze(&shapes, &Names::new(), &plan).unwrap();
    let delta = current.changes_from(&previous, "mod");
    assert_eq!(delta.len(), 3);
    assert!(
        delta
            .iter()
            .any(|change| change.key == Fact::Direct(entry.clone()) && change.after == "null")
    );
    assert!(
        delta
            .iter()
            .any(|change| change.key == Fact::Handler("print".into())
                && change.before != change.after)
    );
    assert!(
        delta
            .iter()
            .any(|change| change.key == Fact::Abi("Item".into()))
    );
}

#[test]
fn rejected_graphs() {
    for (source, old, new) in [
        (ADD, "sum.a:0 !", "sum.a:0 -"),
        (ADD, "a:1 - Return", "sum.a:1 - Return"),
        (ARRAY, "! Back", "- Jump"),
        (ARRAY, "end:0\"]", "outside:0\"]"),
        (ARRAY, "[\"sum\",0]", "[\"i\",0]"),
        (ARRAY, "[\"e\",\"p\",\"i\"]", "[\"e\",\"p\",\"more\"]"),
        (DEFAULT, "{\"x\":\"v\"}", "{\"z\":\"v\"}"),
        (
            ADD,
            "\"before_resume\":\"replace\"",
            "\"before_resume\":\"main\"",
        ),
    ] {
        let text = source.replace(old, new);
        assert_ne!(text, source);
        assert!(
            text.parse::<Program>().unwrap().check().is_err(),
            "{old} → {new}"
        );
    }
}

#[test]
fn retry_keeps_the_committed_task() {
    let program: Program = ADD.parse().unwrap();
    let mut state = program.start().unwrap();
    assert_eq!(
        state.advance(&program, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let checkpoint = state.clone();
    let mut attempts = vec![];
    for _ in 0..2 {
        let mut trace = vec![];
        assert_eq!(
            state.advance(&program, &mut trace).unwrap(),
            Status::Failed(Fault::InvalidLocation)
        );
        assert_eq!(state, checkpoint);
        attempts.push(trace);
    }
    assert_eq!(attempts[0], attempts[1]);
    assert_eq!(
        state.task.segments[0].slots["left"],
        Operand::Data(json!(5))
    );
}
#[test]
fn living_component_completes_addition() {
    let mut program: Program = ADD.parse().unwrap();
    program.config.before_resume = None;
    assert_eq!(program.run().unwrap().1, Status::Done(json!(12)));
}
#[test]
fn budget_precedence() {
    for (budget, fuel, expected) in [
        (3, 1, Status::Done(json!(6))),
        (3, 0, Status::Failed(Fault::FuelExhausted)),
        (2, 0, Status::Failed(Fault::Abandoned)),
    ] {
        let mut program: Program = DEFAULT.parse().unwrap();
        program.config.budget = budget;
        program.config.fuel = fuel;
        assert_eq!(program.run().unwrap().1, expected);
    }
}
fn root(key: &str) -> Place {
    Place {
        root: Root::Resource(key.into()),
        path: vec![],
    }
}
#[test]
fn prefix_and_stale_overlap() {
    let program: Program = ARRAY.parse().unwrap();
    let cfg = &program.config;
    let mut world = World::new(cfg);
    let array = root("items");
    let first = world.project(array.clone(), Projection::Index(0)).unwrap();
    let second = world.project(array.clone(), Projection::Index(1)).unwrap();
    world
        .resize(&array, 1, Some(("i32", &json!(9))), cfg)
        .unwrap();
    assert_eq!(world.read(&first), Ok(json!(2)));
    assert_eq!(world.read(&second), Err(Fault::InvalidLocation));
    world.resize(&array, 1, None, cfg).unwrap();
    let replacement = world.project(array.clone(), Projection::Index(1)).unwrap();
    assert!(second.overlaps(&second) && array.overlaps(&second));
    assert!(!replacement.overlaps(&second));
    assert_eq!(world.read(&second), Err(Fault::InvalidLocation));
    world.reorder(&array, false).unwrap();
    assert_eq!(world.read(&first), Err(Fault::InvalidLocation));
}
#[test]
fn sum_continuity() {
    let mut cfg = ARRAY.parse::<Program>().unwrap().config;
    cfg.layouts.insert(
        "Choice".into(),
        Layout::Sum(
            [
                ("left".into(), "i32".into()),
                ("right".into(), "i32".into()),
            ]
            .into(),
        ),
    );
    cfg.resources
        .insert("choice".into(), ("Choice".into(), json!({"left":2})));
    let mut world = World::new(&cfg);
    let choice = root("choice");
    let child = world
        .project(choice.clone(), Projection::Case("left".into()))
        .unwrap();
    world
        .write(&choice, "Choice", &json!({"left":4}), &cfg)
        .unwrap();
    assert_eq!(world.read(&child), Ok(json!(4)));
    for value in [json!({"right":4}), json!({"left":4})] {
        world.write(&choice, "Choice", &value, &cfg).unwrap();
    }
    assert_eq!(world.read(&child), Err(Fault::InvalidLocation));
}

#[test]
fn extern_call_check_and_text_round_trip() {
    let text = r#"{"session":"ext","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":10,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"sum":{"Value":"i32"},"u":{"Value":"unit"}}}
main:0 - Int ["a",4]
main:1 - Int ["b",9]
main:2 ! ExternCall ["sum","host.math::add_pair",["a","b"],true]
main:5 ! ExternCall ["u","host.gfx::notify",["sum"],false]
main:6 - Return "sum""#;
    let program: Program = text.parse().unwrap();
    faux_exec::check::check(&program).unwrap();
    assert_eq!(program.to_string().parse::<Program>().unwrap(), program);

    // 空函数名应当被静态校验拒绝
    let empty_name: Program = text.replace("host.math::add_pair", "").parse().unwrap();
    assert!(empty_name.check().unwrap_err().contains("外部函数名不能为空"));

    // 未初始化实参应当被静态校验拒绝
    let uninit: Program = text
        .replace(r#"["a","b"]"#, r#"["a","sum"]"#)
        .parse()
        .unwrap();
    assert!(uninit.check().unwrap_err().contains("读取未初始化的槽 sum"));
}

#[test]
fn extern_call_sync_callback_and_unit_host_requests() {
    use faux_exec::reference::{FrameMeter, HostRequest, Session};
    use std::sync::Arc;

    let text = r#"{"session":"ext-run","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"sum":{"Value":"i32"},"u":{"Value":"unit"},"out":{"Inout":"i32"}}}
main:0 - Int ["a",10]
main:1 - Int ["b",32]
main:2 ! ExternCall ["sum","host.math::add_pair",["a","b"],true]
main:5 - Resource ["out","out"]
main:6 ! Write ["out","sum"]
main:7 ! ExternCall ["u","host.gfx::draw_thing",["sum","b"],true]
main:10 - Return "u""#;
    let program: Program = text.parse().unwrap();
    faux_exec::check::check(&program).unwrap();

    // 未注册有返回值的外部函数时返回 HostError 故障
    let mut missing = Session::new(&program).unwrap();
    let err = missing
        .root("main", 0, true, FrameMeter { budget: 20, fuel: 20 })
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, Fault::HostError);

    // 注册同步回调函数指针，执行成功并收集 unit 外部调用为 HostRequest
    let mut session = Session::new(&program).unwrap();
    session.register_extern("host.math::add_pair", |args| {
        let a = args[0].as_i64().ok_or("a")?;
        let b = args[1].as_i64().ok_or("b")?;
        Ok(json!(a + b))
    });
    session
        .root("main", 0, true, FrameMeter { budget: 20, fuel: 20 })
        .unwrap()
        .unwrap();
    assert_eq!(
        session
            .world
            .read(&Place {
                root: Root::Resource("out".into()),
                path: vec![]
            })
            .unwrap(),
        json!(42)
    );
    assert_eq!(
        session.host_requests,
        vec![HostRequest {
            call: "host.gfx::draw_thing".into(),
            args: vec![json!(42), json!(32)],
            params: ["i32".into(), "i32".into()].into(),
            result: "unit".into(),
        }]
    );
    assert_eq!(
        session.overlay,
        vec![json!({"call": "host.gfx::draw_thing", "args": [42, 32]})]
    );

    // 同步回调返回错误或错误布局均转为 HostError
    let mut failing = Session::new(&program).unwrap();
    failing.register_extern("host.math::add_pair", |_| Err("boom".into()));
    let err = failing
        .root("main", 0, false, FrameMeter { budget: 20, fuel: 20 })
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, Fault::HostError);

    let mut bad_layout = Session::new(&program).unwrap();
    bad_layout.register_extern("host.math::add_pair", |_| Ok(json!("not-an-i32")));
    let err = bad_layout
        .root("main", 0, false, FrameMeter { budget: 20, fuel: 20 })
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, Fault::HostError);

    // 通用动态 handler 也能拦截并处理外部函数
    let mut dynamic = Session::new(&program).unwrap();
    dynamic.set_extern_handler(Some(Arc::new(|name, args| {
        if name == "host.math::add_pair" {
            let a = args[0].as_i64().unwrap();
            let b = args[1].as_i64().unwrap();
            Some(Ok(json!(a * b)))
        } else {
            None
        }
    })));
    dynamic
        .root("main", 0, true, FrameMeter { budget: 20, fuel: 20 })
        .unwrap()
        .unwrap();
    assert_eq!(
        dynamic.take_host_requests(),
        vec![HostRequest {
            call: "host.gfx::draw_thing".into(),
            args: vec![json!(320), json!(32)],
            params: ["i32".into(), "i32".into()].into(),
            result: "unit".into(),
        }]
    );
}

#[test]
fn map_length_builtin_and_program_serde_round_trip() {
    use faux_exec::reference::{FrameMeter, Session};
    let text = r#"{"session":"s","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"id":{"RegistryId":["apple","pear"]},"m":{"Map":"i32"},"rm":{"RegistryMap":["id","unit"]}},"resources":{"m":["m",{"1":10,"2":20,"5":50}],"rm":["rm",{"apple":{},"pear":{}}],"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":100,"fuel":100}
region main {"signature":{"params":[],"result":"unit"},"slots":{"mp":{"Inout":"m"},"rmp":{"Inout":"rm"},"op":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"sum":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
n:0 - Resource ["mp","m"]
n:1 ! Builtin ["a","MapLength",["mp"],false]
n:2 - Resource ["rmp","rm"]
n:3 ! Builtin ["b","MapLength",["rmp"],false]
n:4 ! Add ["sum","a","b"]
n:5 - Resource ["op","out"]
n:6 ! Write ["op","sum"]
n:7 - PackRecord ["u",{}]
n:8 - Return "u""#;
    let program: Program = text.parse().unwrap();
    program.check().unwrap();

    // 验证 Program 的 serde 往返序列化完全保真
    let encoded = serde_json::to_string(&program).unwrap();
    let decoded: Program = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, program);
    decoded.check().unwrap();

    let mut session = Session::new(&decoded).unwrap();
    session
        .root("main", 0, false, FrameMeter { budget: 100, fuel: 100 })
        .unwrap()
        .unwrap();
    assert_eq!(
        session
            .world
            .read(&Place {
                root: Root::Resource("out".into()),
                path: vec![]
            })
            .unwrap(),
        json!(5)
    );
}

/// `Snapshot` 读整个世界、每次给新句柄；`WriteSave` 按句柄取当时捕获的内容。
///
/// 下列行为与快速 VM 的 `Driver::capture_snapshot` 和 `Effect::Save` 一致。
/// - 快照夹在世界写和 `schedule` 之间时，留下的是写之后、`schedule` 之前的世界，定时器未出箱；
/// - 快照在 `schedule` 之后时，未到期定时动作进快照；
/// - 同帧两次捕获的句柄用 `Equal` 比较为假；
/// - 帧提交后旧句柄取不到内容（`snapshot` 为 `None`）。
#[test]
fn snapshot_reads_the_world_and_each_capture_yields_a_new_handle() {
    use faux_exec::reference::{FrameMeter, Session};
    let text = r#"{"session":"snap","entry":"main","layouts":{"i32":"I32","bool":"Bool","text":"Text","unit":{"Record":{}},"std.shell::SaveTicket":"SaveTicket","std.shell::WorldSnapshot":"Snapshot","State":{"Record":{"score":"i32"}}},"resources":{"state":["State",{"score":0}],"slot_a":["text","slot_a"]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":32}
region main {"signature":{"params":[],"result":"bool"},"slots":{"st":{"Inout":"State"},"sf":{"Inout":"i32"},"ten":{"Value":"i32"},"ninety9":{"Value":"i32"},"delta":{"Value":"i32"},"delay":{"Value":"i32"},"first":{"Value":"std.shell::WorldSnapshot"},"second":{"Value":"std.shell::WorldSnapshot"},"same":{"Value":"bool"},"different":{"Value":"bool"},"slot_r":{"Inout":"text"},"slot":{"Value":"text"},"ticket":{"Value":"std.shell::SaveTicket"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["st","state"]
m:1 ! Field ["sf","st","score"]
m:2 - Int ["ten",10]
m:3 ! Write ["sf","ten"]
m:4 ! Snapshot "first"
m:5 - Int ["delta",5]
m:6 - Int ["delay",2]
m:7 ! Schedule ["timer",{"delta":"delta"},"delay"]
m:8 - Int ["ninety9",99]
m:9 ! Write ["sf","ninety9"]
m:10 - Resource ["slot_r","slot_a"]
m:11 ! Read ["slot","slot_r"]
m:12 ! Builtin ["ticket","IssueTicket",["slot"],false]
m:13 ! Builtin ["u","WriteSave",["ticket","slot","first"],false]
m:14 ! Snapshot "second"
m:15 - Equal ["same","first","first",false]
m:16 - Equal ["different","first","second",false]
m:17 - Return "different"
region timer {"signature":{"params":[["delta",{"Value":"i32"}]],"result":"i32"},"slots":{"st":{"Inout":"State"},"sf":{"Inout":"i32"},"cur":{"Value":"i32"},"next":{"Value":"i32"}},"owner":null,"lower":null}
t:0 - Resource ["st","state"]
t:1 ! Field ["sf","st","score"]
t:2 ! Read ["cur","sf"]
t:3 ! Add ["next","cur","delta"]
t:4 ! Write ["sf","next"]
t:5 - Return "next""#;
    let program: Program = text.parse().unwrap();
    program.check().unwrap();

    // `Snapshot` 现在可失败：`can_fail` 为真，`!` 出口是检查器要求的写法。
    assert!(program.regions["main"].steps[4].failure);
    assert!(program.regions["main"].steps[4].op.can_fail());

    let mut session = Session::new(&program).unwrap();
    session
        .root("main", 0, false, FrameMeter { budget: 64, fuel: 32 })
        .unwrap()
        .unwrap();
    assert_eq!(session.log.last().unwrap(), "第 0 帧：已存档到「slot_a」");

    // 世界本身是帧末值 99，但存下的快照是拍摄时的 10。
    let score = session
        .world
        .read(&Place {
            root: Root::Resource("state".into()),
            path: vec![],
        })
        .unwrap();
    assert_eq!(score["score"], json!(99));

    // 快照夹在世界写和 `schedule` 之间：存下的是 10，定时器还没出箱。
    let save = &session.saves[0];
    assert_eq!(save.issued, "slot_a");
    assert_eq!(save.slot, "slot_a");
    let snapshot = save.snapshot.as_ref().expect("同帧句柄应解析得到内容");
    assert_eq!(snapshot.world.frame, 0);
    assert_eq!(snapshot.world.resources["state"]["score"], json!(10));
    assert!(snapshot.timers.is_empty());
    assert!(snapshot.world.entities.is_empty());

    // 每次捕获得到新句柄：`Equal(first, second)`（negate=false）为假，`Equal(first, first)` 为真。
    // 区域返回 `different`，所以 `Done(false)` 正是「两次捕获不相等」。
    let (trace, status) = program.run().unwrap();
    assert_eq!(status, Status::Done(json!(false)));
    assert!(trace.iter().any(|line| line.ends_with("Snapshot 0")));
    assert!(trace.iter().any(|line| line.ends_with("Snapshot 1")));
    assert!(trace.iter().any(|line| line.ends_with("Equal true")));
}

/// 快照句柄只在一帧内有效：帧提交后旧句柄解析不到内容。
#[test]
fn snapshot_handles_expire_when_the_frame_commits() {
    use faux_exec::reference::{FrameMeter, Session};
    let text = r#"{"session":"snap2","entry":"main","layouts":{"i32":"I32","bool":"Bool","text":"Text","unit":{"Record":{}},"std.shell::SaveTicket":"SaveTicket","std.shell::WorldSnapshot":"Snapshot"},"resources":{"slot_a":["text","slot_a"]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":32}
region main {"signature":{"params":[],"result":"unit"},"slots":{"snap":{"Value":"std.shell::WorldSnapshot"},"slot_r":{"Inout":"text"},"slot":{"Value":"text"},"ticket":{"Value":"std.shell::SaveTicket"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 ! Snapshot "snap"
m:1 - Resource ["slot_r","slot_a"]
m:2 ! Read ["slot","slot_r"]
m:3 ! Builtin ["ticket","IssueTicket",["slot"],false]
m:4 ! Builtin ["u","WriteSave",["ticket","slot","snap"],false]
m:5 - Return "u""#;
    let program: Program = text.parse().unwrap();
    let mut session = Session::new(&program).unwrap();
    session
        .root("main", 0, false, FrameMeter { budget: 64, fuel: 32 })
        .unwrap()
        .unwrap();
    // 根入口提交时清表；根入口里排下的存档已带好内容。
    assert_eq!(session.snapshot_count(), 0);
    assert!(session.saves[0].snapshot.is_some());
    assert_eq!(session.saves[0].snapshot.as_ref().unwrap().world.frame, 0);
}
