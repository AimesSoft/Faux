//! 源码直接调用与存档恢复都必须核对闭包的版本、签名和环境。
use faux::{SourceFile, build, code::Value, run::Session};

fn session(operation: &str) -> Session {
    let source = SourceFile {
        path: "callbacks.fox".into(),
        is_mod: false,
        text: r#"module callbacks : sim
fn make(bias:i32)->escaping fn(i32)->i32 { fn(n:i32){ n+bias } }
fn wrap(inner:escaping fn(i32)->i32)->escaping fn(i32)->i32 { fn(n:i32){ inner(n)+1 } }
fn predicate()->escaping fn(i32)->bool { fn(n:i32){ n>0 } }
fn effect()->escaping sim fn(i32)->i32 { fn(n:i32){ n } }
fn apply(f:escaping fn(i32)->i32)->i32 { f(6) }
fn local(f:fn(i32)->i32)->i32 { f(8) }
"#
        .replace("n+bias", operation),
    };
    Session::new(build(&[source]).unwrap().code, &[]).unwrap()
}

#[test]
fn an_escaping_function_can_be_used_for_one_call() {
    let mut live = session("n+bias");
    let f = live.call("callbacks.make", vec![Value::Int(3)]).unwrap();
    let g = live.call("callbacks.wrap", vec![f]).unwrap();
    assert_eq!(
        live.call("callbacks.local", vec![g.clone()]).unwrap(),
        Value::Int(12)
    );
    assert_eq!(
        live.call("callbacks.apply", vec![g]).unwrap(),
        Value::Int(10)
    );
    for entry in ["callbacks.predicate", "callbacks.effect"] {
        let incompatible = live.call(entry, vec![]).unwrap();
        let err = live
            .call("callbacks.local", vec![incompatible])
            .unwrap_err();
        assert_eq!(err.kind, "InvalidArguments");
    }
}

#[test]
fn direct_calls_cannot_rebind_old_or_malformed_captures() {
    let mut old = session("n+bias");
    let mut revised = session("n*bias");
    let f = old.call("callbacks.make", vec![Value::Int(3)]).unwrap();
    let fresh = revised.call("callbacks.make", vec![Value::Int(3)]).unwrap();
    assert_eq!(
        old.call("callbacks.apply", vec![f.clone()]).unwrap(),
        Value::Int(9)
    );
    assert_eq!(
        revised
            .call("callbacks.apply", vec![fresh.clone()])
            .unwrap(),
        Value::Int(18)
    );
    let rejected = revised
        .call("callbacks.apply", vec![f.clone()])
        .unwrap_err();
    assert_eq!(rejected.kind, "InvalidArguments");
    assert!(faux::save::encode_value(revised.code(), &Default::default(), &f).is_err());

    let mut crossed = revised.call("callbacks.wrap", vec![fresh.clone()]).unwrap();
    let Value::Function { captures, .. } = &mut crossed else {
        panic!()
    };
    captures[0] = f.clone();
    let mut malformed = fresh.clone();
    let Value::Function { captures, .. } = &mut malformed else {
        panic!()
    };
    captures[0] = Value::Bool(true);
    let mut missing = fresh;
    let Value::Function { captures, .. } = &mut missing else {
        panic!()
    };
    captures.clear();
    for bad in [crossed, malformed, missing] {
        assert_eq!(
            revised.call("callbacks.apply", vec![bad]).unwrap_err().kind,
            "InvalidArguments"
        );
    }
    assert_eq!(old.call("callbacks.apply", vec![f]).unwrap(), Value::Int(9));
}
