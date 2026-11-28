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
    assert_eq!(actual.events(), before);
    assert_eq!(actual.frame(), reference.frame);
}
