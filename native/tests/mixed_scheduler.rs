use faux_exec::{
    ir::Program,
    model::Fault,
    reference::{FrameMeter, Session},
};
use faux_native::program::run::MixedScheduler;
use faux_runtime::{Place, Root};

#[test]
fn kickoff_and_view_keep_frame_and_event_boundaries() {
    let program: Program = r#"
{"session":"scheduler","entry":"setup","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"Ping":{"Record":{"n":"i32"}}},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region setup {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"ping":{"Value":"Ping"}},"owner":null,"lower":null}
setup.int:0 - Int ["n",1]
setup.pack:0 - PackRecord ["ping",{"n":"n"}]
setup.emit:0 - Emit ["Ping","ping"]
setup.start:0 ! Start ["worker",{"n":"n"}]
setup.return:0 - Return "n"
region worker {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"total":{"Inout":"i32"}},"owner":null,"lower":null}
worker.yield:0 - Yield
worker.resource:0 - Resource ["total","total"]
worker.write:0 ! Write ["total","n"]
worker.return:0 - Return "n"
region view {"signature":{"params":[],"result":"i32"},"slots":{"total":{"Inout":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
view.int:0 - Int ["n",9]
view.resource:0 - Resource ["total","total"]
view.write:0 ! Write ["total","n"]
view.return:0 - Return "n"
"#.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let session = code.mixed_session();
    let setup = session.link("setup").unwrap();
    let view = session.link("view").unwrap();
    let mut scheduler = MixedScheduler::new(session);
    let meter = || FrameMeter { budget: 8, fuel: 8 };
    let initial = scheduler.session().native_world().frame();
    scheduler.kickoff(&setup, &mut meter()).unwrap().unwrap();
    assert_eq!(scheduler.frame(), 0);
    assert_eq!(scheduler.session().native_world().frame(), initial);
    assert_eq!(scheduler.task_count(), 1);
    assert_eq!(scheduler.session().snapshot().events.len(), 1);
    assert!(scheduler.export_save().unwrap_err().contains("排空"));
    let (segments, _) = scheduler.step(vec![], &mut meter(), 0, |_, _| unreachable!()).unwrap().unwrap();
    assert_eq!(segments, 1);
    assert_eq!(scheduler.task_count(), 1);
    assert!(scheduler.export_save().unwrap_err().contains("排空"));
    assert!(scheduler.session().snapshot().events.is_empty());
    assert!(scheduler.present(&[view], segments, &[], meter).unwrap().1.is_empty());
    assert_eq!(scheduler.session().native_world().frame(), initial + 1);
    assert_eq!(scheduler.session().snapshot().resources["total"], 0);
    scheduler.step(vec![], &mut meter(), 0, |_, _| unreachable!()).unwrap().unwrap();
    assert_eq!(scheduler.task_count(), 0);
    assert_eq!(scheduler.export_save().unwrap().dropped_tasks, 0);
    assert_eq!(scheduler.session().native_world().frame(), initial + 2);
    assert_eq!(scheduler.session().snapshot().resources["total"], 1);
}

#[test]
fn retry_due_task_and_discard_uncommitted_continuation() {
    let program: Program = r#"
{"session":"scheduler","entry":"schedule","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region schedule {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"delay":{"Value":"i32"}},"owner":null,"lower":null}
schedule:0 - Int ["value",7]
schedule:1 - Int ["delay",1]
schedule:2 ! Schedule ["worker",{"value":"value"},"delay"]
schedule:3 - Return "value"
region worker {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{"total":{"Inout":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
worker:0 - Resource ["total","total"]
worker:1 ! Read ["sum","total"]
worker:2 ! Add ["sum","sum","value"]
worker:3 ! Write ["total","sum"]
worker:4 - Yield null
worker:5 ! Read ["sum","total"]
worker:6 ! Add ["sum","sum","value"]
worker:7 ! Write ["total","sum"]
worker:8 - Return "sum"
region guard {"signature":{"params":[],"result":"i32"},"slots":{"ret":{"Value":"i32"}},"owner":null,"lower":null}
guard:0 ! Charge {"node":"guard","ordinal":0}
guard:1 - Int ["ret",0]
guard:2 - Return "ret"
"#.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let session = code.mixed_session();
    let schedule = session.link("schedule").unwrap();
    let guard = session.link("guard").unwrap();
    let total = Place {
        root: Root::Resource(session.runtime_ids().resources.resolve("total").unwrap()),
        path: vec![],
    };
    let mut native = MixedScheduler::new(session);
    let mut oracle = Session::new(&program).unwrap();
    let meter = |budget| FrameMeter { budget, fuel: 8 };

    for (region, budget, expected_total) in [
        ("schedule", 8, 0),
        ("guard", 0, 7),
        ("guard", 1, 7),
        ("guard", 1, 7),
        ("guard", 1, 14),
    ] {
        let before = native.frame();
        let entry = if region == "schedule" {
            &schedule
        } else {
            &guard
        };
        let actual = native
            .step(vec![], &mut meter(budget), 1, |frame, _| {
                assert_eq!(
                    frame.world().load_place_word(&total).unwrap(),
                    expected_total
                );
                frame.enter(entry, vec![], None)
            })
            .unwrap();
        let expected = oracle
            .step(&[region.into()], vec![], meter(budget))
            .unwrap();
        match (actual, expected) {
            (Ok((segments, effects)), Ok(expected)) => {
                assert_eq!(segments, expected);
                assert!(effects.is_empty());
                assert_eq!(native.frame(), before + 1);
            }
            (Err(actual), Err(expected)) => {
                assert_eq!(actual.kind, Fault::Abandoned);
                assert_eq!(
                    (actual.kind, actual.frame, actual.segment, actual.site),
                    (
                        expected.kind,
                        expected.frame,
                        expected.segment,
                        expected.site
                    ),
                );
                assert_eq!(native.frame(), before);
            }
            _ => panic!("混合调度与裁判结果不一致"),
        }
    }
}
