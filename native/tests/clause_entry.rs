use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

#[test]
fn editing_only_next_labels_updates_the_argument_window_and_survives_republication() {
    let files = [
        SourceFile {
            path: "quote.fox".into(),
            is_mod: false,
            text: "module quote : sim
var seen:i32=0
fn mark(x:i32)->i32 { seen=10*seen+x; x }
fn pair(first:i32,second:i32=2)->i32 { 10*first+second }
fn read(n:i32)->i32 { seen=0; let v=#item pair(n); 100*v+seen }"
                .into(),
        },
        SourceFile {
            path: "tax.fox".into(),
            is_mod: true,
            text: "module tax : sim
patch forward on quote.read at #item {
    around(x,y) { next(first:quote.mark(y), // 先记 y
        second : (quote.mark(x))) }
}"
            .replace('\n', "\r\n"),
        },
    ];
    let first = Release::compile_project(&files).unwrap();
    let next = first
        .edit(&json!([{"revise":"tax::forward","body":"{ next(second:quote.mark(y),first:quote.mark(x)) }"}]))
        .unwrap();
    assert_ne!(first.version(), next.version());
    assert_ne!(first.project_revision(), next.project_revision());
    let expected = next.project_files().unwrap();
    assert_eq!(
        expected[1].text,
        files[1]
            .text
            .replace("first:", "second:")
            .replace("second :", "first :")
    );
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("quote::read", &[json!(1)])
            .unwrap(),
        1221
    );
    let dir = std::env::temp_dir().join(format!("faux-next-labels-{}", std::process::id()));
    let code = dir.join("build");
    let app = dir.join("app");
    Executable::build_program(first, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(&code).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut service = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(service.invoke("quote::read", &[json!(1)]).unwrap(), 2121);
        let plan = service.prepare(next.clone(), Default::default()).unwrap();
        service.adopt(plan).unwrap();
        assert_eq!(service.invoke("quote::read", &[json!(1)]).unwrap(), 1221);
        let report = service.executable().report();
        match profile {
            Profile::Interpreter => assert!(report.bytecode.contains_key("quote::read")),
            Profile::Jit => assert!(report.compiled.contains("quote::read")),
        }
        let published = dir.join(format!("published-{profile:?}"));
        service.executable().republish(&published, &code).unwrap();
        drop(service);
        fs::remove_dir_all(&code).unwrap();
        let rebuilt = Executable::load(&published, profile).unwrap();
        assert!(rebuilt.report().compiled.is_empty() && rebuilt.report().bytecode.is_empty());
        let mut service = Instance::new(rebuilt).unwrap();
        assert_eq!(service.current_release().project_files().unwrap(), expected);
        assert_eq!(service.invoke("quote::read", &[json!(4)]).unwrap(), 4224);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_live_program_changes_a_clause_entry_after_reopening_and_republishing() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/quote.fox".into(),
        is_mod: false,
        text: r#"module quote : sim
use std.program.*
var ticket:i64=0
fn adjust(n:i32)->i32 { n+1 }
fn read(n:i32)->i32 { adjust(n) }
fn unrelated(n:i32)->i32 { n*4 }
fn status()->Text { read_property(adoption_result(ticket),"/status") }
fn add(id:Text,target:Text,amount:i32)->i32 {
    ticket=request_adoption(patch_integer(id,target,"$entry","add",amount))
    read(1)
}"#
        .into(),
    }]);
    let initial = Release::compile(&files)
        .unwrap()
        .edit(&json!([{"add":"module tax : sim
patch raise on quote.adjust { map(x) { if x==10 { return 33 }; x+1 } }"}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-change-clause-{}", std::process::id()));
    let code = dir.join("build");
    let app = dir.join("app");
    Executable::build_program(
        initial.clone(),
        Default::default(),
        &code,
        Profile::default(),
    )
    .unwrap()
    .export(&app)
    .unwrap();
    fs::remove_dir_all(&code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut service = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let report = service.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(
            service
                .invoke(
                    "quote::add",
                    &[json!("again::raise"), json!("tax::raise"), json!(5)]
                )
                .unwrap(),
            3
        );
        assert_eq!(service.invoke("quote::status", &[]).unwrap(), "Adopted");
        assert_eq!(service.invoke("quote::read", &[json!(1)]).unwrap(), 8);
        let target = dir.join(format!("next-{profile:?}"));
        service.executable().republish(&target, &code).unwrap();
        drop(service);
        fs::remove_dir_all(&code).unwrap();
        let mut service = Instance::new(Executable::load(&target, profile).unwrap()).unwrap();
        let report = service.executable().report();
        assert!(report.bytecode.is_empty() && report.compiled.is_empty());
        assert_eq!(
            service
                .invoke(
                    "quote::add",
                    &[json!("third::raise"), json!("again::raise"), json!(2)]
                )
                .unwrap(),
            8
        );
        assert_eq!(service.invoke("quote::status", &[]).unwrap(), "Adopted");
        let report = service.executable().report();
        assert!(report.aot.contains("quote::unrelated"));
        match profile {
            Profile::Jit => {
                assert!(report.compiled.contains("quote::adjust") && report.bytecode.is_empty())
            }
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key("quote::adjust") && report.compiled.is_empty())
            }
        }
        let current = service.current_release().clone();
        let mut reference = current.instantiate().unwrap();
        let full = fresh.get_or_insert_with(|| {
            Instance::new(
                Executable::build_program(
                    current.clone(),
                    Default::default(),
                    &dir.join("full"),
                    Profile::default(),
                )
                .unwrap(),
            )
            .unwrap()
        });
        let before = service.snapshot().resources;
        assert!(current.remove(&["again"]).is_err());
        assert_eq!(service.snapshot().resources, before);
        for (n, expected) in [(-1, 8), (1, 10), (9, 40)] {
            let args = [json!(n)];
            assert_eq!(service.invoke("quote::read", &args).unwrap(), expected);
            assert_eq!(reference.invoke("quote::read", &args).unwrap(), expected);
            assert_eq!(full.invoke("quote::read", &args).unwrap(), expected);
        }
        // 在另一条子句上继续织入，匿名函数捕获本层的结果值。
        let current = current
            .edit(&json!([{"revise":"third::raise","body":"{ let f=fn(x:i32){arg0*2+x}; f(2) }"}]))
            .unwrap();
        let owner = current.inspect("third::raise").unwrap();
        let callback = owner["anonymous"][0].as_str().unwrap();
        let plan = service
            .prepare(current.clone(), Default::default())
            .unwrap();
        service.adopt(plan).unwrap();
        let report = service.executable().report();
        assert!(report.aot.contains("quote::unrelated"));
        match profile {
            Profile::Jit => {
                assert!(report.compiled.contains(callback) && report.bytecode.is_empty())
            }
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key(callback) && report.compiled.is_empty())
            }
        }
        assert_eq!(service.invoke("quote::read", &[json!(1)]).unwrap(), 18);
        let published = dir.join(format!("nested-{profile:?}"));
        service.executable().republish(&published, &code).unwrap();
        let rebuilt = Executable::load(&published, profile).unwrap();
        assert!(rebuilt.report().compiled.is_empty() && rebuilt.report().bytecode.is_empty());
        assert_eq!(
            Instance::new(rebuilt)
                .unwrap()
                .invoke("quote::read", &[json!(1)])
                .unwrap(),
            18
        );
        let next = current.remove(&["third"]).unwrap();
        let plan = service.prepare(next, Default::default()).unwrap();
        service.adopt(plan).unwrap();
        let report = service.executable().report();
        assert!(
            report.bytecode.is_empty()
                && report.compiled.is_empty()
                && report.reused_jit.is_empty()
        );
        assert_eq!(service.invoke("quote::read", &[json!(1)]).unwrap(), 8);
    }
    fs::remove_dir_all(dir).unwrap();
}
