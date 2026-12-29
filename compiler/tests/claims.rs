use faux::{SourceFile, code::Value, emit_artifacts, library, run::Session};

fn file(module: &str, body: &str) -> SourceFile {
    SourceFile {
        path: format!("{module}.fx"),
        text: format!("module {module} : sim\n{body}"),
        is_mod: false,
    }
}

fn reject(files: &[SourceFile], why: &str) {
    let diagnostics = emit_artifacts(files).unwrap_err().join("\n");
    assert!(diagnostics.contains(why), "{diagnostics}");
    assert!(faux::build(files).is_err());
}

#[test]
fn source_claims_do_not_freeze_effects_of_later_changes() {
    let base = file(
        "base",
        "
        var count:i32 = 0
        var audit:i32 = 0
        fn step(x:i32)->i32 pure { x+1 }
        fn run()->i32 touches count { count = step(count); count }
        fn total()->i32 touches audit { audit }",
    );
    let patch = file(
        "edit",
        "
        use base.*
        patch call on base.run at call step { around(x) { audit += 1; next(x) } }
        patch trace when audit > 0 on base.step { before { audit += 2 } }",
    );
    let files = [base, patch];
    let emitted = emit_artifacts(&files).unwrap();
    let step = emitted[0]
        .decls
        .iter()
        .find(|decl| decl.id.name == "step")
        .unwrap();
    assert!(step.effects.read && step.effects.write);
    let mut instance = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(instance.call("base.run", vec![]).unwrap(), Value::Int(1));
    assert_eq!(instance.call("base.total", vec![]).unwrap(), Value::Int(3));
}

#[test]
fn claims_follow_default_arguments_recursion_and_implicit_storage() {
    let prefix = "
        var x:i32 = 1
        var y:i32 = 2
        fn first(n:i32)->i32 { if n==0 { return y }; second(n-1) }
        fn second(n:i32)->i32 { first(n) }
        fn read(n:i32=y)->i32 { n }";
    let good = file(
        "app",
        &format!(
            "{prefix}
        fn ok()->i32 pure {{ read(1) }}
        fn both()->i32 touches x,y {{ x+first(2) }}"
        ),
    );
    emit_artifacts(&[good]).unwrap();
    for code in [
        "fn run()->i32 pure { read() }",
        "fn run(n:i32=y)->i32 pure { n }",
        "fn run()->i32 pure { second(2) }",
        "fn run() pure { x = 3 }",
        "fn run() pure { yield }",
    ] {
        reject(&[file("app", &format!("{prefix}\n{code}"))], "pure");
    }
    for code in [
        "fn run()->i32 touches x { read() }",
        "fn run()->i32 touches x { second(1) }",
        "fn run() touches x { alias p = y; p += 1 }",
    ] {
        reject(&[file("app", &format!("{prefix}\n{code}"))], "app.y");
    }
    let invalid = file("app", "struct Boxed {}; fn run() touches Boxed {}");
    reject(&[invalid], "不是状态");
    reject(&[file("app", "fn run() touches missing {}")], "missing");
    let store = "struct Price {}
        var prices: Map<i32,i32> = Map()
        var other:i32 = 0
        impl TypeIndex<Price> for i32 {
            type Store = Map<i32,i32>
            alias store = prices
        }";
    for (allowed, valid) in [("prices", true), ("other", false)] {
        let files = library::complete(vec![file(
            "catalog",
            &format!(
                "{store}
            fn set(k:i32) touches {allowed} {{ k[Price] = 42 }}"
            ),
        )]);
        if valid {
            emit_artifacts(&files).unwrap();
        } else {
            reject(&files, "catalog.prices");
        }
    }
}

#[test]
fn contracts_follow_imports_and_explicit_external_effects() {
    let state = file(
        "storage",
        "
        var x:i32 = 4
        extern fn clock()->i32
        extern fn multiply(x:i32)->i32 pure
        extern fn load()->i32 touches x",
    );
    let files = library::complete(vec![
        state.clone(),
        file(
            "client",
            "
        use storage.*
        fn ok(x:i32)->i32 pure { abs(multiply(x)) }
        fn read()->i32 touches storage.x { load() }",
        ),
    ]);
    emit_artifacts(&files).unwrap();
    for (source, why) in [
        ("fn run()->i32 pure { clock() }", "pure"),
        ("fn run() pure { print(\"ok\") }", "pure"),
        ("fn run()->i32 pure { load() }", "pure"),
        ("fn run()->i32 touches x { load() }", "storage.x"),
        ("fn run(cb:sim fn()) touches x { cb() }", "无法限定状态范围"),
    ] {
        let files = library::complete(vec![
            state.clone(),
            file("client", &format!("use storage.*\nvar x:i32 = 8\n{source}")),
        ]);
        reject(&files, why);
    }
}

#[test]
fn qualified_host_operations_obey_source_claims() {
    let runtime = file(
        "std.game",
        "
        extern struct Entity
        interface Component {}
        extern fn spawn() -> Entity
        extern fn query1<T: Component>()",
    );
    for (import, name) in [
        ("use std.game.*", ""),
        ("use std.game", "game."),
        ("", "std.game."),
    ] {
        reject(
            &[
                runtime.clone(),
                file(
                    "app",
                    &format!("{import}\nfn run() pure {{ let _ = {name}spawn() }}"),
                ),
            ],
            "pure",
        );
        let body = format!("{import}
            struct Cost {{ value:i32 }}
            impl {name}Component for Cost {{}}
            var total:i32 = 0
            fn sum() touches total,Cost {{ for (_,cost) in {name}query1::<Cost>() {{ total += cost.value }} }}");
        emit_artifacts(&[runtime.clone(), file("app", &body)]).unwrap();
        reject(
            &[
                runtime.clone(),
                file("app", &body.replace("total,Cost", "total")),
            ],
            "app.Cost",
        );
    }
}
