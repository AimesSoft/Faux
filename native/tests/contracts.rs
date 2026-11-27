use faux_native::{ir::*, island::*};
#[test]
fn golden() {
    let mut fun = Fun::new("twice", Sig(Ty::I(32), vec![Ty::I(32)]));
    let arg = fun.arg(0);
    let sum = fun.bin("add", &arg, &arg);
    fun.ret(&sum);
    assert_eq!(fun.finish(), include_str!("twice.ll"));
}
#[test]
#[should_panic(expected = "定义不支配使用")]
fn sibling_use() {
    let mut fun = Fun::new("invalid", Sig(Ty::I(32), vec![]));
    let yes = fun.block();
    let no = fun.block();
    fun.branch(&int(1, 1), yes, no);
    fun.enter(yes);
    let sum = fun.bin("add", &int(32, 1), &int(32, 2));
    fun.ret(&sum);
    fun.enter(no);
    fun.ret(&sum);
    fun.finish();
}
#[test]
#[should_panic(expected = "运算类型不同")]
fn bad_type() {
    let mut fun = Fun::new("invalid", Sig(Ty::I(32), vec![]));
    fun.bin("add", &int(8, 0), &int(32, 0));
}
#[test]
#[should_panic(expected = "目标签名不符")]
fn bad_signature() {
    let mut module = Module::default();
    let mut fun = Fun::new("invalid", Sig(Ty::I(32), vec![]));
    let val = fun.call("callee", &Sig(Ty::I(32), vec![]), &[]);
    fun.ret(&val);
    module.add(fun);
    module.declare("callee", Sig(Ty::I(32), vec![Ty::I(8)]));
    module.finish();
}
#[test]
fn change_one_fact() {
    let target = "arm64-apple-ios";
    let (_, versions) = build(true, target, 17);
    let old = world(17);
    let new = world(19);
    assert_eq!(
        old.iter()
            .filter(|(key, value)| new.get(*key) != Some(value))
            .count(),
        1
    );
    for cert in versions.as_array().unwrap() {
        assert!(usable(cert, &old, target));
        assert_eq!(
            usable(cert, &new, target),
            !matches!(
                cert["version"]["symbol"].as_str().unwrap(),
                "math" | "calls"
            )
        );
    }
}
