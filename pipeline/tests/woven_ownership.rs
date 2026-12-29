use faux::{SourceFile, code::Value};
use faux_pipeline::release::Release;
use serde_json::json;

const HOST: &str = "module jobs : sim
fn apply(n:own i32)->i32 { n+1 }
fn run(n:i32)->i32 { let x=n; #charge apply(move x) }";

fn sources(texts: &[&str]) -> Vec<SourceFile> {
    texts
        .iter()
        .enumerate()
        .map(|(i, s)| SourceFile {
            text: s.to_string(),
            path: format!("{i}.fx"),
            is_mod: i > 0,
        })
        .collect()
}

fn compare(texts: &[&str], expected: i32) {
    let files = sources(texts);
    let mut source = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        source.call("jobs.run", vec![Value::Int(1)]).unwrap(),
        Value::Int(expected.into())
    );
    let compiled = Release::compile(&files).unwrap();
    let restored = Release::decode(&compiled.encode().unwrap()).unwrap();
    let mut instance = restored.instantiate().unwrap();
    assert_eq!(instance.invoke("jobs::run", &[json!(1)]).unwrap(), expected);
}

#[test]
fn replacements_can_transfer_fresh_expressions_or_local_values_without_moving_the_input() {
    let host = format!(
        "{HOST}
        fn charge(f:fn(own i32)->i32)->i32 {{ #direct f(move 5) }}"
    );
    let host = host.replace(
        "#charge apply(move x)",
        "#charge apply(move x)+100*charge(fn(i:own i32){i+4})",
    );
    for target in ["jobs.apply", "jobs.run at #charge"] {
        let patch = format!(
            "module price : sim
            fn inc(n:i32)->i32 {{ n+1 }}
            patch adjust on {target} {{ around(x) {{
                let value=inc(x)
                next(move value)+next(move 7)+x
            }} }}"
        );
        compare(&[&host, &patch], 912);
        let second="module finance : sim
            patch second on jobs.charge at #direct { around(incoming){next(move (incoming+1))+incoming} }";
        compare(&[&host, &patch, second], 1512);
    }
}
