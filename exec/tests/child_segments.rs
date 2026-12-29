//! 结构化子任务的恢复由持有编号的父任务驱动。这里故意跨越 Call 和 Next，
//! 同时保留两个激活的局部根，并在故障前写世界、发宿主请求和排队。
use faux_exec::{
    ir::Program,
    model::{Fault, Root},
    reference::{FrameMeter, Session},
};
use serde_json::{Value, json};
use std::cell::Cell;

const CODE: &str = r#"{"session":"child","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}}},"resources":{"sum":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",1]
main:1 - Yield
main:2 - Return "n"
region outer {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"r":{"Value":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
outer:0 - Local ["p","x"]
outer.call:0 ! Call ["r","inner",{"k":"x"}]
outer.after:0 ! Read ["v","p"]
outer.after:1 ! Add ["r","r","v"]
outer.after:2 - Return "r"
region inner {"signature":{"params":[["k",{"Value":"i32"}]],"result":"i32"},"slots":{"r":{"Value":"i32"}},"owner":null,"lower":"body"}
inner.next:0 ! Next ["r",{}]
inner.ret:0 - Return "r"
region body {"signature":{"params":[["k",{"Value":"i32"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"sum":{"Inout":"i32"},"n":{"Value":"i32"},"ack":{"Value":"unit"}},"owner":null,"lower":null}
body:0 - Local ["p","k"]
body:1 - Resource ["sum","sum"]
body:2 ! Write ["sum","k"]
body:3 - Yield
resume:0 ! Read ["n","p"]
resume:1 ! Write ["sum","n"]
resume:2 ! ExternCall ["ack","note",["n"],false]
resume:3 ! Start ["main",{}]
resume:5 ! Add ["n","n","n"]
resume:6 - Return "n"
"#;

fn meter() -> FrameMeter {
    FrameMeter {
        budget: 100,
        fuel: 100,
    }
}

fn locals(s: &Session<'_>) -> usize {
    s.world
        .roots()
        .filter(|(root, _)| matches!(root, Root::Local(..)))
        .count()
}

fn run(s: &mut Session<'_>, id: i64, n: i32) -> Option<Value> {
    s.child_segment(id, "outer", &[json!(n)], meter(), &|| false)
        .unwrap()
        .unwrap()
}

#[test]
fn step_only_runs_ordinary_work_and_each_child_keeps_its_window() {
    let program: Program = CODE.parse().unwrap();
    let mut s = Session::new(&program).unwrap();
    assert_eq!(run(&mut s, 21, 3), None);
    assert_eq!(run(&mut s, 22, 4), None);
    assert_eq!(locals(&s), 4);
    assert!(s.tasks().is_empty());
    assert_eq!(
        s.root_values("main", &[], 0, false, meter())
            .unwrap()
            .unwrap(),
        None
    );
    assert_eq!(s.task_count(), 1);
    assert_eq!(s.step(&[], vec![], meter()).unwrap().unwrap(), 1);
    assert!(s.tasks().is_empty());
    assert_eq!(locals(&s), 4);
    assert!(
        s.child_segment(22, "main", &[], meter(), &|| false)
            .unwrap_err()
            .contains("outer")
    );
    assert_eq!(run(&mut s, 22, 9), Some(json!(12)));
    assert_eq!(locals(&s), 2);
    assert_eq!(run(&mut s, 21, 9), Some(json!(9)));
    assert_eq!(locals(&s), 0);
    assert_eq!(s.world.resource_snapshot()["sum"], 3);
    assert_eq!(
        s.take_host_requests()
            .into_iter()
            .map(|r| r.args)
            .collect::<Vec<_>>(),
        [vec![json!(4)], vec![json!(3)]]
    );
    assert_eq!(s.task_count(), 2);
}

#[test]
fn cancelled_or_failed_segment_keeps_the_previous_commit_and_can_be_retried() {
    let program: Program = CODE.parse().unwrap();
    let mut s = Session::new(&program).unwrap();
    assert!(
        s.child_segment(1, "outer", &[json!(false)], meter(), &|| false)
            .is_err()
    );
    assert!(s.migration_blockers().is_empty());
    assert_eq!(run(&mut s, 1, i32::MAX), None);
    assert_eq!(run(&mut s, 2, 7), None);
    assert_eq!(run(&mut s, 3, 8), None);
    assert_eq!(s.world.resource_snapshot()["sum"], 8);
    let world = s.world.clone();
    let before = s.migration_blockers();
    for id in [1, 2] {
        let checks = Cell::new(0);
        let cancelled = || {
            checks.set(checks.get() + 1);
            id == 2 && checks.get() == 5
        };
        let fault = s
            .child_segment(id, "outer", &[], meter(), &cancelled)
            .unwrap()
            .unwrap_err();
        assert_eq!(fault.site.to_string(), "resume:5");
        assert_eq!((fault.frame, fault.segment), (s.frame, 0));
        assert_eq!(
            fault.kind,
            if id == 1 {
                Fault::Overflow
            } else {
                Fault::Abandoned
            }
        );
        assert_eq!(s.world, world);
        assert_eq!(s.migration_blockers(), before);
        assert!(s.tasks().is_empty());
        assert!(s.host_requests.is_empty());
    }
    s.cancel_child(1);
    s.cancel_child(1);
    assert_eq!(locals(&s), 4);
    assert_eq!(run(&mut s, 2, 9), Some(json!(21)));
    assert_eq!(s.world.resource_snapshot()["sum"], 7);
    assert_eq!(s.take_host_requests()[0].args, [json!(7)]);
    assert_eq!(s.task_count(), 1);
    s.cancel_child(3);
    assert_eq!(locals(&s), 0);
}

#[test]
fn cancellation_at_the_end_of_a_segment_undoes_yield_or_return() {
    let program: Program = CODE.parse().unwrap();
    let mut s = Session::new(&program).unwrap();
    for (site, limit, value) in [("main:1", 3, None), ("main:2", 2, Some(json!(1)))] {
        let before = s.migration_blockers();
        let world = s.world.clone();
        let checks = Cell::new(0);
        let fault = s
            .child_segment(8, "main", &[], meter(), &|| {
                checks.set(checks.get() + 1);
                checks.get() == limit
            })
            .unwrap()
            .unwrap_err();
        assert_eq!(fault.kind, Fault::Abandoned);
        assert_eq!(fault.site.to_string(), site);
        assert_eq!(s.migration_blockers(), before);
        assert_eq!(s.world, world);
        assert_eq!(
            s.child_segment(8, "main", &[], meter(), &|| false)
                .unwrap()
                .unwrap(),
            value
        );
    }
    assert!(s.migration_blockers().is_empty());
}

#[test]
fn migration_and_queue_only_archives_identify_the_suspended_child() {
    let program: Program = CODE.parse().unwrap();
    let mut s = Session::new(&program).unwrap();
    assert_eq!(run(&mut s, 37, 3), None);
    let blockers = s.migration_blockers();
    assert_eq!(blockers.len(), 1);
    for name in ["37", "outer#", "inner#", "body#", "@resume:0"] {
        assert!(blockers[0].contains(name), "{blockers:?}");
    }
    assert_eq!(s.rebind_quiescent(&program).unwrap_err(), blockers[0]);
    assert!(
        s.restore_suspended(vec![])
            .unwrap_err()
            .contains(&blockers[0])
    );
    s.root("main", 0, false, meter()).unwrap().unwrap();
    let queued = s.tasks().to_vec();
    assert!(
        s.save_suspended::<()>(|_| panic!())
            .unwrap_err()
            .contains(&blockers[0])
    );
    assert!(
        s.map_suspended(|_| panic!())
            .unwrap_err()
            .contains(&blockers[0])
    );
    assert_eq!(s.tasks(), queued);
    s.cancel_child(37);
    assert_eq!(locals(&s), 0);
    let saved = s.save_suspended(|task| Ok(task.clone())).unwrap();
    assert_eq!(saved, queued);
    s.restore_suspended(saved).unwrap();
    assert_eq!(s.step(&[], vec![], meter()).unwrap().unwrap(), 1);
    s.rebind_quiescent(&program).unwrap();
}

#[test]
fn branches_keep_independent_resumption_and_cancellation() {
    let program: Program = CODE.parse().unwrap();
    let mut s = Session::new(&program).unwrap();
    let before = s.world.clone();
    let fault = s
        .child_segment(11, "outer", &[json!(2)], meter(), &|| true)
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, Fault::Abandoned);
    assert_eq!(s.world, before);
    assert!(s.migration_blockers().is_empty());
    assert_eq!(run(&mut s, 11, 4), None);
    let mut fork = s.clone();
    fork.cancel_child(11);
    assert_eq!(locals(&fork), 0);
    assert_eq!(run(&mut fork, 11, 10), None);
    assert_eq!(run(&mut fork, 11, 10), Some(json!(30)));
    assert_eq!(locals(&s), 2);
    assert_eq!(run(&mut s, 11, 10), Some(json!(12)));
    assert_eq!(s.world.resource_snapshot()["sum"], 4);
    assert_eq!(fork.world.resource_snapshot()["sum"], 10);
}
