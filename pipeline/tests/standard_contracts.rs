use faux::{SourceFile, build, code::Value, run::Session};
use faux_pipeline::release::Release;
use serde_json::json;
use std::sync::Arc;

fn file(module: &str, body: &str) -> SourceFile {
    SourceFile {
        path: format!("{module}.fox"),
        text: format!("module {module} : sim\n{body}"),
        is_mod: false,
    }
}

#[test]
fn only_declared_standard_signatures_use_runtime_implementations() {
    for (module, name, declaration, call, expected) in [
        (
            "std.core",
            "text_len",
            "text_len(x:Text)->i32",
            "text_len(\"abc\")",
            71,
        ),
        (
            "std.core",
            "text_len",
            "text_len(x:Text)->i32 touches n",
            "text_len(\"abc\")",
            71,
        ),
        (
            "std.core",
            "text_len",
            "text_len(x:Text)->i32 pure",
            "text_len(\"abc\")",
            3,
        ),
        (
            "std.core",
            "text_len",
            "text_len(x:Text)->i64 pure",
            "text_len(\"abc\")",
            71,
        ),
        (
            "std.core",
            "max",
            "max<Number>(a:Number,b:Number)->Number pure",
            "max(8, 2)",
            8,
        ),
        (
            "std.core",
            "max",
            "max(a:i32,b:i32)->i32 pure",
            "max(8, 2)",
            71,
        ),
        (
            "std.core",
            "Array.pop",
            "Array.pop(self:[i32])->i32 pure",
            "let xs:[i32]=[5]; xs.pop()",
            71,
        ),
        (
            "std.bits",
            "fix_to_bits",
            "fix_to_bits(x:fix)->i64",
            "fix_to_bits(1.0)",
            71,
        ),
        (
            "std.bits",
            "fix_to_bits",
            "fix_to_bits(x:fix)->i32 pure",
            "fix_to_bits(1.0)",
            71,
        ),
        (
            "std.bits",
            "bit_and",
            "bit_and<T>(a:T,b:T)->T pure",
            "bit_and(1,7)",
            71,
        ),
    ] {
        let ty = if declaration.contains("->i64") {
            "i64"
        } else {
            "i32"
        };
        let files = [file(
            module,
            &format!("var n:i32=0\nextern fn {declaration}\nfn run()->{ty} {{ {call} }}"),
        )];
        let mut source = Session::new(
            build(&files).unwrap().code,
            &[(&format!("{module}.{name}"), |_| Some(Value::Int(71)))],
        )
        .unwrap();
        assert_eq!(
            source.call(&format!("{module}.run"), vec![]).unwrap(),
            Value::Int(expected),
            "{declaration}"
        );
        let release = Release::compile(&files).unwrap();
        let mut live = Release::decode(&release.encode().unwrap())
            .unwrap()
            .instantiate()
            .unwrap();
        live.set_extern_handler(Some(Arc::new(move |id, _| {
            (id == format!("{module}::{name}")).then(|| Ok(json!(71)))
        })));
        assert_eq!(
            live.invoke(&format!("{module}::run"), &[]).unwrap(),
            json!(expected),
            "{declaration}"
        );
    }
}

#[test]
fn mismatched_text_and_collection_methods_do_not_use_the_builtin_layouts() {
    for (name, module, code, return_value, expected) in [
        (
            "text_from_codes",
            "std.text",
            "extern fn text_from_codes(codes:[i64])->Text pure
            fn run()->Text { text_from_codes([65]) }",
            Value::Text("callback".into()),
            json!("callback"),
        ),
        (
            "Set.has",
            "std.core",
            "extern fn Set.has<T>(self:Set<T>, item:T)->bool pure
            fn run()->bool { let items:Set<i32> = Set(); items.has(3) }",
            Value::Bool(true),
            json!(true),
        ),
        (
            "Array.push",
            "std.core",
            "extern fn Array.push(self:[i32], item:[i32])->i32 pure
            fn run()->i32 { let items:[i32] = [1]; items.push(items) }",
            Value::Int(71),
            json!(71),
        ),
    ] {
        let files = [file(module, code)];
        let mut source = Session::new(
            build(&files).unwrap().code,
            &[(&format!("{module}.{name}"), |args| {
                Some(match args[0] {
                    Value::Array(..) if args.len() == 1 => Value::Text("callback".into()),
                    Value::Set(..) => Value::Bool(true),
                    _ => Value::Int(71),
                })
            })],
        )
        .unwrap();
        assert_eq!(
            source.call(&format!("{module}.run"), vec![]).unwrap(),
            return_value
        );
        let mut live = Release::compile(&files).unwrap().instantiate().unwrap();
        let reply = expected.clone();
        live.set_extern_handler(Some(Arc::new(move |id, _| {
            (id == format!("{module}::{name}")).then(|| Ok(reply.clone()))
        })));
        assert_eq!(
            live.invoke(&format!("{module}::run"), &[]).unwrap(),
            expected
        );
    }
}

#[test]
fn changing_the_print_contract_routes_requests_to_the_host() {
    for claim in [" pure", " touches n"] {
        let files = [file(
            "std.core",
            &format!(
                "var n:i32=0
            extern fn print(line:Text){claim}
            fn run() {{ print(\"hello\") }}"
            ),
        )];
        let mut source = Session::new(build(&files).unwrap().code, &[]).unwrap();
        source.call("std.core.run", vec![]).unwrap();
        assert!(source.output.is_empty());
        assert_eq!(source.host_requests[0].name, "std.core.print");
        assert_eq!(source.host_requests[0].args, [Value::Text("hello".into())]);
        let mut live = Release::compile(&files).unwrap().instantiate().unwrap();
        live.invoke("std.core::run", &[]).unwrap();
        assert_eq!(
            json!(live.take_host_requests()),
            json!([{"call":"std.core::print","args":["hello"]}])
        );
    }
}

#[test]
fn incompatible_save_protocols_do_not_write_to_disk_or_copy_a_ticket_to_the_json_host() {
    let shell =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../std/shell.fox")).unwrap();
    for claim in ["", " pure", " touches touched"] {
        let mut text = shell.replace(
            "state: WorldSnapshot)",
            &format!("state: WorldSnapshot){claim}"),
        );
        text.push_str(
            r#"
            var touched:i32=0
            fn run() {
                let slot = SaveSlot.custom("example")
                with ticket = save_ticket(slot) { write_save(move ticket, slot, snapshot()) }
            }"#,
        );
        let files = [SourceFile {
            path: "shell.fox".into(),
            text,
            is_mod: false,
        }];
        let mut source = Session::new(build(&files).unwrap().code, &[]).unwrap();
        let dir = std::env::temp_dir().join(format!("faux-save-contract-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        source.set_save_dir(Some(dir.clone()));
        source.call("std.shell.run", vec![]).unwrap();
        let saved = faux::save::resolve_save_path(&dir, "example")
            .unwrap()
            .is_file();
        std::fs::remove_dir_all(&dir).unwrap();
        let release = Release::compile(&files).unwrap();
        let loaded = Release::decode(&release.encode().unwrap())
            .unwrap()
            .instantiate();
        if claim.is_empty() {
            assert!(saved);
            assert!(source.host_requests.is_empty());
            loaded.unwrap().invoke("std.shell::run", &[]).unwrap();
        } else {
            assert!(!saved);
            assert!(source.log.is_empty());
            assert_eq!(source.host_requests[0].name, "std.shell.write_save");
            let reason = format!("{:?}", loaded.err().unwrap());
            assert!(reason.contains("外部函数参数不能复制票据"), "{reason}");
        }
    }
}

#[test]
fn stages_keep_the_original_generic_protocol_and_reject_host_callbacks() {
    let files = [file(
        "std.core",
        "extern fn max<Element>(x:Element,y:Element)->Element pure
        const stored:i32=max(2,5)
        fn run()->i32 { stored }",
    )];
    let mut live = Release::compile(&files).unwrap().instantiate().unwrap();
    assert_eq!(live.invoke("std.core::run", &[]).unwrap(), 5);
    let custom = [file(
        "std.core",
        "extern fn max(x:i32,y:i32)->i32 pure
        const stored:i32=max(2,5)",
    )];
    let why = Release::compile(&custom).err().unwrap();
    assert!(why.contains("装载期还不能调用 std.core::max"), "{why}");
}

#[test]
fn old_archives_recompute_the_original_effects_without_changing_identity() {
    let release = Release::compile(&[file(
        "std.core",
        r#"extern fn text_len(line:Text)->i32 pure
        var n:i32=0
        extern fn print(line:Text) touches n
        fn run()->i32 { print("hello"); text_len("abc") }"#,
    )])
    .unwrap();
    let mut stored: serde_json::Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
    let decls = &stored["modules"][0]["decls"];
    assert_eq!(decls[0]["standardEffects"], true);
    assert_eq!(decls[2]["standardEffects"], false);
    let mut altered = stored.clone();
    altered["modules"][0]["decls"][2]["standardEffects"] = true.into();
    assert!(Release::decode(&altered.to_string()).is_err());
    altered["modules"][0]["decls"][2]
        .as_object_mut()
        .unwrap()
        .remove("standardEffects");
    assert!(Release::decode(&altered.to_string()).is_err());
    for d in stored["modules"][0]["decls"].as_array_mut().unwrap() {
        d.as_object_mut().unwrap().remove("standardEffects");
    }
    let mut invalid = stored.clone();
    invalid["modules"][0]["decls"][0]["standardEffects"] = serde_json::Value::Null;
    assert!(Release::decode(&invalid.to_string()).is_err());
    let old = Release::decode(&stored.to_string()).unwrap();
    assert_eq!(old.version(), release.version());
    assert_eq!(old.modules(), release.modules());
    let change = release
        .change(
            &json!([{"revise":"std.core::run","body":"{ print(\"old\"); text_len(\"潮汐\") }"}]),
        )
        .unwrap();
    let mut live = old.derive(&change).unwrap().instantiate().unwrap();
    assert_eq!(live.invoke("std.core::run", &[]).unwrap(), 2);
    assert_eq!(
        json!(live.take_host_requests()),
        json!([{"call":"std.core::print","args":["old"]}])
    );
}

#[test]
fn a_bound_with_methods_is_not_the_integer_marker() {
    let files = [file(
        "std.bits",
        "interface Bits { fn value(self)->i32 }
        impl Bits for i32 as I { fn value(self)->i32 { self } }
        extern fn bit_and<T:Bits>(a:T,b:T)->T pure
        fn run()->i32{bit_and(1,7)}",
    )];
    let mut source = Session::new(
        build(&files).unwrap().code,
        &[("std.bits.bit_and", |_| Some(Value::Int(71)))],
    )
    .unwrap();
    assert_eq!(source.call("std.bits.run", vec![]).unwrap(), Value::Int(71));
    let mut live = Release::compile(&files).unwrap().instantiate().unwrap();
    live.set_extern_handler(Some(Arc::new(|id, _| {
        (id == "std.bits::bit_and").then(|| Ok(json!(71)))
    })));
    assert_eq!(live.invoke("std.bits::run", &[]).unwrap(), 71);
}

#[test]
fn an_effectful_layer_does_not_replace_the_original_standard_operation() {
    let base = file(
        "std.core",
        r#"extern fn text_len(line:Text)->i32 pure
        fn run()->i32 { text_len("abc") }"#,
    );
    let mut layer = file(
        "watch",
        "extern fn log(n:i32)
        patch observe on std.core.text_len { after(result) { log(result) } }",
    );
    layer.is_mod = true;
    let files = [base, layer];
    let mut source = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(source.call("std.core.run", vec![]).unwrap(), Value::Int(3));
    assert_eq!(source.host_requests[0].name, "watch.log");
    let release = Release::compile(&files).unwrap();
    let target = &release.modules()[0].decls[0];
    assert_eq!(target.effects.external, Some(true));
    assert_eq!(target.standard_effects, Some(true));
    let mut live = Release::decode(&release.encode().unwrap())
        .unwrap()
        .instantiate()
        .unwrap();
    assert_eq!(live.invoke("std.core::run", &[]).unwrap(), 3);
    assert_eq!(
        json!(live.take_host_requests()),
        json!([{"call":"watch::log","args":[3]}])
    );
}
