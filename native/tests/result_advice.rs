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
        path: "absent/bill.fx".into(),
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
