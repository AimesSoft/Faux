use faux_vm::compile_text;
use serde_json::{Value, json};

#[test]
fn rejects_before_session_binding() {
    let code = compile_text(include_str!("../loads/fields.exec")).unwrap();
    for (pc, op) in [
        (7, json!({"Less":[0,99999,0]})),
        (9, json!({"Jump":9})),
        (8, json!({"Jump":99999})),
        (1, json!({"Return":0})),
    ] {
        let mut image: Value = serde_json::from_slice(&code.bytes()).unwrap();
        let function = image["funcs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|func| func["name"] == "tick")
            .unwrap();
        function["ops"][pc] = op;
        assert!(
            code.check_cache(&serde_json::to_vec(&image).unwrap())
                .is_err()
        )
    }
    let mut image: Value = serde_json::from_slice(&code.bytes()).unwrap();
    let func = image["funcs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|func| func["name"] == "tick")
        .unwrap();
    func["direct"][9] = json!(999);
    assert!(
        code.check_cache(&serde_json::to_vec(&image).unwrap())
            .is_err()
    );
}

#[test]
fn load_all() {
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/loads")).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        let code = compile_text(&text).unwrap();
        code.check_cache(&code.bytes()).unwrap()
    }
}

#[test]
fn fused_exits() {
    for (name, source, before, after, expected) in [
        (
            "字段",
            include_str!("../loads/fields.exec"),
            "Int [\"one\", 1]\ntick.1",
            "Int [\"one\", 2147483647]\ntick.1",
            "tick.14:0",
        ),
        (
            "数组",
            include_str!("../loads/array.exec"),
            "MulImm [\"a\", \"a\", 3]",
            "MulImm [\"a\", \"a\", 2147483647]",
            "tick.25:0",
        ),
        (
            "调用",
            include_str!("../loads/calls.exec"),
            "Int [\"three\", 3]",
            "Int [\"three\", 2147483647]",
            "mix.2:0",
        ),
    ] {
        assert!(source.contains(before));
        let code = compile_text(&source.replace(before, after)).unwrap();
        let fast = code.batch::<true>(1).unwrap_err();
        assert_eq!(fast, code.batch::<false>(1).unwrap_err());
        assert_eq!(fast.site.to_string(), expected, "{name}")
    }
}

#[test]
fn layer_metering() {
    let text = include_str!("../loads/patch3.exec");
    let (header, body) = text.split_once('\n').unwrap();
    let mut config: Value = serde_json::from_str(header).unwrap();
    for budget in 0..16 {
        for fuel in 0..5 {
            config["budget"] = json!(budget);
            config["fuel"] = json!(fuel);
            let code = compile_text(&format!("{config}\n{body}")).unwrap();
            assert_eq!(
                code.batch::<true>(1).unwrap_err(),
                code.batch::<false>(1).unwrap_err()
            )
        }
    }
}
