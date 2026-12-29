use faux_exec::{
    abi::Ty,
    ir::{Op, Program, Step},
};
use serde_json::json;

fn program() -> Program {
    r#"{"session":"snap","entry":"main","layouts":{"i32":"I32","bool":"Bool","handle":"Snapshot","box":{"Record":{"s":"handle"}},"items":{"Array":"box"},"maybe":{"Sum":{"empty":"i32","some":"items","nested":"list"}},"list":{"Array":"maybe"},"table":{"Map":["i32","list"]},"pair":{"FixedArray":["table",2]}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"s":{"Value":"handle"},"r":{"Value":"handle"},"n":{"Value":"i32"}}}
main:0 - Int ["n",2]
main:1 ! Snapshot "s"
main:2 - Return "n"
region take {"signature":{"params":[["p",{"Value":"handle"}]],"result":"i32"},"slots":{"k":{"Value":"i32"}}}
take:0 - Int ["k",1]
take:1 - Return "k"
region pick {"signature":{"params":[["p",{"Value":"handle"}]],"result":"handle"},"slots":{}}
pick:0 - Return "p""#.parse().unwrap()
}

fn insert(p: &mut Program, id: &str, index: usize, op: Op) {
    let region = p.regions.get_mut(id).unwrap();
    let site = format!("add_{id}_{}:0", region.steps.len())
        .parse()
        .unwrap();
    region.steps.insert(
        index,
        Step {
            site,
            failure: op.can_fail(),
            op,
        },
    );
}

fn reject(p: Program, want: &str) {
    let msg = p.check().expect_err("快照句柄逃逸");
    assert!(msg.contains("快照") && msg.contains(want), "{msg}");
}

fn call() -> Op {
    Op::Call("n".into(), "take".into(), [("p".into(), "s".into())].into())
}

#[test]
fn same_segment_parameters_and_results_are_legal_but_queues_are_not() {
    let mut p = program();
    let args: faux_exec::abi::Names<String> = [("p".into(), "s".into())].into();
    insert(&mut p, "main", 2, call());
    insert(
        &mut p,
        "main",
        3,
        Op::Call("r".into(), "pick".into(), args.clone()),
    );
    insert(&mut p, "main", 4, Op::Yield);
    p.check().unwrap();
    for op in [
        Op::Start("take".into(), args.clone()),
        Op::Schedule("take".into(), args, "n".into()),
    ] {
        let mut p = p.clone();
        insert(&mut p, "main", 4, op);
        reject(p, "take");
    }
}

#[test]
fn nested_layouts_cannot_escape_even_if_the_initial_value_is_empty() {
    let mut p = program();
    p.check().unwrap();
    p.config
        .resources
        .insert("cache".into(), ("pair".into(), json!([{}, {}])));
    p.config.transient.insert("cache".into());
    reject(p, "cache");
    let mut p = program();
    p.config.components.insert("part".into(), "list".into());
    reject(p, "part");
    let mut p = program();
    p.regions.get_mut("take").unwrap().header.signature.params[0].1 = Ty::Value("maybe".into());
    p.regions
        .get_mut("main")
        .unwrap()
        .header
        .slots
        .insert("a".into(), Ty::Value("maybe".into()));
    insert(&mut p, "main", 2, Op::Const("a".into(), json!({"empty":0})));
    insert(
        &mut p,
        "main",
        3,
        Op::Start("take".into(), [("p".into(), "a".into())].into()),
    );
    reject(p, "take");
}

#[test]
fn events_and_external_calls_cannot_leak_or_manufacture_frame_handles() {
    let mut p = program();
    p.regions.get_mut("take").unwrap().header.signature.params[0].1 = Ty::Value("box".into());
    insert(&mut p, "take", 0, Op::Emit("box".into(), "p".into()));
    reject(p, "take");
    for op in [
        Op::ExternCall("n".into(), "send".into(), vec!["s".into()], false),
        Op::ExternCall("r".into(), "make".into(), vec![], false),
    ] {
        let mut p = program();
        insert(&mut p, "main", 2, op);
        reject(p, "add_main");
    }
}

#[test]
fn only_snapshots_live_across_a_suspension_are_rejected() {
    let mut p = program();
    insert(&mut p, "main", 2, Op::Yield);
    insert(&mut p, "main", 3, call());
    reject(p, "add_main");
    let mut p = program();
    insert(&mut p, "take", 0, Op::Yield);
    insert(&mut p, "main", 2, call());
    p.check().unwrap();
    insert(&mut p, "main", 3, call());
    reject(p, "add_main");
}

#[test]
fn next_uses_the_original_argument_window_unless_explicitly_overridden() {
    let mut p = program();
    let mut upper = p.regions["take"].clone();
    upper.header.lower = Some("take".into());
    upper
        .header
        .slots
        .insert("now".into(), Ty::Value("handle".into()));
    upper.steps.clear();
    p.regions.insert("upper".into(), upper);
    insert(&mut p, "upper", 0, Op::Yield);
    insert(&mut p, "upper", 1, Op::Snapshot("now".into()));
    insert(&mut p, "upper", 2, Op::Next("k".into(), Default::default()));
    insert(&mut p, "upper", 3, Op::Return("k".into()));
    reject(p.clone(), "upper");
    p.regions.get_mut("upper").unwrap().steps[2].op =
        Op::Next("k".into(), [("p".into(), "now".into())].into());
    p.check().unwrap();
}

#[test]
fn scheduled_returns_and_root_results_must_also_survive_the_frame() {
    let mut p = program();
    let pick = p.regions.get_mut("pick").unwrap();
    pick.header.signature.params.clear();
    pick.header
        .slots
        .insert("p".into(), Ty::Value("handle".into()));
    insert(&mut p, "pick", 0, Op::Snapshot("p".into()));
    p.check().unwrap();
    let mut queued = p.clone();
    insert(
        &mut queued,
        "main",
        0,
        Op::Start("pick".into(), Default::default()),
    );
    reject(queued, "返回值");
    p.config.entry = "pick".into();
    reject(p, "根入口");
}
