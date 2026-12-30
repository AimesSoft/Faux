use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;
use std::fs;

#[test]
fn a_distributed_program_can_revise_and_patch_another_modules_internal_rule() {
    let files = faux::library::complete(
        [
            include_str!("../../examples/evolving/quote.fox"),
            include_str!("../../examples/evolving/reprice.fox"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, text)| SourceFile {
            path: format!("absent/{index}.fox"),
            text: text.into(),
            is_mod: index > 0,
        })
        .collect(),
    );
    let release = Release::compile(&files).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-visibility-{}", std::process::id()));
    let code = dir.join("code");
    let app = dir.join("app");
    Executable::build_program(release, Default::default(), &code, Profile::default())
        .unwrap()
        .export(&app)
        .unwrap();
    fs::remove_dir_all(code).unwrap();
    let mut rebuilt = None;
    for profile in [Profile::Interpreter, Profile::Jit] {
        let executable = Executable::load(&app, profile).unwrap();
        assert!(executable.report().compiled.is_empty() && executable.report().bytecode.is_empty());
        let mut instance = Instance::new(executable).unwrap();
        let private = "quote::adjust";
        assert!(instance.invoke(private, &[json!(1)]).is_err());
        assert!(instance.begin("callback").unwrap().submit(private).is_err());
        assert_eq!(instance.invoke("reprice::visibility", &[]).unwrap(), "true");
        assert_eq!(
            instance.invoke("reprice::indirect", &[json!(1)]).unwrap(),
            2
        );
        for (entry, value) in [("reprice::update", 2), ("reprice::bonus", 3)] {
            assert_eq!(instance.invoke(entry, &[]).unwrap(), value);
            assert_eq!(instance.invoke("reprice::status", &[]).unwrap(), "Adopted");
            let report = instance.executable().report();
            assert!(report.aot.contains("reprice::status"));
            match profile {
                Profile::Jit => assert!(report.compiled.contains(private)),
                Profile::Interpreter => assert!(report.bytecode.contains_key(private)),
            }
        }
        let current = instance.current_release();
        let (reference, full) = rebuilt.get_or_insert_with(|| {
            let release = Release::decode(&current.encode().unwrap()).unwrap();
            let baseline = release.instantiate().unwrap();
            let exe = Executable::build_program(
                release,
                Default::default(),
                &dir.join("rebuilt"),
                Profile::default(),
            )
            .unwrap();
            exe.export(&dir.join("reissued")).unwrap();
            let loaded = Executable::load(&dir.join("reissued"), Profile::default()).unwrap();
            assert!(loaded.report().compiled.is_empty() && loaded.report().bytecode.is_empty());
            (baseline, Instance::new(loaded).unwrap())
        });
        assert_eq!(current.version(), full.current_release().version());
        assert!(full.invoke(private, &[json!(1)]).is_err());
        for n in [-3, 0, 1, 12] {
            for name in ["quote::total", "reprice::indirect"] {
                let args = [json!(n)];
                assert_eq!(reference.invoke(name, &args).unwrap(), n + 6);
                assert_eq!(full.invoke(name, &args).unwrap(), n + 6);
                assert_eq!(instance.invoke(name, &args).unwrap(), n + 6);
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
