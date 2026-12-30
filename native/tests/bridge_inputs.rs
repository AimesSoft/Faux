use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

#[test]
fn borrowed_words_and_general_inputs_agree_with_recompiled_code() {
    let dir = std::env::temp_dir().join(format!("faux-bridge-inputs-{}", std::process::id()));
    let mut src = String::from(
        "module inputs : sim
struct Single { n:i32 }
fn fixed()->i32 { 1 }
fn zero(x:i32)->i32 { fixed() }
fn identity(x:i32)->i32 { 0 }
fn signed(x:i32)->i32 { identity(x) }
fn less(x:i32, y:i32)->bool { false }
fn sign(x:i32)->bool { less(x,0) }
fn choose(flag:bool, x:i32)->i32 { 0 }
fn via_bool(x:i32)->i32 { choose(x < 0, x) }
fn field(r:Single)->i32 { 0 }
fn record(x:i32)->i32 { field(Single {n:x}) }
fn quotient(x:i32)->i32 { 0 }
fn fail(x:i32)->i32 { quotient(x) }
",
    );
    let mut edit = String::from(
        "module change : sim
patch constant on inputs.fixed { replace() { 42 } }
patch pass on inputs.identity { replace(x) { x } }
patch check on inputs.less { replace(x,y) { x < y } }
patch decide on inputs.choose { replace(flag,x) { if flag { x } else { 7 } } }
patch read_field on inputs.field { replace(r) { r.n } }
patch divide on inputs.quotient { replace(x) { var v = x
for i in 0..4 { v = v + 1 }
8 / v } }
",
    );
    let mut cases = vec![
        ("zero".to_owned(), 0, json!(42)),
        ("signed".to_owned(), i32::MIN, json!(i32::MIN)),
        ("signed".to_owned(), i32::MAX, json!(i32::MAX)),
        ("sign".to_owned(), -1, json!(true)),
        ("sign".to_owned(), 0, json!(false)),
        ("via_bool".to_owned(), -45, json!(-45)),
        ("via_bool".to_owned(), 5, json!(7)),
        ("record".to_owned(), -3, json!(-3)),
    ];
    for n in [8, 32, 33, 63, 64, 65] {
        let names = (0..n).map(|i| format!("v{i}")).collect::<Vec<_>>();
        let params = names
            .iter()
            .map(|s| format!("{s}:i32"))
            .collect::<Vec<_>>()
            .join(",");
        let values = (1..n).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        src.push_str(&format!(
            "fn wide{n}({params})->i32 {{ 0 }}\nfn many{n}(x:i32)->i32 {{ wide{n}(x,{values}) }}\n"
        ));
        // 逐项累加，避免把参数宽度与表达式递归深度混在一起。
        let mut body = String::from("var sum = v0\n");
        for (i, name) in names.iter().enumerate().skip(1) {
            body.push_str(&format!("sum = sum + {name} * {i}\n"));
        }
        body.push_str("sum");
        edit.push_str(&format!(
            "patch sum{n} on inputs.wide{n} {{ replace({}) {{ {} }} }}\n",
            names.join(","),
            body
        ));
        cases.push((
            format!("many{n}"),
            -5,
            json!((1..n).map(|i| i * i).sum::<i32>() - 5),
        ));
    }
    let start = Release::compile(&[SourceFile {
        path: "inputs.fox".into(),
        text: src,
        is_mod: false,
    }])
    .unwrap();
    let updated = start.edit(&json!([{"add":edit}])).unwrap();
    let build = |p| {
        Executable::build(
            p,
            serde_json::from_value(json!({"frames":0})).unwrap(),
            &dir,
            Profile::Interpreter,
        )
        .unwrap()
    };
    let full = build(updated.clone());
    let delta = build(start).prepare(updated).unwrap();
    let mut aot = full.session(None).unwrap();
    let mut mixed = delta.session(None).unwrap();
    let meter = || FrameMeter {
        budget: 10000,
        fuel: 10000,
    };
    for (name, x, expected) in cases {
        let name = format!("inputs::{name}");
        assert!(delta.report().aot.contains(&name), "{name}");
        let args = [json!(x)];
        let reference = aot.invoke(&name, &args, meter()).unwrap();
        assert_eq!(reference, Ok(Some(expected)), "{name}");
        faux_vm::count::start();
        let actual = mixed.invoke(&name, &args, meter()).unwrap();
        let stats = faux_vm::count::take();
        assert_eq!(actual, reference, "{name}");
        if faux_vm::count::ENABLED {
            assert_eq!(stats.native_to_vm, 1, "{name}");
        }
    }
    for (x, budget, fuel) in [(-4, 100, 100), (2, 2, 100), (2, 100, 2)] {
        let run = |session: &mut faux_native::aot::AotSession| {
            session
                .invoke(
                    "inputs::fail",
                    &[Value::from(x)],
                    FrameMeter { budget, fuel },
                )
                .unwrap()
        };
        let reference = run(&mut aot);
        assert!(reference.is_err(), "{x} {budget} {fuel} {reference:?}");
        assert_eq!(run(&mut mixed), reference);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
