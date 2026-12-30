use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

const HOST: &str = "module bill : sim
var seen:i32 = 0
fn full(n:i32)->i32 { n+1 }
fn charge(n:i32)->i32 { #sum full(n) }
fn tracked(n:i32)->i32 {
    seen=0
    let total=charge(n)
    100*total+seen
}";
const NOTES: &str = "module notes : sim
fn offset(n:i32)->i32 { n*2 }
patch line on bill.charge at #sum { after(value) { bill.seen += #cost offset(value) } }
patch total on bill.charge { after(value) { bill.seen += value } }";
const ADJUST: &str = "module extra : sim
patch adjust on notes.line at #cost { around(n) { next(n)+host.value } }";

#[test]
fn nested_advice_observes_the_completed_value_and_keeps_its_lexical_scope() {
    let host = SourceFile {
        text: HOST.into(),
        path: "absent/bill.fox".into(),
        is_mod: false,
    };
    let base = Release::compile(&[host]).unwrap();
    let first = base.edit(&json!([{"add":NOTES}])).unwrap();
    let nested = first.edit(&json!([{"add":ADJUST}])).unwrap();
    let nested = Release::decode(&nested.encode().unwrap()).unwrap();
    let failing=nested.edit(&json!([{"revise":"notes::line","body":"{ bill.seen += #cost offset(value) / (value-5) }"}])).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-after-result-{}", std::process::id()));
    let script = || serde_json::from_value(json!({"frames":0})).unwrap();
    let mut full = Instance::new(
        Executable::build(nested.clone(), script(), &dir, Profile::default()).unwrap(),
    )
    .unwrap();
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe = Executable::build(base.clone(), script(), &dir, profile).unwrap();
        let mut instance = Instance::new(exe).unwrap();
        let args = [json!(3)];
        assert_eq!(instance.invoke("bill::tracked", &args).unwrap(), 400);
        for (program, expected) in [(&first, 412), (&nested, 416)] {
            let plan = instance
                .prepare(program.clone(), Default::default())
                .unwrap();
            instance.adopt(plan).unwrap();
            assert_eq!(instance.invoke("bill::tracked", &args).unwrap(), expected);
            assert_eq!(instance.invoke("bill::charge", &args).unwrap(), 4);
        }
        for n in [-9, 0, 3, 17] {
            let args = [json!(n)];
            let value = instance.invoke("bill::tracked", &args).unwrap();
            assert_eq!(value, 104 * (n + 1));
            assert_eq!(value, full.invoke("bill::tracked", &args).unwrap());
        }
        let plan = instance
            .prepare(failing.clone(), Default::default())
            .unwrap();
        instance.adopt(plan).unwrap();
        let previous = instance.snapshot().resources;
        assert!(instance.invoke("bill::tracked", &[json!(4)]).is_err());
        assert_eq!(previous, instance.snapshot().resources);
        assert_eq!(instance.invoke("bill::tracked", &[json!(5)]).unwrap(), 624);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_late_ordering_constraint_can_reorder_existing_layers_without_running_its_own_body() {
    let host = SourceFile {
        text: "module bill : sim
fn charge(n:i32)->i32 { n+1 }
fn sibling(n:i32)->i32 { n-1 }"
            .into(),
        path: "absent/bill.fox".into(),
        is_mod: false,
    };
    let fee = "module tax : sim
patch fee on bill.charge { order after optional tariff.all
map(v) { v+5 } }";
    let scale = "module scale : sim
patch double on bill.charge { map(v) { v*2 } }";
    let tariff = "module tariff : sim
const active:bool=false
patch all when active on bill.charge { map(v) { v*3 }, map(v) { v*4 } }";
    let base = Release::compile(&[host])
        .unwrap()
        .edit(&json!([{"add":fee},{"add":scale}]))
        .unwrap();
    let installed = base.edit(&json!([{"add":tariff}])).unwrap();
    let active = installed
        .edit(&json!([{"revise":"tariff::active","body":"{ true }"}]))
        .unwrap();
    let absent = active.remove(&["tariff"]).unwrap();
    let dir = std::env::temp_dir().join(format!("faux-order-change-{}", std::process::id()));
    let code = dir.join("code");
    let app = dir.join("app");
    let build = |release: Release| {
        Executable::build_program(release, Default::default(), &code, Profile::default()).unwrap()
    };
    build(base).export(&app).unwrap();
    std::fs::remove_dir_all(&code).unwrap();
    let mut instances = [Profile::Jit, Profile::Interpreter]
        .map(|profile| Instance::new(Executable::load(&app, profile).unwrap()).unwrap());
    let name = "bill::charge";
    for instance in &mut instances {
        let report = instance.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(instance.invoke(name, &[json!(1)]).unwrap(), 9);
    }
    for (release, expected) in [(installed, 14), (active, 168), (absent, 9)] {
        let again = Release::decode(&release.encode().unwrap()).unwrap();
        let mut reference = again.instantiate().unwrap();
        let mut full = Instance::new(build(again)).unwrap();
        let report = full.executable().report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        for instance in &mut instances {
            let plan = instance
                .prepare(release.clone(), Default::default())
                .unwrap();
            instance.adopt(plan).unwrap();
            let report = instance.executable().report();
            assert!(report.aot.contains("bill::sibling"));
            if expected == 9 {
                assert!(
                    report.compiled.is_empty()
                        && report.bytecode.is_empty()
                        && report.reused_jit.is_empty()
                );
            } else {
                match report.profile {
                    Profile::Interpreter => assert!(report.bytecode.contains_key(name)),
                    Profile::Jit if expected == 14 => assert!(report.compiled.contains(name)),
                    Profile::Jit => {
                        // 外层 double 保留上一步生成的入口，新通知只改其下游。
                        assert!(report.reused_jit.contains(name));
                        assert!(report.compiled.contains("bill::charge#layer1"));
                    }
                }
            }
            for n in [-3, 0, 1, 13] {
                let args = [json!(n)];
                let value = instance.invoke(name, &args).unwrap();
                if n == 1 {
                    assert_eq!(value, expected);
                }
                assert_eq!(value, reference.invoke(name, &args).unwrap());
                assert_eq!(value, full.invoke(name, &args).unwrap());
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
