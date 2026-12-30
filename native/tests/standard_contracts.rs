use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::sync::Arc;

#[test]
fn a_standard_spelling_keeps_its_declared_callback_and_layer_across_adoption() {
    let files = [SourceFile {
        path: "core.fox".into(),
        text: r#"module std.core : sim
            var n:i32=0
            extern fn text_len(line:Text)->i32 touches n
            extern fn print(line:Text) pure
            extern fn max<U>(x:U,y:U)->U pure
            fn run()->i32 {
                print("hello")
                max(text_len("abc"), 2)
            }"#
        .into(),
        is_mod: false,
    }];
    let base = Release::decode(&Release::compile(&files).unwrap().encode().unwrap()).unwrap();
    let changed = base
        .edit(&json!([{"add":"module update : sim
        patch adjust on std.core.text_len { around(line) { next(line) + 5 } }"}]))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("faux-standard-contracts-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        assert!(executable.report().bytecode.is_empty());
        let mut live = Instance::new(executable).unwrap();
        live.set_extern_handler(Some(Arc::new(|name, _| {
            (name == "std.core::text_len").then(|| Ok(faux_runtime::Value::Word(71)))
        })));
        let compare = |live: &mut Instance, release: &Release, expected| {
            let mut reference = release.instantiate().unwrap();
            reference.set_extern_handler(Some(Arc::new(|name, _| {
                (name == "std.core::text_len").then(|| Ok(json!(71)))
            })));
            let value = reference.invoke("std.core::run", &[]).unwrap();
            assert_eq!(value, expected);
            assert_eq!(live.invoke("std.core::run", &[]).unwrap(), value);
            let requests = reference.take_host_requests();
            assert_eq!(
                json!(requests),
                json!([{"call":"std.core::print","args":["hello"]}])
            );
            assert_eq!(live.take_json_requests().unwrap(), requests);
            assert!(live.take_output().is_empty());
        };
        compare(&mut live, &base, 71);
        let plan = live.prepare(changed.clone(), Default::default()).unwrap();
        live.adopt(plan).unwrap();
        compare(&mut live, &changed, 76);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
