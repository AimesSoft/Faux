#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod demo;

use faux_native::delivery::Profile;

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
fn edited_column_checks_evaluate_the_receiver_once_and_treat_stale_entities_as_missing() {
    use faux::{SourceFile, code::Value, library, run::Session};
    use faux_native::delivery::{Executable, Instance};
    use faux_pipeline::release::Release;
    use serde_json::json;

    let sources = |body: &str| {
        library::complete(vec![
            SourceFile {
                path: "std/game.fx".into(),
                text: include_str!("../../std/game.fx").into(),
                is_mod: false,
            },
            SourceFile {
                path: "sales.fx".into(),
                is_mod: false,
                text: format!(
                    r#"module sales : sim
                use std.game
                struct Entity {{ n:i32 }}
                fn Entity.has(self:Entity)->bool pure {{ self.n > 0 }}
                struct Cost {{ n:i32 }}
                impl game.Component for Cost {{}}
                var probes:i32 = 0
                fn sample(id:game.Entity)->game.Entity touches probes {{ probes += 1; id }}
                fn present(id:game.Entity)->bool touches probes,Cost {body}
                fn run()->i32 {{
                    let row = Entity {{ n:7 }}
                    if not row.has() {{ return -1 }}
                    let id = game.spawn()
                    if present(id) {{ return -2 }}
                    id.add(Cost {{ n:2 }})
                    if not present(id) {{ return -3 }}
                    id.remove::<Cost>()
                    if present(id) {{ return -4 }}
                    id.add(Cost {{ n:4 }})
                    game.destroy(id)
                    if present(id) {{ return -5 }}
                    probes
                }}"#
                ),
            },
        ])
    };
    let body = "{ sample(id).has::<Cost>() }";
    let mut legacy = Session::new(faux::build(&sources(body)).unwrap().code, &[]).unwrap();
    assert_eq!(legacy.call("sales.run", vec![]).unwrap(), Value::Int(4));
    let base = Release::compile(&sources("{ false }")).unwrap();
    let edited = base
        .edit(&json!([{"revise":"sales::present", "body":body}]))
        .unwrap();
    let next = Release::decode(&edited.encode().unwrap()).unwrap();
    let mut reference = next.instantiate().unwrap();
    let cache = std::env::temp_dir().join(format!("faux-optional-column-{}", std::process::id()));
    let build = |program, profile| {
        Instance::new(
            Executable::build_program(program, Default::default(), &cache, profile).unwrap(),
        )
        .unwrap()
    };
    let mut full = build(next.clone(), Profile::Interpreter);
    let mut changed = [Profile::Interpreter, Profile::Jit].map(|profile| {
        let mut instance = build(base.clone(), profile);
        let plan = instance.prepare(next.clone(), Default::default()).unwrap();
        match profile {
            Profile::Interpreter => assert!(plan.report().bytecode.contains_key("sales::present")),
            Profile::Jit => assert!(plan.report().compiled.contains("sales::present")),
        }
        instance.adopt(plan).unwrap();
        instance
    });
    for expected in [4, 8] {
        assert_eq!(reference.invoke("sales::run", &[]).unwrap(), expected);
        assert_eq!(full.invoke("sales::run", &[]).unwrap(), expected);
        for live in &mut changed {
            assert_eq!(live.invoke("sales::run", &[]).unwrap(), expected);
            assert_eq!(live.snapshot().entities, full.snapshot().entities);
        }
    }
    std::fs::remove_dir_all(cache).unwrap();
}
