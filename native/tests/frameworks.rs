#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod demo;

use faux_native::delivery::Profile;

#[test]
fn late_presentation_and_clicks_cannot_replace_a_newer_panel() {
    for profile in [Profile::Interpreter, Profile::Jit] {
        demo::delayed_panel(profile).unwrap();
    }
}

#[test]
fn service_changes_on_the_same_connection() {
    for profile in [Profile::Interpreter, Profile::Jit] {
        demo::service(profile).unwrap();
    }
}

#[test]
fn panel_rebuilds_and_rejects_retargeted_input() {
    for profile in [Profile::Interpreter, Profile::Jit] {
        demo::panel(profile).unwrap();
    }
}

#[test]
fn custom_shell_names_keep_their_record_layouts_and_host_signatures() {
    use faux::{SourceFile, build, code::Value, run::Session};
    use faux_native::delivery::{Executable, Instance};
    use faux_pipeline::release::Release;
    use serde_json::json;
    use std::sync::Arc;

    let files = [SourceFile {
        path: "export.fx".into(),
        text: "module std.shell : sim
            struct SaveSlot { id:i32 }
            struct SaveTicket {}
            struct WorldSnapshot { sum:i32 }
            extern fn save_ticket(slot:i32)->i32
            extern fn write_save(value:i32)
            fn snapshot(n:i32)->WorldSnapshot { WorldSnapshot {sum:n*2} }
            fn run()->i32 {
                let ticket = SaveTicket {}
                let slot = SaveSlot {id:5}
                let result = snapshot(save_ticket(slot.id)).sum
                write_save(result)
                result
            }"
        .into(),
        is_mod: false,
    }];
    let mut source = Session::new(
        build(&files).unwrap().code,
        &[("std.shell.save_ticket", |args| {
            let [Value::Int(n)] = args else { return None };
            Some(Value::Int(n + 1))
        })],
    )
    .unwrap();
    assert_eq!(
        source.call("std.shell.run", vec![]).unwrap(),
        Value::Int(12)
    );
    assert_eq!(source.host_requests.len(), 1);
    assert_eq!(source.host_requests[0].name, "std.shell.write_save");
    assert_eq!(source.host_requests[0].args, [Value::Int(12)]);
    let release = Release::compile(&files).unwrap();
    let release = Release::decode(&release.encode().unwrap()).unwrap();
    let revised = release.edit(&json!([{"add":"module bonus : sim
        patch add_bonus on std.shell.save_ticket { around(slot) { next(slot) + 4 } }"}])).unwrap();
    let mut reference = release.instantiate().unwrap();
    reference.set_extern_handler(Some(Arc::new(|name, args| {
        (name == "std.shell::save_ticket").then(|| Ok(json!(args[0].as_i64().unwrap() + 1)))
    })));
    assert_eq!(reference.invoke("std.shell::run", &[]).unwrap(), 12);
    let expected = reference.take_host_requests();
    assert_eq!(
        json!(expected),
        json!([{"call":"std.shell::write_save","args":[12]}])
    );

    let dir = std::env::temp_dir().join(format!("faux-custom-shell-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(release.clone(), Default::default(), &dir, profile).unwrap();
        assert!(executable.report().bytecode.is_empty());
        let mut instance = Instance::new(executable).unwrap();
        instance.set_extern_handler(Some(Arc::new(|name, args| {
            (name == "std.shell::save_ticket").then(|| {
                let [faux_runtime::Value::Word(n)] = args else {
                    panic!("unexpected arguments")
                };
                Ok(faux_runtime::Value::Word(n + 1))
            })
        })));
        assert_eq!(instance.invoke("std.shell::run", &[]).unwrap(), 12);
        assert_eq!(instance.take_json_requests().unwrap(), expected);
        let plan = instance.prepare(revised.clone(), Default::default()).unwrap();
        instance.adopt(plan).unwrap();
        assert_eq!(instance.invoke("std.shell::run", &[]).unwrap(), 20);
        assert_eq!(
            json!(instance.take_json_requests().unwrap()),
            json!([{"call":"std.shell::write_save","args":[20]}])
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
