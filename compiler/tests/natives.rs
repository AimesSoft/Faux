//! 外壳在创建会话时登记的外部函数。有返回值的由外壳当场算出；没有返回值、也没人实现的记成请求；
//! 有返回值却没人实现的是故障。

mod support;

use faux::code::Value;
use faux::run::Session;
use faux::vm::Native;
use faux::{SourceFile, build};

const HOST: &str = r#"
module t.view : view; use std.game.*
phase draw

extern struct Pen
extern fn Pen.of(width: i32) -> Pen
extern fn stroke(pen: Pen, length: i32)
extern fn measure(pen: Pen) -> i32
"#;

/// 宽度为正的笔才画得出来。
const PEN: &[(&str, Native)] = &[("t.view.Pen.of", |args| match args {
    [Value::Int(width)] if *width > 0 => Some(Value::Tuple(args.to_vec())),
    _ => None,
})];

fn frame(body: &str, natives: &[(&str, Native)]) -> Session {
    let text = format!("{HOST}\nsystem paint in draw {{\n    {body}\n}}\n");
    let built = build(&[support::runner(), SourceFile { path: "t.fox".into(), text, is_mod: false }]).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
    let mut session = Session::new(built.code, natives).unwrap();
    assert!(session.step(vec![]), "{:?}", session.fault());
    session
}

fn view_error(session: &Session) -> &str {
    assert!(session.overlay.is_empty());
    &session.view_errors[0].message
}

#[test]
fn natives_compute_values_and_unit_externs_become_requests() {
    let session = frame("stroke(Pen.of(3), 10)", PEN);
    assert!(session.view_errors.is_empty(), "{:?}", session.view_errors);
    let [request] = session.overlay.as_slice() else { panic!("{:?}", session.overlay) };
    assert_eq!(request.name, "t.view.stroke");
    assert_eq!(request.args, [Value::Tuple(vec![Value::Int(3)]), Value::Int(10)]);
}

#[test]
fn value_externs_need_an_implementation() {
    assert_eq!(view_error(&frame("stroke(Pen.of(3), 10)", &[])), "内部错误：运行时没有提供 `t.view.Pen.of`");
    assert_eq!(view_error(&frame("stroke(Pen.of(1), measure(Pen.of(1)))", PEN)), "内部错误：运行时没有提供 `t.view.measure`");
    assert_eq!(view_error(&frame("stroke(Pen.of(0), 10)", PEN)), "内部错误：外壳的 `t.view.Pen.of` 不接受这些实参");
}
