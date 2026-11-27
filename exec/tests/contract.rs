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
golden!(query);
golden!(reinsert);
golden!(whole);

const ADD: &str = include_str!("../samples/add.exec");
const ARRAY: &str = include_str!("../samples/array.exec");
const DEFAULT: &str = include_str!("../samples/default.exec");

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
    let requires = vec![Premise {
        key: offset.clone(),
        expected: "16".into(),
    }];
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
