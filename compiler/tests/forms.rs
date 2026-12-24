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
