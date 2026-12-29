mod support;

use faux::{SourceFile, build, run::Session};

fn input(text: &str) -> SourceFile {
    SourceFile { text: text.into(), path: "sample.fx".into(), is_mod: false }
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
