use faux::core::{Artifact, Domain};
use faux_pipeline::{
    Script,
    link::{link, topo},
    load,
    resume::Saved,
};
use serde_json::json;

fn empty(pkg: &str, base: &str) -> Artifact {
    Artifact {
        format: 1,
        base: base.into(),
        pkg: pkg.into(),
        domain: Domain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
    }
}
#[test]
fn versions_need_ledger() {
    assert!(link(vec![empty("host", "1"), empty("mod", "0")], None).is_err());
    assert!(link(vec![empty("host", "1"), empty("host", "1")], None).is_err());
}

#[test]
fn projection_probe_keeps_the_original_place() {
    let source = faux::SourceFile {
        path: "probes.fx".into(),
        is_mod: false,
        text: r#"
module probes : sim
phase active
struct Item { n: i32 }
enum Choice { Value(i32), Empty }
resource out { items: Map<i32, Item>, answer: i32 }
fn unpack(choice: Choice) -> i32 {
    match choice { Choice.Value(3) => 9, Choice.Value(n) => n, _ => 0 }
}
system tick in active {
    world.out.items[1] = Item { n: 2 }
    if alias item = world.out.items[1]? { item.n = 3 }
    if alias missing = world.out.items[2]? { missing.n = 5 }
    let present = (world.out.items[1]? ?? Item { n: 7 }).n
    let absent = (world.out.items[2]? ?? Item { n: 8 }).n
    world.out.answer = unpack(Choice.Value(present)) * 100 + unpack(Choice.Value(absent))
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-probe-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(std::slice::from_ref(&source), &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("probes.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut reference = faux::run::Session::new(faux::build(&[source]).unwrap().code).unwrap();
    loaded.run(&script, |state| {
        assert!(reference.step(vec![]));
        let expected: serde_json::Value = serde_json::from_str(&reference.snapshot()).unwrap();
        assert_eq!(state["fault"], json!(null));
        assert_eq!(state["resources"], expected["resources"]);
        assert_eq!(state["resources"]["out"]["answer"], json!(908));
    }).unwrap();
}

#[test]
fn projection_probe_does_not_swallow_index_fault() {
    let source = faux::SourceFile {
        path: "probe_fault.fx".into(),
        is_mod: false,
        text: r#"
module probe_fault : sim
phase active
resource out { items: Map<i32, i32>, divisor: i32, answer: i32 }
system tick in active {
    if alias item = world.out.items[1 / world.out.divisor]? { item = 3 }
    else { world.out.answer = 5 }
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-probe-fault-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("probe_fault.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded.run(&script, |state| {
        assert_eq!(state["fault"]["kind"], json!("DivideZero"));
        assert_eq!(state["resources"]["out"]["answer"], json!(0));
    }).unwrap();
}
#[test]
fn stable_topology() {
    let graph = vec![
        ("outer".into(), vec!["inner".into()]),
        ("second".into(), vec![]),
        ("inner".into(), vec![]),
    ];
    assert_eq!(
        topo(&graph, &Default::default()).unwrap(),
        ["second", "inner", "outer"]
    );
    assert!(topo(&graph[..1], &Default::default()).is_err());
}

#[test]
fn deferred_cleanup_follows_scope_exits() {
    let source = faux::SourceFile {
        path: "cleanup.fx".into(),
        is_mod: false,
        text: r#"
module cleanup : sim
phase active
resource out { n: i32 }
fn digit(n: i32) { world.out.n = world.out.n * 10 + n }
fn work() -> i32 {
    defer { digit(8) }
    var index = 0
    loop {
        defer { digit(index) }
        index += 1
        if index == 1 { continue }
        break
    }
    defer { digit(4) }
    { defer { digit(3) } }
    return 5
}
task run() {
    defer { digit(7) }
    yield
    digit(work())
}
system tick in active { if world.out.n == 0 { start run(); digit(9) } }
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-cleanup-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(std::slice::from_ref(&source), &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("cleanup.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":3})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut reference = faux::run::Session::new(faux::build(&[source]).unwrap().code).unwrap();
    let mut values = vec![];
    loaded
        .run(&script, |state| {
            assert!(reference.step(vec![]));
            let expected: serde_json::Value = serde_json::from_str(&reference.snapshot()).unwrap();
            assert_eq!(state["fault"], json!(null));
            assert_eq!(state["resources"], expected["resources"]);
            values.push(state["resources"]["out"]["n"].clone());
        })
        .unwrap();
    assert_eq!(values, [json!(9), json!(91234857), json!(91234857)]);
}

#[test]
fn fault_does_not_run_deferred_cleanup() {
    let source = faux::SourceFile {
        path: "cleanup_fault.fx".into(),
        is_mod: false,
        text: r#"
module cleanup_fault : sim
phase active
resource out { n: i32, zero: i32 }
system tick in active {
    defer { world.out.n = 1 / world.out.zero }
    world.out.n = 2147483647
    world.out.n += 1
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-cleanup-fault-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("cleanup_fault.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"]["kind"], json!("Overflow"));
            assert_eq!(state["resources"]["out"]["n"], json!(0));
        })
        .unwrap();
}

#[test]
fn tuple_patterns_skip_failed_arms_before_binding() {
    let source = faux::SourceFile {
        path: "patterns.fx".into(),
        is_mod: false,
        text: r#"
module patterns : sim
phase active
resource out { n: i32 }
fn pick(x: (i32, (bool, i32))) -> i32 {
    match x { (0, (true, n)) => n, (0, (false, n)) => n + 1, _ => 9 }
}
system tick in active {
    world.out.n = pick((0, (true, 3))) * 100 + pick((0, (false, 5))) * 10 + pick((2, (true, 4)))
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-pattern-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("patterns.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"], json!(null));
            assert_eq!(state["resources"]["out"]["n"], json!(369));
        })
        .unwrap();
}
#[test]
fn integer_adjustments_apply_overflow_policy_once() {
    let sources = [
        faux::SourceFile {
            path: "adjust.fx".into(),
            is_mod: false,
            text: r#"
module adjust : sim
phase active
resource out { wrapped: Wrap<i8>, saturated: Sat<i8>, unsigned: u64 }
fn wrap_value(value: Wrap<i8>) -> Wrap<i8> { value }
fn saturate_value(value: Sat<i8>) -> Sat<i8> { value }
fn unsigned_value(value: u64) -> u64 { value }
system tick in active {
    world.out.wrapped = wrap_value(120)
    world.out.saturated = saturate_value(120)
    world.out.unsigned = unsigned_value(18446744073709551614)
}
"#
            .into(),
        },
        faux::SourceFile {
            path: "adjust_mod.fx".into(),
            is_mod: true,
            text: r#"
module adjust_mod : sim
use adjust.*
patch wrap_patch on wrap_value { add 10 }
patch saturate_patch on saturate_value { add 10
scale 2 }
patch unsigned_patch on unsigned_value { add 1 }
"#
            .into(),
        },
    ];
    let dir = std::env::temp_dir().join(format!("N10-adjust-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&sources, &dir).and_then(|()| {
        ["adjust", "adjust_mod"]
            .into_iter()
            .map(|module| {
                let text = std::fs::read_to_string(dir.join(format!("{module}.json"))).unwrap();
                faux::core::decode(&text)
            })
            .collect::<Result<Vec<_>, _>>()
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(emitted.unwrap(), &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"], json!(null));
            assert_eq!(
                state["resources"]["out"],
                json!({
                    "wrapped": -126, "saturated": 127, "unsigned": u64::MAX,
                })
            );
        })
        .unwrap();
}
#[test]
fn frame_and_resume_identity() {
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let mut frames = vec![];
    loaded
        .run(&script, |state| frames.push(state["frame"].clone()))
        .unwrap();
    assert_eq!(frames, vec![json!(1), json!(2)]);
    let task = loaded.program.start().unwrap().task;
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    assert_eq!(saved.restore(&loaded.program).unwrap(), task);
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    loaded.program.regions.get_mut("$idle").unwrap().steps[0].op =
        faux_exec::ir::Op::Int("zero".into(), 2);
    assert!(saved.restore(&loaded.program).is_err());
}

#[test]
fn registry_cursor_and_map_follow_registration_order() {
    let source = faux::SourceFile {
        path: "registry.fx".into(),
        is_mod: false,
        text: r#"
module registry_test : sim
stage content
phase active
struct Item { n: i32 }
registry Stock: Item
define Stock.z = Item { n: 1 }
define Stock.a = Item { n: 2 }
resource result { order: i32, amounts: Map<Id<Stock>, i32> }
system count in active {
    for (id, item) in Stock {
        world.result.order = world.result.order * 10 + item.n
        world.result.amounts[id] = (world.result.amounts[id]? ?? 0) + Stock[id].n
    }
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-registry-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("registry_test.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut states = vec![];
    loaded.run(&script, |state| states.push(state)).unwrap();
    assert_eq!(
        states[0]["resources"]["result"],
        json!({"order":12,"amounts":[["z",1],["a",2]]})
    );
    assert_eq!(
        states[1]["resources"]["result"],
        json!({"order":1212,"amounts":[["z",2],["a",4]]})
    );
}
