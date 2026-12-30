//! 泛型参数可保留值，即使这次调用把它推成了不逃逸的函数类型。
use faux::{SourceFile, build, code::Value, emit_artifacts, run::Session};

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: if is_mod {
            "observer.fox"
        } else {
            "callbacks.fox"
        }
        .into(),
        text: text.into(),
        is_mod,
    }
}

fn rejected(files: &[SourceFile], reason: &str) {
    for result in [build(files).map(drop), emit_artifacts(files).map(drop)] {
        let errors = result.unwrap_err();
        assert!(
            errors
                .iter()
                .any(|d| d.contains("不逃逸") && d.contains(reason)),
            "{errors:?}"
        );
    }
}

fn run(files: &[SourceFile], expected: i128) {
    emit_artifacts(files).unwrap();
    let mut app = Session::new(build(files).unwrap().code, &[]).unwrap();
    assert_eq!(
        app.call("callbacks.entry", vec![]).unwrap(),
        Value::Int(expected)
    );
}

#[test]
fn a_borrow_cannot_become_a_generic_value_by_inference_or_specialization() {
    let core = SourceFile {
        path: "core.fox".into(),
        text: include_str!("../../std/core.fox").into(),
        is_mod: false,
    };
    let base = "module callbacks : sim
        use std.core.*
        fn capture<T>(context:[T],x:T)->[T] { [x] }
        var retained:[fn()->i32]=[]
        fn receive(f:fn()->i32) { BODY }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    for body in [
        "retained=capture(retained,f)",
        "retained=capture(context:retained,x:f)",
        "retained=capture(x:f,context:retained)",
        "retained.push(f)",
    ] {
        let text = base.replace("BODY", body);
        rejected(&[core.clone(), source(&text, false)], "只能调用");
        run(
            &[
                core.clone(),
                source(&text.replace("fn()->i32", "escaping fn()->i32"), false),
            ],
            27,
        );
    }
    let associated = "module callbacks : sim
        interface Values { type Item }
        impl Values for bool { type Item=fn()->i32 }
        fn store<T:Values>(t:T,x:T.Item)->[T.Item] { [x] }
        var retained:[fn()->i32]=[]
        fn receive(f:fn()->i32) { retained=store(true,f) }";
    rejected(&[source(associated, false)], "只能调用");
}

#[test]
fn an_explicit_callback_can_still_borrow_in_generic_routines_and_methods() {
    for declaration in [
        "fn forward<T>(x:T,cb:fn(T)->T)->T { cb(x) }",
        "interface Visit { fn run(self,cb:fn(Self)->Self)->Self }
         impl Visit for i32 { fn run(self,cb:fn(i32)->i32)->i32 { cb(self) } }
         fn forward<T:Visit>(x:T,cb:fn(T)->T)->T { x.run(cb) }",
    ] {
        let text = format!(
            "module callbacks : sim
             {declaration}
             fn receive(f:fn(i32)->i32)->i32 {{ forward(15,f) }}
             fn entry()->i32 {{ let x=12; receive(fn(n:i32){{x+n}}) }}"
        );
        run(&[source(&text, false)], 27);
    }
}

#[test]
fn next_can_swap_checked_values_but_cannot_substitute_a_borrow() {
    let service = "module callbacks : sim
        var retained:[fn()->i32]=[]
        fn capture<T>(g:fn()->i32,context:[T],x:T,y:T)->[T] { [x] }
        fn seven()->i32 {7}
        fn nine()->i32 {9}
        fn receive(f:fn()->i32) { retained=#here capture(f,retained,seven,nine) }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    for (replacement, result) in [
        ("host.f", None),
        ("g", None),
        ("left", Some(7)),
        ("right", Some(9)),
    ] {
        let patch = format!(
            "module observer : sim
             patch log on callbacks.receive at #here {{
                 around(g,empty,left,right) {{ next(g,empty,{replacement},left) }}
             }}"
        );
        let files = [source(service, false), source(&patch, true)];
        match result {
            Some(expected) => run(&files, expected),
            None => rejected(&files, "next"),
        }
    }
}

#[test]
fn generic_lambda_cannot_claim_a_borrowing_parameter_through_a_type_annotation() {
    let text = "module callbacks : sim
        fn maker<T>(context:[T])->escaping fn(T)->[T] { fn(x:T){ [x] } }
        var retained:[fn()->i32]=[]
        fn receive(f:fn()->i32) {
            let keep:escaping fn(fn()->i32)->[fn()->i32]=maker(retained)
            retained=keep(f)
        }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    rejected(&[source(text, false)], "特化");
    run(
        &[source(
            &text.replace("fn()->i32", "escaping fn()->i32"),
            false,
        )],
        27,
    );
    let borrow = "module callbacks : sim
        fn maker<T>(value:T)->escaping fn(fn(T)->T)->T { fn(cb:fn(T)->T){ cb(value) } }
        fn receive(f:fn(i32)->i32)->i32 { let apply=maker(15); apply(f) }
        fn entry()->i32 { let x=12; receive(fn(n:i32){ x+n }) }";
    run(&[source(borrow, false)], 27);
}

#[test]
fn a_blanket_method_can_retain_self_even_when_the_receiver_is_a_function() {
    let text = "module callbacks : sim
        interface Values { fn store(self,x:Self)->[Self] }
        impl<T> Values for T { fn store(self,x:Self)->[Self] { [x] } }
        fn named()->i32 { 7 }
        var retained:[fn()->i32]=[named]
        fn receive(f:fn()->i32) { retained=#here retained[0].store(f) }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    rejected(&[source(text, false)], "只能调用");
    let named = text.replace("store(f)", "store(named)");
    let patch = "module observer : sim
        patch log on callbacks.receive at #here { around(first,ready){ next(first,host.f) } }";
    rejected(&[source(&named, false), source(patch, true)], "next");
    let same = patch.replace("host.f", "ready");
    run(&[source(&named, false), source(&same, true)], 7);
}

#[test]
fn a_reference_to_a_stored_function_does_not_borrow_a_callback_parameter() {
    let text = "module callbacks : sim
        fn maker<T>(context:[T])->escaping fn(ref T)->[T] { fn(x:ref T){ [x] } }
        fn named()->i32 { 7 }
        var values:[fn()->i32]=[named]
        var retained:[fn()->i32]=[]
        fn receive(f:fn()->i32) {
            let keep:escaping fn(ref fn()->i32)->[fn()->i32]=maker(retained)
            retained=keep(&values[0])
        }
        fn entry()->i32 { let x=27; receive(fn(){x}); retained[0]() }";
    run(&[source(text, false)], 7);
    rejected(
        &[source(&text.replace("&values[0]", "&f"), false)],
        "只能调用",
    );
}
