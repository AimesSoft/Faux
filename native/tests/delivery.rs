use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

const BASE: &str = "module counter : sim
fn step(n: i32) -> i32 { n + 1 }
fn independent(n: i32) -> i32 { n * 3 }";
const A: &str = "module growth : sim
fn scale(x: i32) -> i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const B: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x) + 3 } }";

fn invoke(exe: &Executable, id: &str, n: i32) -> i32 {
    let mut work = exe.session(None).unwrap();
    let meter = FrameMeter {
        budget: 1000,
        fuel: 1000,
    };
    work.invoke(id, &[json!(n)], meter)
        .unwrap()
        .unwrap()
        .unwrap()
        .as_i64()
        .unwrap() as i32
}

#[test]
fn separate_implementations_preserve_nested_clause_and_reuse() {
    let cache = std::env::temp_dir().join(format!("faux-delivery-{}", std::process::id()));
    let release = Release::compile(&[SourceFile {
        path: "c.fx".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let base = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &cache,
            profile,
        )
        .unwrap();
        assert!(base.report().compiled.is_empty() && base.report().bytecode.is_empty());
        let a = base
            .derive(&release.change(&json!([{"add":A}])).unwrap())
            .unwrap();
        let b = a
            .derive(&a.release().change(&json!([{"add":B}])).unwrap())
            .unwrap();
        for (exe, expected) in [(&base, 2), (&a, 4), (&b, 7)] {
            faux_vm::count::start();
            assert_eq!(invoke(exe, "counter::step", 1), expected);
            let stats = faux_vm::count::take();
            if profile == Profile::Jit || expected == 2 {
                assert_eq!(stats.ops, 0);
            } else if stats.native_calls > 0 {
                assert!(stats.ops > 0);
            }
            assert!(exe.report().aot.contains("counter::independent"));
        }
        assert_eq!(invoke(&b, "growth::scale", 2), 4);
        if profile == Profile::Jit {
            assert!(!a.report().compiled.is_empty());
            assert!(!b.report().compiled.is_empty());
            assert!(b.report().reused_jit.contains("growth::scale"));
            assert!(b.report().bytecode.is_empty());
        } else {
            assert!(!a.report().bytecode.is_empty());
            assert!(b.report().compiled.is_empty());
        }
        let rollback = b.prepare(release.clone()).unwrap();
        assert!(rollback.report().compiled.is_empty() && rollback.report().bytecode.is_empty());
        assert_eq!(invoke(&rollback, "counter::step", 1), 2);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn restart_then_edit_a_published_clause_and_make_it_the_new_aot_base() {
    let dir = std::env::temp_dir().join(format!("faux-restart-{}", std::process::id()));
    let cache = dir.join("cache");
    let app = dir.join("app");
    let release = Release::compile(&[SourceFile {
        path: "c.fx".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let base = Executable::build(
        release.clone(),
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &cache,
        Profile::Jit,
    )
    .unwrap();
    base.export(&app).unwrap();
    let original = std::fs::read_dir(&app)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == std::env::consts::DLL_EXTENSION)
        .unwrap();
    let before = std::fs::read(&original).unwrap();
    base.derive(&release.change(&json!([{"add":A}])).unwrap())
        .unwrap()
        .export(&app)
        .unwrap();
    drop(base);
    std::fs::remove_dir_all(&cache).unwrap();
    let a = Executable::load(&app, Profile::Interpreter).unwrap();
    assert_eq!(invoke(&a, "counter::step", 1), 4);
    let b = a
        .derive(&a.release().change(&json!([{"add":B}])).unwrap())
        .unwrap();
    b.export(&app).unwrap();
    assert_eq!(before, std::fs::read(&original).unwrap());
    let b = Executable::load(&app, Profile::Jit).unwrap();
    assert!(!b.report().compiled.is_empty());
    assert_eq!(invoke(&b, "counter::step", 1), 7);
    let reissued = dir.join("new");
    b.republish(&reissued, &cache).unwrap();
    let c = Executable::load(&reissued, Profile::Interpreter).unwrap();
    assert!(c.report().bytecode.is_empty());
    assert_eq!(invoke(&c, "counter::step", 1), 7);
    assert_eq!(
        c.release().inspect("bonus::tip").unwrap()["id"],
        "bonus::tip"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_boundary_counts_exclude_root_and_native_pairs() {
    let dir = std::env::temp_dir().join(format!("faux-cross-{}", std::process::id()));
    let src = "module base : sim
fn target(x:i32)->i32 { x + 1 }
fn other(x:i32)->i32 { x * 3 }
fn outer(x:i32)->i32 { target(x) + 5 }";
    let edit = "module delta : sim
patch call on base.target { around(x) { base.other(x) } }";
    let release = Release::compile(&[SourceFile {
        path: "b.fx".into(),
        text: src.into(),
        is_mod: false,
    }])
    .unwrap();
    for mode in [Profile::Jit, Profile::Interpreter] {
        let base = Executable::build(
            release.clone(),
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            mode,
        )
        .unwrap();
        let changed = base
            .derive(&release.change(&json!([{"add":edit}])).unwrap())
            .unwrap();
        assert!(changed.report().aot.contains("base::outer"));
        faux_vm::count::start();
        assert_eq!(invoke(&changed, "base::outer", 3), 14);
        let stats = faux_vm::count::take();
        let n = u64::from(mode == Profile::Interpreter && stats.native_calls != 0);
        assert_eq!(
            (stats.native_to_vm, stats.vm_to_native),
            (n, n),
            "{stats:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
