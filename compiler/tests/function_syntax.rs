use faux::ast::{DeclKind, ExprKind, Mode, StmtKind, Type};
use faux::{lexer, parser};

#[test]
fn lambda_has_typed_parameters_and_a_block() {
    let source = r#"module t : sim
fn outer() {
    let explicit = fn(x: ref i32) -> i32 { x }
    let inferred = fn(x: i32) { x }
}"#;
    let parsed = parser::parse(lexer::lex(source).unwrap()).unwrap();
    let DeclKind::Routine(routine) = &parsed.decls[0].kind else { panic!("应当是函数") };
    let statements = &routine.body.as_ref().unwrap().stmts;
    for (index, statement) in statements.iter().enumerate() {
        let StmtKind::Let { value: Some(value), .. } = &statement.kind else { panic!("应当有初值") };
        let ExprKind::Lambda { params, result, body } = &value.kind else { panic!("应当是匿名函数") };
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].mode, if index == 0 { Mode::Ref } else { Mode::Value });
        assert_eq!(result.is_some(), index == 0);
        assert_eq!(body.stmts.len(), 1);
    }
}

#[test]
fn function_types_keep_modes_and_qualifiers() {
    let source = "module t : sim\nfn outer(cb: escaping sim fn(inout i32, own i32) -> i32, pure_cb: fn(i32) -> i32) {}";
    let parsed = parser::parse(lexer::lex(source).unwrap()).unwrap();
    let DeclKind::Routine(routine) = &parsed.decls[0].kind else { panic!("应当是函数") };
    let Type::Function { params, sim, escaping, .. } = &routine.params[0].ty else { panic!("应当是函数类型") };
    assert!(*sim && *escaping);
    assert_eq!(params.iter().map(|(mode, _)| *mode).collect::<Vec<_>>(), [Mode::Inout, Mode::Own]);
    assert!(matches!(routine.params[1].ty, Type::Function { sim: false, escaping: false, .. }));
}

#[test]
fn lambda_requires_a_typed_parameter_and_no_default() {
    for expression in ["fn(x) { x }", "fn(x: i32 = 1) { x }"] {
        let source = format!("module t : sim\nfn outer() {{ let callback = {expression} }}");
        assert!(parser::parse(lexer::lex(&source).unwrap()).is_err());
    }
}

#[test]
fn capture_resolution_tracks_bindings_across_nested_lambdas() {
    use faux::resolve::{resolve, Program};
    let source = r#"module t : sim
fn outer() {
    let bonus = 3
    let shadow = 4
    let callback = fn(shadow: i32) { fn(item: i32) { bonus + shadow + item + bonus } }
}"#;
    let parsed = parser::parse(lexer::lex(source).unwrap()).unwrap();
    let program = Program { files: vec![("test.fox".into(), parsed)] };
    let resolution = resolve(&program);
    assert!(resolution.diagnostics.is_empty(), "{:?}", resolution.diagnostics);
    let DeclKind::Routine(routine) = &program.files[0].1.decls[0].kind else { panic!("应当是函数") };
    let statements = &routine.body.as_ref().unwrap().stmts;
    let StmtKind::Let { pattern: faux::ast::Pattern::Bind(bonus), .. } = &statements[0].kind else { panic!("应当有绑定") };
    let StmtKind::Let { value: Some(callback), .. } = &statements[2].kind else { panic!("应当有初值") };
    let ExprKind::Lambda { params, body, .. } = &callback.kind else { panic!("应当是匿名函数") };
    let StmtKind::Expr(inner) = &body.stmts[0].kind else { panic!("应当是表达式语句") };
    let bonus = resolution.binders[&(0, bonus.id)];
    let parameter = resolution.binders[&(0, params[0].binder.id)];
    assert_eq!(resolution.lambda_captures[&(0, callback.id)], [bonus]);
    assert_eq!(resolution.lambda_captures[&(0, inner.id)], [bonus, parameter]);
}

#[test]
fn lambda_cannot_yield_even_in_a_task() {
    let source = faux::SourceFile {
        path: "test.fox".into(), is_mod: false,
        text: "module t : sim\ntask outer() {\n    let callback = fn() { yield }\n    yield\n}".into(),
    };
    let Err(diagnostics) = faux::build(&[source]) else { panic!("应当拒绝匿名函数让出") };
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].contains(":3:") && diagnostics[0].contains("匿名函数不能 `yield`"));
}

#[test]
fn lambda_cannot_capture_a_reference_or_alias() {
    for source in [
        "fn outer(p: ref i32) { let callback = fn() { p } }",
        "fn outer(x: i32) {\n    alias p = x\n    let callback = fn() { p }\n}",
    ] {
        let file = faux::SourceFile {
            path: "test.fox".into(), is_mod: false, text: format!("module t : sim\n{source}"),
        };
        let Err(diagnostics) = faux::build(&[file]) else { panic!("应当拒绝捕获位置") };
        assert!(diagnostics.iter().any(|diagnostic| diagnostic.contains("匿名函数不能捕获位置")), "{diagnostics:?}");
    }
}

#[test]
fn lambda_cannot_capture_a_unique_or_nonescaping_value() {
    for (source, message) in [
        ("unique struct Token { n: i32 }\nfn outer(p: own Token) { let callback = fn() { p.n } }", "匿名函数不能捕获票据或 `unique struct` 值"),
        ("fn outer(p: fn() -> i32) { let callback = fn() { p() } }", "匿名函数不能捕获不逃逸的函数值"),
    ] {
        let file = faux::SourceFile {
            path: "test.fox".into(), is_mod: false, text: format!("module t : sim\n{source}"),
        };
        let Err(diagnostics) = faux::build(&[file]) else { panic!("应当拒绝捕获") };
        assert!(diagnostics.iter().any(|diagnostic| diagnostic.contains(message)), "{diagnostics:?}");
    }
}

fn checked(source: &str) -> faux::check::Checked {
    let parsed = parser::parse(lexer::lex(source).unwrap()).unwrap();
    let program = faux::resolve::Program { files: vec![("test.fox".into(), parsed)] };
    let resolution = faux::resolve::resolve(&program);
    assert!(resolution.diagnostics.is_empty(), "{:?}", resolution.diagnostics);
    let (signatures, diagnostics) = faux::types::signatures(&program, &resolution);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    faux::check::check(&program, &resolution, &signatures)
}

#[test]
fn lambda_result_and_parameter_modes() {
    let result = checked(r#"module t : sim
fn run(cb: fn(ref i32) -> i32, arg: ref i32) -> i32 { cb(&arg) }
fn outer() -> i32 {
    let n = 10
    let bias = 3
    run(fn(x: ref i32) { return x + bias }, &n)
}"#);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn lambda_cannot_change_capture_or_exit_outer_loop() {
    for (body, message) in [
        ("n = 2", "不是一个可写的位置"),
        ("break", "不在循环里"),
    ] {
        let source = format!("module t : sim\nfn outer() {{\nvar n = 1\nloop {{\nlet cb = fn() -> () {{ {body} }}\nbreak\n}}\n}}");
        let result = checked(&source);
        assert!(result.diagnostics.iter().any(|diagnostic| diagnostic.message.contains(message)), "{:?}", result.diagnostics);
    }
}

#[test]
fn lambda_closes_effects_through_calls() {
    let prefix = "module t : sim\nstruct CounterState { value: i32 }; var Counter: CounterState = default\nfn read() -> i32 { Counter.value }\n";
    let pure = checked(&format!("{prefix}fn outer() {{ let cb = fn() {{ read() }} }}"));
    assert!(pure.diagnostics.iter().any(|diagnostic| diagnostic.message.contains("纯匿名函数不能读写世界")), "{:?}", pure.diagnostics);
    let sim = checked(&format!("{prefix}fn outer() {{ let cb: escaping sim fn() -> i32 = fn() {{ read() }} }}"));
    assert!(sim.diagnostics.is_empty(), "{:?}", sim.diagnostics);
    assert_eq!(sim.effects.values().filter(|effect| effect.reads_world).count(), 1);
}

#[test]
fn nonescaping_function_can_forward_but_cannot_be_saved() {
    let prefix = "module t : sim\nfn inner(cb: fn() -> i32) -> i32 { cb() }\n";
    let forwarded = checked(&format!("{prefix}fn outer(cb: fn() -> i32) -> i32 {{ inner(cb) }}"));
    assert!(forwarded.diagnostics.is_empty(), "{:?}", forwarded.diagnostics);
    let saved = checked(&format!("{prefix}fn outer(cb: fn() -> i32) {{ let saved = cb }}"));
    assert!(saved.diagnostics.iter().any(|diagnostic| diagnostic.message.contains("不逃逸的函数值只能调用")), "{:?}", saved.diagnostics);
    let collected = checked(&format!("{prefix}fn outer(cb: fn() -> i32) {{ let saved = [cb] }}"));
    assert!(collected.diagnostics.iter().any(|diagnostic| diagnostic.message.contains("不逃逸的函数值只能调用")), "{:?}", collected.diagnostics);
}

#[test]
fn reference_calls_with_capture_snapshot_and_reference_parameter() {
    let file = faux::SourceFile { path: "test.fox".into(), is_mod: false, text: r#"module t : sim
fn run(cb: fn(ref i32) -> i32, arg: ref i32) -> i32 { cb(&arg) }
fn outer() -> i32 {
    let n = 10
    var bias = 3
    let cb: escaping fn(ref i32) -> i32 = fn(x: ref i32) { return x + bias }
    bias = 7
    cb(&n) + run(fn(x: ref i32) { x + bias }, &n)
}"#.into() };
    let built = faux::build(&[file]).unwrap_or_else(|errors| panic!("{errors:?}"));
    let mut session = faux::run::Session::new(built.code, &[]).unwrap();
    assert_eq!(session.call("t.outer", vec![]).unwrap(), faux::code::Value::Int(30));
}

#[test]
fn generic_receiver_matches_the_entire_callback_contract() {
    let check = |rule: &str, receiver: &str| checked(&format!("module scoring : sim
interface Score {{ fn score(self) -> i32 }}
impl<T> Score for {rule} as Generic {{ fn score(self) -> i32 {{ 3 }} }}
fn read(cb: {receiver}) -> i32 {{ cb.score() }}"));
    for receiver in ["escaping fn(i32)->i32", "escaping fn([bool])->[bool]"] {
        let result = check("escaping fn(T)->T", receiver);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }
    for receiver in [
        "escaping sim fn(i32)->i32", "escaping fn(ref i32)->i32",
        "escaping fn(i32)->bool", "escaping fn(i32,i32)->i32",
    ] {
        let result = check("escaping fn(T)->T", receiver);
        assert!(result.diagnostics.iter().any(|e| e.message.contains("上没有函数 `score`")),
            "{receiver}: {:?}", result.diagnostics);
    }
    let result = check("fn(T)->T", "escaping fn(i32)->i32");
    assert!(result.diagnostics.iter().any(|e| e.message.contains("上没有函数 `score`")),
        "{:?}", result.diagnostics);
}

#[test]
fn host_callbacks_keep_their_declared_lifetime_inside_advice() {
    use faux::{SourceFile, build, code::Value, emit_artifacts, run::Session};
    let files = |qualifier: &str, body: &str| {
        [
            SourceFile {
                path: "service.fox".into(),
                is_mod: false,
                text: format!(
                    "module service : sim
                fn run(cb:{qualifier}fn()->i32)->i32 {{ cb() }}
                fn entry()->i32 {{ let x=42; run(fn(){{x}}) }}"
                ),
            },
            SourceFile {
                path: "observer.fox".into(),
                is_mod: true,
                text: format!(
                    "module observer : sim
                var value:i32=0
                fn apply(cb:fn()->i32)->i32 {{ cb() }}
                fn read()->i32 {{ value }}
                task later(cb:fn()->i32) {{ value=cb() }}
                action note(cb:fn()->i32) {{ value=cb() }}
                patch observe on service.run {{ before {{ {body} }} }}"
                ),
            },
        ]
    };
    for (body, reason) in [
        ("let saved=host.cb", "只能调用"),
        ("let saved=[host.cb]", "只能调用"),
        ("start later(host.cb)", "排队"),
        ("schedule(note(host.cb),frames:1)", "排队"),
    ] {
        let source = files("", body);
        for outcome in [build(&source).map(drop), emit_artifacts(&source).map(drop)] {
            let errors = outcome.expect_err(body).join("\n");
            assert!(
                errors.contains("不逃逸") && errors.contains(reason),
                "{body}: {errors}"
            );
        }
    }
    for (qualifier, body, expected) in [
        ("", "value=host.cb()+apply(host.cb)", 84),
        ("escaping ", "start later(host.cb)", 42),
    ] {
        let source = files(qualifier, body);
        emit_artifacts(&source).unwrap();
        let mut session = Session::new(build(&source).unwrap().code, &[]).unwrap();
        assert_eq!(
            session.call("service.entry", vec![]).unwrap(),
            Value::Int(42)
        );
        assert!(session.step(vec![]));
        assert_eq!(
            session.call("observer.read", vec![]).unwrap(),
            Value::Int(expected)
        );
    }
}

#[test]
fn next_at_a_queued_call_can_forward_its_ready_arguments_but_not_a_borrowed_capture() {
    use faux::{SourceFile, build, code::Value, emit_artifacts, run::Session};
    for (routine, submit) in [
        ("task", "start later(named)"),
        ("action", "schedule(later(named),frames:1)"),
    ] {
        let host = SourceFile {
            path: "runner.fox".into(),
            is_mod: false,
            text: format!(
                "module runner : sim
                var value:i32=0
                fn read()->i32 {{ value }}
                fn named()->i32 {{ 7 }}
                {routine} later(cb:fn()->i32) {{ value=cb() }}
                fn submit(cb:fn()->i32) {{ {submit} }}
                fn entry() {{ let n=42; submit(fn(){{n}}) }}"
            ),
        };
        for (name, target, argument) in [
            ("bad", "submit at call later", "host.cb"),
            ("good", "submit at call later", "ready"),
            ("entry", "later", "host.cb"),
        ] {
            let patch = SourceFile {
                path: "observer.fox".into(),
                is_mod: true,
                text: format!(
                    "module observer : sim
                    patch go on runner.{target} {{ around(ready) {{ next({argument}) }} }}"
                ),
            };
            let files = [host.clone(), patch];
            if name == "bad" {
                for outcome in [build(&files).map(drop), emit_artifacts(&files).map(drop)] {
                    let errors = outcome.expect_err(submit).join("\n");
                    assert!(
                        errors.contains("不逃逸") && errors.contains("排队"),
                        "{errors}"
                    );
                }
                continue;
            }
            emit_artifacts(&files).unwrap();
            let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
            session.call("runner.entry", vec![]).unwrap();
            for _ in 0..2 {
                assert!(session.step(vec![]));
            }
            assert_eq!(session.call("runner.read", vec![]).unwrap(), Value::Int(7));
        }
    }
}
