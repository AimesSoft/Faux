//! 普通表现模块的入口不能依赖是否同时注册了系统。

#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_exec::{abi::Domain, model::Fault, reference::FrameMeter};
use faux_native::{
    aot::compile_image,
    bundle::StaticBundle,
    delivery::{Executable, Profile},
};
use faux_pipeline::{Script, release::Release};
use serde_json::json;
use std::{fs, rc::Rc};

fn release(scheduled: bool) -> Release {
    let mut sources = vec![SourceFile {
        path: "stock.fox".into(),
        text: "module stock : sim
            var count: i32 = 4
            fn add(n: i32) -> i32 { count += n; count }"
            .into(),
        is_mod: false,
    }];
    let schedule = if scheduled {
        sources.push(support::runner());
        "use std.game.*
         phase refresh
         system paint in refresh { display(count) }"
    } else {
        ""
    };
    sources.push(SourceFile {
        path: "panel.fox".into(),
        text: format!(
            "module output.panel : view
            use stock.*
            {schedule}
            extern fn display(value: i32)
            fn amount(n: i32) -> i32 {{ count + n }}
            fn draw(n: i32) -> i32 {{
                let value = amount(n)
                display(value)
                value / n
            }}"
        ),
        is_mod: false,
    });
    sources.push(SourceFile {
        path: "service.fox".into(),
        text: "module service : sim
            fn summary(n: i32) -> i32 { output.panel.amount(n) }"
            .into(),
        is_mod: false,
    });
    Release::compile(&sources).unwrap()
}

fn check(exe: &Executable, answer: i32) {
    let meter = || FrameMeter {
        budget: 4096,
        fuel: 4096,
    };
    let mut work = exe.session(None).unwrap();
    let draw = "output.panel::draw";
    assert_eq!(
        work.invoke("stock::add", &[json!(2)], meter())
            .unwrap()
            .unwrap(),
        Some(json!(6))
    );
    let fault = work
        .invoke(draw, &[json!(0)], meter())
        .unwrap()
        .unwrap_err();
    assert_eq!(
        (fault.kind, fault.frame, fault.segment),
        (Fault::DivideZero, 0, 0)
    );
    assert!(work.host_requests.is_empty());
    assert_eq!(
        work.invoke(draw, &[json!(2)], meter()).unwrap().unwrap(),
        Some(json!(answer))
    );
    assert_eq!(work.host_requests.len(), 1);
    assert_eq!(work.host_requests[0].call, "output.panel::display");
    assert_eq!(
        work.host_requests[0].args,
        [faux_runtime::Value::Word((2 * answer) as u64)]
    );
    assert_eq!(work.frame(), 0);
    assert_eq!(work.snapshot().resources["stock::count"], 6);
    assert_eq!(
        work.invoke("service::summary", &[json!(2)], meter())
            .unwrap()
            .unwrap(),
        Some(json!(2 * answer))
    );
    assert_eq!(
        work.invoke("stock::add", &[json!(3)], meter())
            .unwrap()
            .unwrap(),
        Some(json!(9))
    );
    let mut entries = exe
        .plan()
        .entries
        .iter()
        .filter(|(key, _)| key.region == draw);
    assert_eq!(entries.next().unwrap().0.domain, Domain::View);
    assert!(entries.next().is_none());

    let mut mixed = exe.mixed_session().unwrap();
    let entry = mixed.link(draw).unwrap();
    assert!(entry.view_only());
    let mut budget = meter();
    let mut sim = mixed.begin(0, vec![], &mut budget).unwrap();
    assert!(
        sim.enter_values(&entry, &[json!(2)], None)
            .err()
            .unwrap()
            .contains("只读表现段")
    );
}

fn exercise(scheduled: bool) {
    let cache = std::env::temp_dir().join(format!("faux-view-{scheduled}-{}", std::process::id()));
    let base = release(scheduled);
    let change = base
        .change(&json!([{"add":"module tweak : view
        patch extra on output.panel.amount { around(n) { next(n) + 4 } }"}]))
        .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        faux_vm::count::start();
        check(&exe, 4);
        assert_eq!(faux_vm::count::take().ops, 0);
        let next = exe.derive(&change).unwrap();
        faux_vm::count::start();
        check(&next, 6);
        if profile == Profile::Jit {
            assert!(next.report().bytecode.is_empty());
            assert_eq!(faux_vm::count::take().ops, 0);
        } else {
            assert!(!next.report().bytecode.is_empty());
            faux_vm::count::take();
        }
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn independent_view_in_module_with_a_system() {
    exercise(true);
}

#[test]
fn independent_view_in_module_without_a_system() {
    exercise(false);
}

#[test]
fn world_free_gpu_declaration_keeps_its_domain_on_cpu() {
    let cache = std::env::temp_dir().join(format!("faux-domain-gpu-{}", std::process::id()));
    let base = Release::compile(&[SourceFile {
        path: "shader.fox".into(),
        text: "module shader : gpu
            fn shade(n: i32) -> i32 { n * 3 }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"add":"module brighten : gpu
        patch extra on shader.shade { around(n) { next(n) + 2 } }"}]))
        .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let next = exe.derive(&change).unwrap();
        for (current, expected) in [(&exe, 9), (&next, 11)] {
            let (key, _) = current
                .plan()
                .entries
                .iter()
                .find(|(key, _)| key.region == "shader::shade")
                .unwrap();
            assert_eq!(key.domain, Domain::Gpu);
            let mut work = current.session(None).unwrap();
            let meter = FrameMeter {
                budget: 4096,
                fuel: 4096,
            };
            assert_eq!(
                work.invoke("shader::shade", &[json!(3)], meter)
                    .unwrap()
                    .unwrap(),
                Some(json!(expected))
            );
        }
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn old_static_catalog_without_view_systems_reuses_signed_code() {
    let cache = std::env::temp_dir().join(format!("faux-old-view-{}", std::process::id()));
    let base = release(false);
    let script: Script = serde_json::from_value(json!({"frames":0})).unwrap();
    let loaded = base.load(&script).unwrap();
    let mut domains = loaded.execution_domains();
    domains.insert("output.panel".into(), Domain::Sim);
    let (catalog, image) = StaticBundle::build(&loaded, None, &domains).unwrap();
    let exports = catalog
        .symbols()
        .iter()
        .filter_map(|name| name.strip_prefix("region")?.parse().ok())
        .collect::<Vec<_>>();
    let library = compile_image(&image, &cache, &exports, true)
        .unwrap()
        .library;
    let exe =
        unsafe { Executable::linked(base, script, catalog, Rc::into_inner(library).unwrap()) }
            .unwrap();
    assert!(exe.report().bytecode.is_empty() && exe.report().compiled.is_empty());
    check(&exe, 4);
    drop(exe);
    fs::remove_dir_all(cache).unwrap();
}
