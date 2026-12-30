mod support;

use faux::{SourceFile, code::Value, emit_artifacts, library, run::Session};

fn file(module: &str, body: &str) -> SourceFile {
    SourceFile {
        path: format!("{module}.fox"),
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
fn callers_recheck_domain_effects_after_resolving_calls_and_patches() {
    let data = file("data", "
        var n:i32 = 1
        fn read()->i32 { n }
        fn write()->i32 { n += 1; n }
        fn pause()->i32 { yield; n }
        fn change(x:inout i32)->i32 { x+=1; x }
        fn plain()->i32 { 7 }");
    let caller = |domain: &str, body: &str| SourceFile {
        text: format!("module app : {domain}\nfn act()->i32 {{ {body} }}"),
        ..file("app", "")
    };
    for domain in ["any", "gpu", "view"] {
        reject(&[data.clone(), caller(domain, "data.write()")], "域不允许效果");
        let mut session = Session::new(
            faux::build(&[data.clone(), caller(domain, "var n=5; data.change(&n)")]).unwrap().code,
            &[],
        ).unwrap();
        assert_eq!(session.call("app.act", vec![]).unwrap(), Value::Int(6));
    }
    for domain in ["any", "gpu"] {
        reject(&[data.clone(), caller(domain, "data.read()")], "域不允许效果");
        let inputs = file("app", "use std.game.*
            struct Sample { n:i32 }
            fn sum()->i32 { var n=0; for s in inputs::<Sample>() { n += s.n }; n }");
        let text = inputs.text.replacen(": sim", &format!(": {domain}"), 1);
        reject(&[support::runner(), SourceFile { text, ..inputs }], "域不允许效果");
    }
    reject(&[data.clone(), caller("view", "data.pause()")], "不能让出");
    emit_artifacts(&[data.clone(), caller("view", "data.read()")]).unwrap();
    let patch = file("edit", "patch add on data.plain { before { data.write() } }");
    reject(&[data, caller("view", "data.plain()"), patch], "域不允许效果");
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

#[test]
fn column_contracts_follow_bound_access_even_with_an_ordinary_entity_in_scope() {
    let runtime = support::runner();
    let files = |body: &str| {
        library::complete(vec![
            runtime.clone(),
            file(
                "sales",
                &format!(
                    "
                use std.game
                struct Entity {{ value:i32 }}
                fn Entity.add(self:Entity, x:i32)->i32 {{ self.value+x }}
                struct Cost {{ n:i32 }}
                impl game.Component for Cost {{}}
                struct Hidden {{}}
                impl game.Component for Hidden {{}}
                fn ordinary(x:Entity)->i32 pure {{ x.add(2) }}
                {body}"
                ),
            ),
        ])
    };
    for (body, allowed, read, write) in [
        ("let _ = id.has::<Cost>()", "Cost", true, false),
        ("id.add(Cost { n:2 })", "Cost", false, true),
        ("id.remove::<Cost>()", "Cost", false, true),
        ("id[Cost].n += 3", "Cost", true, true),
        ("game.components<Cost>[id].n += 1", "Cost", true, true),
        (
            "for (_, c, _) in game.query2::<&Cost, Hidden?>() { c.n += 1 }",
            "Cost,Hidden",
            true,
            true,
        ),
        (
            "for (_, c) in game.query2::<Cost, not Hidden>() { let _ = c.n }",
            "Cost,Hidden",
            true,
            false,
        ),
    ] {
        let function =
            |roots: &str| format!("fn apply(id:game.Entity) touches {roots} {{ {body} }}");
        let modules =
            emit_artifacts(&files(&function(allowed))).unwrap_or_else(|e| panic!("{body}: {e:?}"));
        let effects = |name: &str| {
            &modules
                .iter()
                .flat_map(|m| &m.decls)
                .find(|d| d.id.pkg == "sales" && d.id.name == name)
                .unwrap()
                .effects
        };
        assert!(!effects("ordinary").read && !effects("ordinary").write);
        let actual = effects("apply");
        assert_eq!((actual.read, actual.write), (read, write), "{body}");
        let (omit, why) = if allowed == "Cost" {
            ("Hidden", "sales.Cost")
        } else {
            ("Cost", "sales.Hidden")
        };
        reject(&files(&function(omit)), why);
    }
}

#[test]
fn services_do_not_become_pure_when_called_through_a_function_value() {
    let common = "
        extern fn clock()->i32
        extern fn stable()->i32 pure
        fn read()->i32 { clock() }
        fn indirect(cb:fn()->i32)->i32 pure { cb() }
        fn allowed(cb:sim fn()->i32)->i32 { cb() }";
    for (bad, why) in [
        ("fn run()->i32 pure { indirect(read) }", "效果上限"),
        (
            "fn run()->i32 pure { indirect(fn() { clock() }) }",
            "纯匿名函数",
        ),
        ("fn run()->i32 pure { allowed(read) }", "pure"),
        (
            "fn run()->i32 pure { let f = fn() { read() }; f() }",
            "纯匿名函数",
        ),
    ] {
        reject(&[file("client", &format!("{common}\n{bad}"))], why);
    }
    let files = [file(
        "client",
        &format!(
            "{common}
        fn ok()->i32 pure {{ indirect(fn() {{ stable() }}) }}
        fn run()->i32 {{ allowed(read) }}"
        ),
    )];
    let modules = emit_artifacts(&files).unwrap();
    let declaration = |name: &str| modules[0].decls.iter().find(|d| d.id.name == name).unwrap();
    for name in ["clock", "read", "allowed", "run"] {
        assert!(declaration(name).external_effect(), "{name}");
    }
    assert!(!declaration("read").effects.read && !declaration("read").effects.write);
    for name in ["stable", "indirect", "ok"] {
        assert!(!declaration(name).external_effect(), "{name}");
    }
}
