mod support;

use faux::{SourceFile, build, run::Session};

fn input(text: &str) -> SourceFile {
    SourceFile { text: text.into(), path: "sample.fox".into(), is_mod: false }
}

#[test]
fn imported_forms_register_functions_and_filter_absent_ids() {
    let files = [
        input("module api : sim
struct Group { priority: i32 }
registry Groups: Group
form group for Groups { rank: priority }
struct Command { run: escaping sim fn(i32) -> i32, group: Id<Groups>, deps: [Id<Commands>] }
registry Commands: Command
form command for Commands { body: run, in: group, needs: deps }"),
        input("module commands : sim
use api.{group, command}
group edit rank 42
command repeat(x: i32) -> i32 in edit needs optional missing, other { x * 2 }
command other(x: i32) -> i32 in edit { x }
fn apply() -> i32 {
    if let key = api.Commands.repeat? {
        if let absent = api.Commands.missing? { return 0 }
        return api.Commands[key].run(3)
    }
    0
}"),
    ];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    let result = session.call("commands.apply", vec![]).unwrap();
    assert_eq!(session.value_json(&result), "6");
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Commands"]["repeat"]["deps"], serde_json::json!(["other"]));
}

#[test]
fn scheduling_consumes_the_same_records_with_and_without_forms() {
    let files = [support::runner(), input("module app : sim
use std.game.*
var result: i32 = 0
define Phases.p = Phase { before: [], after: [] }
system second in p after first { result *= 2 }
fn first() { result += 3 }
define Systems.first = System { run: first, phase: Phases.p, before: [], after: [] }")];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert!(session.step(vec![]));
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"]["result"], 6);
}

#[test]
fn game_names_are_not_reserved() {
    let file = input("module app : sim
struct Entity { component: i32, resource: i32 }
var world: Entity = default
fn events<const N: i32>() -> i32 { N }
fn system(phase: i32, event: i32) { world.component = phase + event + events::<1>() }");
    build(&[file]).unwrap();
    for word in ["component", "resource", "event", "system", "phase"] {
        assert!(build(&[input(&format!("module app : sim\n{word} X {{}}"))]).is_err());
    }
}

#[test]
fn ordinary_methods_with_column_names_require_constant_arguments() {
    let app = "module app : sim
struct Lens { n:i32 }
fn Lens.has<const N:i32>(self:Lens, x:i32) -> i32 { self.n + x + N }
fn Lens.remove<const N:i32>(self:Lens, x:i32) -> i32 { self.n - x - N }
fn query1<const N:i32>(x:i32) -> [i32] { [x+N] }
fn read<const K:i32>(x:i32)->i32 {
    let lens = Lens { n:x }
    var total = 0
    for n in query1::<K>(x) { total += n }
    total + lens.has::<K>(2) + lens.remove::<-1>(1)
}
fn run() -> i32 { read::<3>(6) }";
    for mut files in [vec![input(app)], vec![support::runner(), input(app)]] {
        let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
        assert_eq!(session.call("app.run", vec![]).unwrap(), faux::code::Value::Int(26));
        faux::emit_artifacts(&files).unwrap();
        for method in ["has", "remove"] {
            for arg in ["x", "Lens", "true", "lens.n"] {
                files.last_mut().unwrap().text = app.replace("has::<K>", &format!("{method}::<{arg}>"));
                let errors = faux::emit_artifacts(&files).unwrap_err();
                assert!(errors.join(" ").contains("常量实参必须"), "{method}::<{arg}> {errors:?}");
            }
        }
    }
}

#[test]
fn direct_system_entries_require_concrete_function_values() {
    for declaration in [
        "fn work<T>() {}",
        "fn work<const N:i32>() { total += N }",
        "task work() { total += 1 }",
        "action work() { total += 1 }",
    ] {
        let files = [
            support::runner(),
            input(&format!("module example : sim
                use std.game.*
                phase tick
                var total:i32 = 0
                {declaration}
                define Systems.work = System {{ run:work, phase:Phases.tick, before:[], after:[] }}")),
        ];
        let err = build(&files).err().unwrap().join(" ");
        assert!(err.contains("非泛型"), "{declaration}: {err}");
        let err = faux::emit_artifacts(&files).unwrap_err().join(" ");
        assert!(err.contains("非泛型"), "{declaration}: {err}");
    }
}

#[test]
fn optional_form_arguments_use_the_registry_of_each_named_definition() {
    for (import, table) in [
        ("use route.api.*", "Routes"),
        ("use route.api.Routes", "Routes"),
        ("use route.api.{Routes}", "Routes"),
        ("use route.api", "api.Routes"),
        ("", "route.api.Routes"),
    ] {
        let files = [
            input("module route.api : sim
                struct Route {}
                registry Routes: Route"),
            input(&format!("module provider : sim
                {import}
                define {table}.first = route.api.Route {{}}")),
            input(&format!("module library : sim
                {import}
                struct Item {{ deps:[Id<{table}>] }}
                registry Items: Item
                form item for Items {{ needs:deps }}")),
            input("module client : sim
                use library.item
                use route.api
                item a needs optional absent, optional first
                item b needs optional api.Routes.first"),
        ];
        let session = Session::new(build(&files).unwrap().code, &[]).unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
        for key in ["a", "b"] {
            assert_eq!(snapshot["registries"]["Items"][key]["deps"],
                       serde_json::json!(["first"]), "{import}: {key}");
        }
        faux::emit_artifacts(&files).unwrap();
    }
}

#[test]
fn optional_system_order_sees_an_entry_defined_through_an_import() {
    let files = [
        support::runner(),
        input("module app : sim
            use std.game.*
            phase tick
            var total:i32 = 1
            system second in tick after optional first { total *= 2 }
            fn first() { total += 3 }
            define Systems.first = System { phase:Phases.tick, run:first, before:[], after:[] }"),
    ];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert!(session.step(vec![]));
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"]["total"], 8);
}

#[test]
fn table_record_form_and_contributor_can_be_declared_in_separate_modules() {
    let files = [
        input("module shape : sim\nstruct Entry { deps:[Id<api.Items>] }"),
        input("module api : sim\nuse shape.Entry\nregistry Items:Entry"),
        input("module ui : sim\nuse api.{Items}\nform command for Items { after:deps }"),
        input("module api.Items : sim
            struct Route { n:i32 }
            registry Routes:Route
            form route for Routes { rank:n }
            route absent rank 3"),
        input("module menu : sim
            use ui.command
            command checkout after optional login, optional absent
            define api.Items.login = shape.Entry { deps:[] }"),
    ];
    let source = Session::new(build(&files).unwrap().code, &[]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&source.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Items"]["checkout"]["deps"], serde_json::json!(["login"]));
    faux::emit_artifacts(&files).unwrap();
}

#[test]
fn orders_can_name_the_module_that_explicitly_contributed_an_entry() {
    let files = [
        support::runner(),
        input("module app : sim
            use std.game.*
            phase tick
            var total:i32 = 1
            system second in tick after optional provider.first { total *= 2 }"),
        input("module provider : sim
            use std.game.*
            use app.tick
            fn first() { app.total += 3 }
            define Systems.first = System { phase:Phases.tick, run:first, before:[], after:[] }"),
    ];
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert!(session.step(vec![]));
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["resources"]["total"], 8);
}

#[test]
fn optional_entry_checks_precede_filtering_and_never_evaluate_a_dynamic_expression() {
    let library = "module catalog : sim
        struct Item { needs:[Id<Items>] }
        registry Items:Item
        registry Other:Item
        form item for Items { after:needs }
        define Items.first = Item {needs:[]}
        fn get()->Id<Items>{ Items.first }";
    for arg in ["Other.missing", "catalog.Other.first", "get()"] {
        let files = [input(&format!("{library}\nitem second after optional {arg}"))];
        for errors in [build(&files).err().unwrap(), faux::emit_artifacts(&files).unwrap_err()] {
            assert!(errors.join(" ").contains("optional"), "{arg}: {errors:?}");
        }
    }
    let files = [input(&format!("{library}\nitem second after get(), optional missing"))];
    let session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Items"]["second"]["needs"], serde_json::json!(["first"]));
}

#[test]
fn a_contributor_path_selects_the_registered_id_even_without_a_matching_function() {
    let files = [
        input("module catalog : sim
            struct Item { needs:[Id<Items>] }
            registry Items:Item
            form item for Items { after:needs }"),
        input("module routes.london : sim
            use catalog.item
            item first"),
        input("module routes.paris : sim
            define catalog.Items.other = catalog.Item { needs:[] }"),
        input("module sales : sim
            use catalog.item
            use routes.london
            use routes.paris
            item order after optional london.first, optional routes.london.first, optional paris.first, paris.other"),
    ];
    let session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Items"]["order"]["needs"], serde_json::json!(["first", "first", "other"]));
    faux::emit_artifacts(&files).unwrap();
}
