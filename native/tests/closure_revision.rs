//! 对运行中的匿名函数直接修订，已交给宿主的环境在释放前仍调用旧体。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::json;
use std::fs;

const RULES: &str = r#"module rules : sim
use std.program.*
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { x+n } }
fn apply(f:escaping fn(i32)->i32, x:i32)->i32 { f(x) }
fn alternate(x:i32,n:i32)->i32 { x*n }
fn total(n:i32)->i32 { apply(make(n), 5) }
var ticket:i64 = 0
fn install()->i32 {
    let target=read_property(inspect_definition("rules::make"),"/anonymous/0")
    let body=read_property(inspect_definition("rules::alternate"),"/editableBody")
    ticket=request_adoption(revise_definition(target,body))
    total(4)
}
fn status()->Text { read_property(adoption_result(ticket),"/status") }
"#;

#[test]
fn editing_the_captured_function_rechecks_the_lease_and_only_changes_future_work() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/rules.fox".into(),
        text: RULES.into(),
        is_mod: false,
    }]);
    let initial = Release::compile(&files).unwrap();
    let make = initial.inspect("rules::make").unwrap();
    let target = make["anonymous"][0].as_str().unwrap();
    let root = std::env::temp_dir().join(format!("faux-closure-revision-{}", std::process::id()));
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let app = root.join("app");
    let code = root.join("code");
    Executable::build(initial.clone(), script(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe = Executable::load(&app, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut instance = Instance::new(exe).unwrap();
        let old = instance.invoke("rules::make", &[json!(4)]).unwrap();
        let lease = old["$closure"].as_u64().unwrap();
        assert_eq!(instance.invoke("rules::install", &[]).unwrap(), 9);
        assert_eq!(instance.invoke("rules::status", &[]).unwrap(), "Blocked");
        assert_eq!(
            instance
                .invoke("rules::apply", &[old.clone(), json!(3)])
                .unwrap(),
            7
        );
        instance.closures().release(lease).unwrap();
        assert_eq!(instance.invoke("rules::install", &[]).unwrap(), 9);
        assert_eq!(instance.invoke("rules::status", &[]).unwrap(), "Adopted");
        assert!(matches!(
            instance.work("rules::apply", &[old, json!(3)]),
            Err(Error::Stale)
        ));
        let next = instance.current_release().clone();
        assert_eq!(
            next.inspect(target).unwrap()["origin"],
            initial.inspect(target).unwrap()["origin"]
        );
        let report = instance.executable().report();
        assert!(report.aot.contains("rules::alternate"));
        match profile {
            Profile::Jit => assert!(report.compiled.contains(target)),
            Profile::Interpreter => assert!(report.bytecode.contains_key(target)),
        }
        let fresh = fresh.get_or_insert_with(|| {
            let decoded = Release::decode(&next.encode().unwrap()).unwrap();
            Instance::new(
                Executable::build(decoded, script(), &root.join("fresh"), Profile::default())
                    .unwrap(),
            )
            .unwrap()
        });
        for n in [-4, 0, 4, 9] {
            let args = [json!(n)];
            let answer = instance.invoke("rules::total", &args).unwrap();
            assert_eq!(answer, 5 * n);
            assert_eq!(answer, fresh.invoke("rules::total", &args).unwrap());
        }
        let new = instance.invoke("rules::make", &[json!(4)]).unwrap();
        let after = new["$closure"].as_u64().unwrap();
        assert_ne!(after, lease);
        assert_eq!(
            instance.invoke("rules::apply", &[new, json!(3)]).unwrap(),
            12
        );
        instance.closures().release(after).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_same_callback_and_named_child_remain_editable_after_undo_and_republication() {
    let text = RULES
        .replace("{ x+n }", "{ #amount (x+n) }")
        .replace("{ x*n }", "{ #amount (x*n+n) }");
    let code = format!(
        "{}\n{}",
        text,
        r#"
fn undo()->i32 {
    let target=read_property(inspect_definition("rules::make"),"/anonymous/0")
    let original=read_property(inspect_definition(target),"/introducedBody")
    ticket=request_adoption(revise_definition(target,original))
    total(4)
}"#
    );
    let base = Release::compile(&[SourceFile {
        path: "absent/repeated.fox".into(),
        text: code,
        is_mod: false,
    }])
    .unwrap();
    let owner = base.inspect("rules::make").unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let old = base.inspect(&owner).unwrap();
    let current = base
        .edit(&json!([{"patch":"fee::apply","target":owner,"key":"amount","op":"add","value":3}]))
        .unwrap();
    let original = current.inspect("fee::apply").unwrap();
    // 同一标签换成另一种运算仍需为子句明确指定对应。
    assert!(
        current
            .edit(&json!([{"revise":owner,"body":"{ #amount (x*n) }"}]))
            .is_err()
    );
    let root = std::env::temp_dir().join(format!("faux-reopen-closure-{}", std::process::id()));
    let cache = root.join("code");
    let app = root.join("base");
    Executable::build_program(current, Default::default(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(&cache).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut path = app.clone();
        for (round, (entry, before, after)) in [
            ("rules::install", 12, 27),
            ("rules::undo", 27, 12),
            ("rules::install", 12, 27),
        ]
        .into_iter()
        .enumerate()
        {
            let mut instance = Instance::new(Executable::load(&path, profile).unwrap()).unwrap();
            let initial = instance.executable().report();
            assert!(initial.compiled.is_empty() && initial.bytecode.is_empty());
            assert_eq!(
                instance.invoke("rules::total", &[json!(4)]).unwrap(),
                before
            );
            assert_eq!(instance.invoke(entry, &[]).unwrap(), before);
            assert_eq!(instance.invoke("rules::status", &[]).unwrap(), "Adopted");
            assert_eq!(instance.invoke("rules::total", &[json!(4)]).unwrap(), after);
            let release = instance.current_release();
            let actual = release.inspect(&owner).unwrap();
            assert_eq!(actual["origin"], old["origin"]);
            assert_eq!(actual["introducedBody"], old["editableBody"]);
            let child = release.inspect("fee::apply").unwrap();
            assert_eq!(child["origin"], original["origin"]);
            assert_eq!(child["editableTarget"], original["editableTarget"]);
            let dest = root.join(format!("reissued-{profile:?}-{round}"));
            instance.executable().republish(&dest, &cache).unwrap();
            let mut full = Instance::new(Executable::load(&dest, profile).unwrap()).unwrap();
            assert_eq!(full.current_release().version(), release.version());
            assert_eq!(full.invoke("rules::total", &[json!(4)]).unwrap(), after);
            path = dest;
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_callbacks_keep_their_environments_across_checkpoints_and_republication() {
    let initial = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "absent/chain.fox".into(),
        is_mod: false,
        text: r#"module chain : sim
fn inc(x:i32)->i32 { x+1 }
fn wrap(f:escaping fn(i32)->i32, bias:i32)->escaping fn(i32)->i32 {
    fn(n:i32){ f(n)+bias }
}
fn create()->escaping fn(i32)->i32 { wrap(wrap(inc,2),4) }
fn apply(f:escaping fn(i32)->i32, n:i32)->i32 { f(n) }
struct Group { hooks:[escaping fn(i32)->i32] }
fn select(group:Group)->escaping fn(i32)->i32 {
    fn(n:i32) { apply(group.hooks[0],n) }
}
fn from_group(n:i32)->i32 {
    let group=Group { hooks:[create()] }
    apply(select(group),n)
}
var stored:[escaping fn(i32)->i32] = []
fn seed() { stored.push(create()) }
fn total(n:i32)->i32 { apply(stored[0],n) }
fn reset() { stored.clear() }
fn unchanged(n:i32)->i32 { n*10 }
"#
        .into(),
    }]))
    .unwrap();
    let owner = initial.inspect("chain::wrap").unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let next = initial
        .edit(&json!([{"revise":owner,"body":"{ f(n)*bias }"}]))
        .unwrap();
    let root = std::env::temp_dir().join(format!("faux-chain-{}", std::process::id()));
    let app = root.join("app");
    let code = root.join("code");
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
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let report = instance.executable().report();
        assert!(
            report.aot.contains(&owner) && report.compiled.is_empty() && report.bytecode.is_empty()
        );
        instance.invoke("chain::seed", &[]).unwrap();
        assert_eq!(instance.invoke("chain::total", &[json!(5)]).unwrap(), 12);
        assert_eq!(
            instance.invoke("chain::from_group", &[json!(5)]).unwrap(),
            12
        );
        let saved = serde_json::to_vec(&instance.checkpoint().unwrap()).unwrap();
        let malformed =
            |len| {
                let mut data: serde_json::Value = serde_json::from_slice(&saved).unwrap();
                let items = data["world"]["resources"][0]["value"]["Array"]["items"][0][1]
                ["Variant"]["args"][0]["Array"]["items"].as_array_mut().unwrap();
                assert_eq!(items.len(), 1);
                items.resize(len, items[0].clone());
                Instance::restore(
                    instance.executable().clone(),
                    serde_json::from_value(data).unwrap(),
                )
            };
        assert!(matches!(malformed(0), Err(Error::Failed(_))));
        assert!(matches!(malformed(2), Err(Error::Failed(_))));
        let mut instance = Instance::restore(
            instance.executable().clone(),
            serde_json::from_slice(&saved).unwrap(),
        )
        .unwrap();
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        assert!(matches!(instance.adopt(&plan), Err(Error::Blocked(_))));
        assert_eq!(instance.invoke("chain::total", &[json!(2)]).unwrap(), 9);
        instance.invoke("chain::reset", &[]).unwrap();
        let old = instance.invoke("chain::create", &[]).unwrap();
        assert!(matches!(instance.adopt(&plan), Err(Error::Blocked(_))));
        assert_eq!(
            instance
                .invoke("chain::apply", &[old.clone(), json!(3)])
                .unwrap(),
            10
        );
        instance
            .closures()
            .release(old["$closure"].as_u64().unwrap())
            .unwrap();
        instance.adopt(plan).unwrap();
        assert!(matches!(
            instance.work("chain::apply", &[old, json!(3)]),
            Err(Error::Stale)
        ));
        let report = instance.executable().report();
        assert!(report.aot.contains("chain::unchanged"));
        match profile {
            Profile::Jit => assert!(report.compiled.contains(&owner) && report.bytecode.is_empty()),
            Profile::Interpreter => {
                assert!(report.bytecode.contains_key(&owner) && report.compiled.is_empty())
            }
        }
        let published = root.join(format!("reissued-{profile:?}"));
        instance.executable().republish(&published, &code).unwrap();
        let mut full = Instance::new(Executable::load(&published, profile).unwrap()).unwrap();
        let report = full.executable().report();
        assert!(
            report.aot.contains(&owner) && report.compiled.is_empty() && report.bytecode.is_empty()
        );
        let mut reference = next.instantiate().unwrap();
        reference.invoke("chain::seed", &[]).unwrap();
        full.invoke("chain::seed", &[]).unwrap();
        instance.invoke("chain::seed", &[]).unwrap();
        for n in [-4, 0, 5, 9] {
            let args = [json!(n)];
            let answer = reference.invoke("chain::total", &args).unwrap();
            assert_eq!(answer, (n + 1) * 8);
            assert_eq!(answer, full.invoke("chain::total", &args).unwrap());
            assert_eq!(answer, instance.invoke("chain::total", &args).unwrap());
            assert_eq!(answer, instance.invoke("chain::from_group", &args).unwrap());
        }
    }
    fs::remove_dir_all(root).unwrap();
}
