use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

const RULES: &str = include_str!("../../examples/evolving/rules/registry.fox");
const ACTIONS: &str = include_str!("../../examples/evolving/rules/choices.fox");
const MORE: &str = include_str!("../../examples/evolving/rules/bonus.fox");

#[test]
fn optional_rule_invalidation_and_retraction_match_the_rebuilt_native_program() {
    let source = SourceFile {
        path: "absent/rules.fox".into(),
        text: RULES.into(),
        is_mod: false,
    };
    let base=Release::compile(&[source]).unwrap().edit(&json!([
        {"add":ACTIONS},
        {"add":"module note : sim\npatch keep on actions.present at #choice { around() { next() } }"}
    ])).unwrap();
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let root = std::env::temp_dir().join(format!("faux-rules-{}", std::process::id()));
    let app = root.join("app");
    let cache = root.join("cache");
    Executable::build(base.clone(), script(), &cache, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(cache).unwrap();
    let after = base.edit(&json!([{"add":MORE}])).unwrap();
    let full = Executable::build(
        after.clone(),
        script(),
        &root.join("rebuilt"),
        Profile::default(),
    )
    .unwrap();
    let mut fresh = Instance::new(full).unwrap();
    for profile in [Profile::Jit, Profile::Interpreter] {
        let original = Executable::load(&app, profile).unwrap();
        let mut instance = Instance::new(original).unwrap();
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 0);
        assert_eq!(
            instance.invoke("actions::dispatch", &[json!(3)]).unwrap(),
            6
        );
        let current = instance.current_release();
        let change = current.change(&json!([{"add":MORE}])).unwrap();
        let candidate = current.derive(&change).unwrap();
        assert_eq!(candidate.version(), after.version());
        instance
            .adopt(instance.prepare(candidate, Default::default()).unwrap())
            .unwrap();
        let report = instance.executable().report();
        assert!(!report.aot.contains("actions::present"));
        assert!(report.aot.contains("actions::count"));
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 1);
        for n in [-2, 0, 3, 17] {
            let args = [json!(n)];
            let value = instance.invoke("actions::dispatch", &args).unwrap();
            assert_eq!(value, n + 10);
            assert_eq!(value, fresh.invoke("actions::dispatch", &args).unwrap());
        }
        let original = instance.current_release().remove(&["more"]).unwrap();
        instance
            .adopt(instance.prepare(original, Default::default()).unwrap())
            .unwrap();
        let report = instance.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(instance.invoke("actions::present", &[]).unwrap(), 0);
        assert_eq!(
            instance.invoke("actions::dispatch", &[json!(3)]).unwrap(),
            6
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn faux_retains_an_extension_as_data_while_the_republished_program_has_no_such_module() {
    let sources = [
        RULES,
        ACTIONS,
        include_str!("../../examples/evolving/rules/controller.fox"),
        MORE,
    ];
    let files = faux::library::complete(
        sources
            .iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                text: (*text).into(),
                path: format!("absent/{i}.fox"),
                is_mod: i == 3,
            })
            .collect(),
    );
    let base = Release::compile(&files).unwrap();
    let installed = base
        .edit(&json!([{"revise":"more::bonus","body":"{ n * 3 }"}]))
        .unwrap();
    let root = std::env::temp_dir().join(format!("faux-copy-module-{}", std::process::id()));
    let app = root.join("installed");
    let code = root.join("code");
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    Executable::build(installed, script, &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(&code).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::load(&app, profile).unwrap();
        let mut instance = Instance::new(exe).unwrap();
        assert_eq!(
            instance.invoke("controller::disable", &[json!(3)]).unwrap(),
            9
        );
        assert_eq!(
            instance.invoke("controller::status", &[]).unwrap(),
            "Adopted"
        );
        assert_eq!(
            instance.invoke("actions::dispatch", &[json!(3)]).unwrap(),
            6
        );
        let saved = serde_json::to_string(&instance.checkpoint().unwrap()).unwrap();
        let published = root.join(format!("without-{profile:?}"));
        instance.executable().republish(&published, &code).unwrap();
        drop(instance);
        fs::remove_dir_all(&code).unwrap();
        let executable = Executable::load(&published, profile).unwrap();
        assert!(executable.release().inspect("more::*").is_err());
        assert!(executable.report().compiled.is_empty() && executable.report().bytecode.is_empty());
        let mut restarted = Instance::restore(
            std::rc::Rc::new(executable),
            serde_json::from_str(&saved).unwrap(),
        )
        .unwrap();
        assert_eq!(
            restarted.invoke("controller::enable", &[json!(3)]).unwrap(),
            6
        );
        assert_eq!(
            restarted.invoke("controller::status", &[]).unwrap(),
            "Adopted"
        );
        for n in [-2, 0, 3, 7] {
            assert_eq!(
                restarted.invoke("actions::dispatch", &[json!(n)]).unwrap(),
                3 * n
            );
        }
        assert_eq!(restarted.generation(), 2);
        let report = restarted.executable().report();
        assert!(!report.aot.contains("more::bonus"));
        match profile {
            Profile::Interpreter => assert!(report.bytecode.contains_key("more::bonus")),
            Profile::Jit => assert!(report.compiled.contains("more::bonus")),
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_running_program_can_find_and_change_a_registry_value_through_its_registration() {
    let files = faux::library::complete(vec![SourceFile {
        path: "absent/rates.fox".into(),
        is_mod: false,
        text: r#"module rates : sim
use std.program.*
struct Level { price:i32 }
registry Table:Level
define Table.base=Level { price:3 }
var ticket:i64=0
fn revised()->Level { Level { price:7 } }
fn total(n:i32)->i32 { Table[Table.base].price*n }
fn update()->i32 {
    let entry=read_property(inspect_definition("rates::Table"),"/registrations/0/valueOwner")
    let body=read_property(inspect_definition("rates::revised"),"/editableBody")
    ticket=request_adoption(revise_definition(entry,body))
    total(2)
}
fn status()->Text { read_property(adoption_result(ticket),"/status") }
"#
        .into(),
    }]);
    let initial = Release::compile(&files).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-registry-values-{}", std::process::id()));
    let code = dir.join("code");
    let app = dir.join("app");
    Executable::build_program(initial, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut fresh = None;
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut instance = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        assert_eq!(instance.invoke("rates::update", &[]).unwrap(), 6);
        assert_eq!(instance.invoke("rates::status", &[]).unwrap(), "Adopted");
        let selected = instance.executable().report();
        assert!(selected.aot.contains("rates::revised"));
        // 注册表的键和布局未改，读表入口可以复用。旧值内嵌在全速候选中。
        assert!(selected.aot.contains("rates::total"), "{}", json!(selected));
        assert!(
            selected
                .rejected
                .iter()
                .any(|r| r.entry.region == "rates::total"),
            "{}",
            json!(selected)
        );
        let current = instance.current_release();
        let (reference, full) = fresh.get_or_insert_with(|| {
            let next = Release::decode(&current.encode().unwrap()).unwrap();
            let reference = next.instantiate().unwrap();
            let executable = Executable::build_program(
                next,
                Default::default(),
                &dir.join("fresh"),
                Profile::default(),
            )
            .unwrap();
            (reference, Instance::new(executable).unwrap())
        });
        assert_eq!(current.version(), full.current_release().version());
        for n in [-3, 0, 2, 11] {
            let args = [json!(n)];
            assert_eq!(instance.invoke("rates::total", &args).unwrap(), 7 * n);
            assert_eq!(reference.invoke("rates::total", &args).unwrap(), 7 * n);
            assert_eq!(full.invoke("rates::total", &args).unwrap(), 7 * n);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_published_form_rechecks_optional_dependencies_contributed_with_define() {
    let source = SourceFile {
        path: "menu.fox".into(),
        text: r#"module menu : sim
            use std.program.*
            struct Item { deps:[Id<Items>] }
            registry Items:Item
            form item for Items { after:deps }
            item checkout after optional login
            fn count()->i32 {
                var n = 0
                for dep in Items[Items.checkout].deps { n += 1 }
                n
            }
            fn dependency()->Text {
                let table = inspect_definition("menu::Items")
                let source = read_property(table, "/registrations/0/valueOwner")
                let check = read_property(inspect_definition(source), "/registryChecks/0")
                read_property(check, "/entry") + "=" + read_property(check, "/present")
            }"#
            .into(),
        is_mod: false,
    };
    let base = Release::compile(&faux::library::complete(vec![source])).unwrap();
    let changed = base
        .edit(&json!([{"add":"module auth : sim
            use menu.Items
            define Items.login = menu.Item { deps:[] }"}]))
        .unwrap();
    let changed = Release::decode(&changed.encode().unwrap()).unwrap();
    let original = changed.remove(&["auth"]).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-menu-{}", std::process::id()));
    let full = Executable::build_program(changed.clone(), Default::default(), &dir, Profile::default())
        .unwrap();
    let mut fresh = Instance::new(full).unwrap();
    assert_eq!(fresh.invoke("menu::count", &[]).unwrap(), 1);
    assert_eq!(fresh.invoke("menu::dependency", &[]).unwrap(), "login=true");
    for profile in [Profile::Jit, Profile::Interpreter] {
        let executable = Executable::build_program(base.clone(), Default::default(), &dir, profile)
            .unwrap();
        let mut live = Instance::new(executable).unwrap();
        assert_eq!(live.invoke("menu::count", &[]).unwrap(), 0);
        assert_eq!(live.invoke("menu::dependency", &[]).unwrap(), "login=false");
        for (release, expected) in [(&changed, 1), (&original, 0)] {
            let plan = live.prepare(release.clone(), Default::default()).unwrap();
            live.adopt(plan).unwrap();
            assert_eq!(live.invoke("menu::count", &[]).unwrap(), expected);
            let state = if expected == 1 { "login=true" } else { "login=false" };
            assert_eq!(live.invoke("menu::dependency", &[]).unwrap(), state);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn self_editing_a_form_rechecks_its_consumers_before_publishing_a_different_field() {
    let source = r#"module catalog : sim
use std.program.*
struct Item { stock:i32=0, reserved:i32=0 }
registry Items:Item
fn read()->i32 {
    var n=0
    for (_, row) in Items { n += row.stock*10+row.reserved }
    n
}
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket), "/status") }
fn change_field(reapply:bool)->Text {
    let form = inspect_definition("syntax::*")
    let client = read_property(form, "/forms/0/uses/0/site/pkg")
    let syntax = read_property(form, "/moduleEdits/0")
    let edited = replace_property(syntax, "/module/forms/0/fields/0/1", quote_text("reserved"))
    var edits = "[{\"remove\":\"syntax\"}," + edited
    if reapply {
        let application = read_property(inspect_definition(client + "::*"), "/moduleEdits/0")
        edits = edits + ",{\"remove\":" + quote_text(client) + "}," + application
    }
    let change = build_change(edits + "]")
    if reapply == false { return read_property(change, "/error") }
    ticket = request_adoption(change)
    read_property(form, "/forms/0/fields/0/field")
}
"#;
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "catalog.fox".into(), is_mod: false, text: source.into(),
    }])).unwrap().edit(&json!([
        {"add":"module syntax : sim\nuse catalog.Items\nform item for Items { count:stock }"},
        {"add":"module client : sim\nuse syntax.item\nitem regular count 7"}
    ])).unwrap();
    let root = std::env::temp_dir().join(format!("faux-redelivery-{}", std::process::id()));
    let cache = root.join("cache");
    let package = root.join("program");
    Executable::build_program(base, Default::default(), &cache, Profile::default()).unwrap()
        .export(&package).unwrap();
    fs::remove_dir_all(&cache).unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let mut live = Instance::new(Executable::load(&package, profile).unwrap()).unwrap();
        let original = live.current_release().version().to_owned();
        assert_eq!(live.invoke("catalog::change_field", &[json!(false)]).unwrap(),
                   "client 仍依赖已撤销的 syntax");
        assert_eq!(live.current_release().version(), original);
        assert_eq!(live.generation(), 0);
        assert_eq!(live.invoke("catalog::read", &[]).unwrap(), 70);
        assert_eq!(live.invoke("catalog::change_field", &[json!(true)]).unwrap(), "stock");
        assert_eq!(live.invoke("catalog::status", &[]).unwrap(), "Adopted");
        assert_eq!(live.generation(), 1);
        assert_eq!(live.invoke("catalog::read", &[]).unwrap(), 7);
        let republished = root.join(format!("{profile:?}"));
        live.executable().republish(&republished, &cache).unwrap();
        let full = Executable::load(&republished, profile).unwrap();
        assert_eq!(full.release().version(), live.current_release().version());
        assert!(full.report().compiled.is_empty() && full.report().bytecode.is_empty());
        assert_eq!(Instance::new(full).unwrap().invoke("catalog::read", &[]).unwrap(), 7);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_running_program_moves_a_structured_form_argument_and_revises_its_sibling_callback() {
    let source = r#"module offers : sim
use std.program.*
struct Group {}
registry Groups:Group
define Groups.edit = Group {}
struct Action { inc:i32, apply:sim fn(i32)->i32, deps:[Id<Groups>] }
registry Actions:Action
form rule for Actions { needs:deps, using:apply, fee:inc }
rule save using fn(n:i32) { n+1 } fee 4 needs optional missing, optional edit
var ticket:i64=0
fn status()->Text { read_property(adoption_result(ticket), "/status") }
fn scale(n:i32)->i32 { n*10 }
fn value()->i32 {
    let row=Actions[Actions.save]
    var total=row.inc+row.apply(2)
    for dep in row.deps { total += 10 }
    total
}
fn change()->i32 {
    let table = inspect_definition("offers::Actions")
    let owner = read_property(table,"/registrations/0/valueOwner")
    let contents = inspect_definition(owner)
    let child = read_property(contents, "/anonymous/0")
    let body = read_property(inspect_definition("offers::scale"), "/editableBody")
    let first = "{\"revise\":" + quote_text(child) + ",\"body\":" + body + "}"
    let replacement = read_property(contents, "/formArguments/3/editableBody")
    let second = "{\"revise\":" + quote_text(owner) + ",\"formArgument\":2,\"body\":" + replacement + "}"
    ticket = request_adoption(build_change("[" + first + "," + second + "]"))
    value()
}
"#;
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "offers.fox".into(), is_mod: false, text: source.into(),
    }])).unwrap();
    let root = std::env::temp_dir().join(format!("faux-form-arguments-{}", std::process::id()));
    let cache = root.join("cache");
    let app = root.join("app");
    Executable::build_program(base.clone(), Default::default(), &cache, Profile::default()).unwrap()
        .export(&app).unwrap();
    fs::remove_dir_all(&cache).unwrap();
    let mut reference = base.instantiate().unwrap();
    assert_eq!(reference.invoke("offers::change", &[]).unwrap(), 17);
    assert_eq!(reference.invoke("offers::status", &[]).unwrap(), "Adopted");
    assert_eq!(reference.invoke("offers::value", &[]).unwrap(), 44);
    for profile in [Profile::Jit, Profile::Interpreter] {
        let mut live = Instance::new(Executable::load(&app, profile).unwrap()).unwrap();
        let old = live.current_release().inspect("offers::Actions").unwrap();
        let owner = old["registrations"][0]["valueOwner"].as_str().unwrap();
        let start = live.current_release().inspect(owner).unwrap();
        assert_eq!(start["registryChecks"][0]["present"], false);
        let child = start["anonymous"][0].as_str().unwrap();
        let first = live.current_release().inspect(child).unwrap();
        assert_eq!(first["origin"]["formArgument"], 0);
        assert_eq!(live.invoke("offers::change", &[]).unwrap(), 17);
        assert_eq!(live.invoke("offers::status", &[]).unwrap(), "Adopted");
        assert_eq!(live.invoke("offers::value", &[]).unwrap(), 44);
        let report = live.executable().report();
        match profile {
            Profile::Interpreter => assert!(!report.bytecode.is_empty()),
            Profile::Jit => assert!(!report.compiled.is_empty() || !report.reused_jit.is_empty()),
        }
        let next = live.current_release().inspect(owner).unwrap();
        assert_eq!(start["origin"], next["origin"]);
        assert_eq!(next["registryChecks"][0]["entry"], "edit");
        for i in 0..2 {
            assert_eq!(next["registryChecks"][i]["present"], true);
        }
        let second = live.current_release().inspect(child).unwrap();
        assert_eq!(first["origin"], second["origin"]);
        assert_eq!(first["editableBody"], second["introducedBody"]);
        let package = root.join(format!("{profile:?}"));
        live.executable().republish(&package, &cache).unwrap();
        let full = Executable::load(&package, profile).unwrap();
        assert_eq!(full.release().version(), live.current_release().version());
        assert!(full.report().compiled.is_empty() && full.report().bytecode.is_empty());
        let mut rebuilt = Instance::new(full).unwrap();
        assert_eq!(rebuilt.invoke("offers::value", &[]).unwrap(), 44);
        let restore = rebuilt.current_release().edit(&json!([
            {"revise":owner, "formArgument":2, "body":next["formArguments"][2]["introducedBody"]},
            {"revise":child, "body":second["introducedBody"]}
        ])).unwrap();
        let plan = rebuilt.prepare(restore, Default::default()).unwrap();
        rebuilt.adopt(plan).unwrap();
        assert_eq!(rebuilt.invoke("offers::value", &[]).unwrap(), 17);
    }
    fs::remove_dir_all(root).unwrap();
}
