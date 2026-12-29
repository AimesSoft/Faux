use faux_exec::{ir::Program, reference::{FrameMeter, Session}};

const SOURCE: &str = r#"
{"session":"simulation","entry":"setup","layouts":{"i32":"I32","bool":"Bool","Text":"Text","unit":{"Record":{}},"Ping":{"Record":{"n":"i32"}}},"resources":{"message":["Text","文本"]},"components":{},"installed":[],"before_resume":null,"budget":10,"fuel":10}
region setup {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"ping":{"Value":"Ping"}},"owner":null,"lower":null}
setup:0 - Int ["n",1]
setup:1 - PackRecord ["ping",{"n":"n"}]
setup:2 - Emit ["Ping","ping"]
setup:3 - Return "n"
region present {"signature":{"params":[],"result":"unit"},"slots":{"message":{"Inout":"Text"},"text":{"Value":"Text"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
present:0 - Resource ["message","message"]
present:1 ! Read ["text","message"]
present:2 ! Builtin ["unit","PanelText",["text","text"],false]
present:3 - Return "unit"
"#;

#[test]
fn queued_calls_share_layouts_at_each_instruction() {
    let source = SOURCE.to_owned() + r#"
region post {"signature":{"params":[],"result":"unit"},"slots":{"n":{"Value":"i32"},"ping":{"Value":"Ping"},"unit":{"Value":"unit"}}}
post:0 - Int ["n",7]
post:1 - PackRecord ["ping",{"n":"n"}]
post:2 ! ExternCall ["unit","host::post",["n"],true]
post:5 ! ExternCall ["unit","host::post",["ping"],true]
post:8 - Return "unit"
"#;
    let code = faux_vm::compile_text(&source).unwrap();
    let mut session = code.simulation();
    let meter = || FrameMeter { budget: 10, fuel: 10 };
    session.root::<false>("post", meter()).unwrap().unwrap();
    session.root::<true>("post", meter()).unwrap().unwrap();
    let calls = session.take_host_requests();
    assert_eq!(calls.len(), 4);
    assert_eq!(&*calls[0].params, &["i32"]);
    assert_eq!(&*calls[1].params, &["Ping"]);
    for i in 0..2 {
        assert!(std::sync::Arc::ptr_eq(&calls[i].params, &calls[i + 2].params));
    }
}

#[test]
fn root_events_and_view_effects() {
    let program: Program = SOURCE.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let mut reference = Session::new(&program).unwrap();
    let mut actual = code.simulation();
    let meter = || FrameMeter { budget: 10, fuel: 10 };
    reference.root("setup", 0, false, meter()).unwrap().unwrap();
    actual.root::<true>("setup", meter()).unwrap().unwrap();
    assert_eq!(actual.events(), reference.events);
    assert_eq!(actual.events().len(), 1);
    let entries = ["setup".to_owned()];
    let segments = reference.step(&entries, vec![], meter()).unwrap().unwrap();
    assert_eq!(actual.step::<true>(&entries, vec![], meter()).unwrap(), Ok(segments));
    let before = actual.events();
    assert_eq!(before, reference.events);
    let mut view = reference.clone();
    view.frame -= 1;
    view.root("present", segments, true, meter()).unwrap().unwrap();
    assert!(actual.present::<true>(&["present".into()], segments, meter()).unwrap().is_empty());
    assert_eq!(actual.overlay, view.overlay);
    assert_eq!(actual.overlay.len(), 1);
    assert_eq!(actual.overlay[0].value()["call"], "overlay.panel_text");
    assert_eq!(actual.events(), before);
    assert_eq!(actual.frame(), reference.frame);
}

#[test]
fn queued_arguments_survive_yield_and_frame_retry() {
    let source = SOURCE.to_owned() + r#"
region queue {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"delay":{"Value":"i32"}},"owner":null,"lower":null}
queue.n:0 - Int ["n",17]
queue.delay:0 - Int ["delay",1]
queue.schedule:0 ! Schedule ["worker",{"n":"n"},"delay"]
queue.start:0 ! Start ["worker",{"n":"n"}]
queue.return:0 - Return "n"
region worker {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"ping":{"Value":"Ping"}},"owner":null,"lower":null}
worker:0 - Yield
worker:1 - PackRecord ["ping",{"n":"n"}]
worker:2 - Emit ["Ping","ping"]
worker:3 - Return "n"
"#;
    let program: Program = source.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let mut actual = code.simulation();
    let mut reference = Session::new(&program).unwrap();
    let entries = ["queue".to_owned()];
    for (run, budget) in [10, 0, 10, 10, 10].into_iter().enumerate() {
        let meter = || FrameMeter { budget, fuel: 10 };
        let before = actual.frame();
        let expected = reference.step(&entries, vec![], meter()).unwrap();
        let result = actual.step::<true>(&entries, vec![], meter()).unwrap();
        match (result, expected) {
            (Ok(actual), Ok(expected)) => assert_eq!(actual, expected),
            (Err(actual_fault), Err(expected_fault)) => {
                assert_eq!(run, 1);
                assert_eq!(actual.frame(), before);
                assert_eq!((actual_fault.kind, actual_fault.frame, actual_fault.segment, actual_fault.site),
                    (expected_fault.kind, expected_fault.frame, expected_fault.segment, expected_fault.site));
            }
            result => panic!("两版执行结果不一致：{result:?}"),
        }
        assert_eq!(actual.events(), reference.events);
        assert_eq!(actual.task_count(), reference.task_count());
        assert!(actual.export_save().unwrap_err().contains("排空"));
    }
    for _ in 0..2 {
        actual.step::<true>(&[], vec![], FrameMeter { budget: 10, fuel: 10 }).unwrap().unwrap();
    }
    assert_eq!(actual.export_save().unwrap().dropped_tasks, 0);
}
