//! 装载期对常量和注册表求值，必须与运行时使用同一套语义位置和下游调用窗口。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn base(text: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "absent/stage.fx".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap()
}
fn edited(old: &Release, changes: Value) -> Release {
    let revised = old.edit(&changes).unwrap();
    Release::decode(&revised.encode().unwrap()).unwrap()
}
fn run(version: &Release, entry: &str) -> Value {
    serde_json::to_value(version.observe(entry, &[]).unwrap()).unwrap()["result"].clone()
}

const CALC: &str = "module calc : sim
fn mark(count:inout i32)->i32 { count += 1; count }
fn add(x:i32, y:i32=x+2)->i32 { x+y }
fn compute(x:i32)->i32 {
    var count = 0
    let value = #site add(mark(&count))
    value*10+count
}
const stored:i32 = compute(5)
fn frozen()->i32 { stored }
fn live()->i32 { compute(5) }";

#[test]
fn call_clauses_run_after_arguments_and_preserve_the_lexical_window() {
    let initial = base(CALC);
    for (advice, expected) in [
        ("at #site { replace(a,b) { 10 } }", 101),
        ("at expr #site { replace { 10 } }", 100),
        (
            "at call add { around(a,b) { next(a+host.x,b)+next(a,b) } }",
            131,
        ),
    ] {
        let layer = format!("module change : sim\npatch aroundCall on calc.compute {advice}");
        let revised = edited(&initial, json!([{"add":layer}]));
        assert_eq!(run(&revised, "calc::live"), expected);
        assert_eq!(run(&revised, "calc::frozen"), expected);
    }
}

const STOCK: &str = r#"module stock : sim
stage seed
struct Item { n:i32 }
registry Stock: Item
fn step(x:i32)->i32 { x + 1 }
generate supply in seed { define Stock["first"] = Item { n: step(1) } }
fn total()->i32 {
    var amount = 0
    for (_,item) in Stock { amount += item.n }
    amount
}"#;

#[test]
fn registry_generators_and_their_clauses_are_editable_after_publication() {
    let root = base(STOCK);
    let wrap = "module rates : sim
fn scale(x:i32)->i32 { x*2 }
patch wrap on stock.supply at call step { around(n) { scale(next(n)) } }";
    let bonus = "module tip : sim
patch bonus on rates.wrap at call scale { around(x) { next(x)+3 } }";
    let first = edited(&root, json!([{"add":wrap}]));
    let second = edited(&first, json!([{"add":bonus}]));
    for (version, expected) in [(&root, 2), (&first, 4), (&second, 7)] {
        assert_eq!(run(version, "stock::total"), expected);
        assert_eq!(
            version
                .instantiate()
                .unwrap()
                .invoke("stock::step", &[json!(1)])
                .unwrap(),
            2
        );
    }
    assert!(second.remove(&["rates"]).is_err());
    let clear = "module clear : sim
patch skip on stock.supply { replace { } }";
    let empty = edited(&second, json!([{"add":clear}]));
    for (texts, expected) in [
        (vec![STOCK, wrap, bonus], 7),
        (vec![STOCK, wrap, bonus, clear], 0),
    ] {
        let sources: Vec<_> = texts
            .into_iter()
            .enumerate()
            .map(|(i, text)| SourceFile {
                path: format!("{i}.fx"),
                text: text.into(),
                is_mod: i > 0,
            })
            .collect();
        let mut legacy = faux::run::Session::new(faux::build(&sources).unwrap().code, &[]).unwrap();
        assert_eq!(
            legacy.call("stock.total", vec![]).unwrap(),
            faux::code::Value::Int(expected)
        );
    }
    let rejected = second
        .edit(&json!([{"add":"module late : sim
patch wait on stock.supply { before { yield } }"}]))
        .err()
        .unwrap();
    assert!(rejected.contains("让出"), "{rejected}");
    assert_eq!(run(&empty, "stock::total"), 0);
    assert_eq!(run(&empty.remove(&["clear"]).unwrap(), "stock::total"), 7);
}

#[test]
fn staged_generic_calls_can_reach_published_clauses() {
    let root = base(
        "module choose : sim
fn select<T>(a:T,b:T)->T { a }
fn compute()->i32 { if select(false,true) { select(1,5) } else { 0 } }
const stored:i32 = compute()
fn frozen()->i32 { stored }",
    );
    let revised = edited(
        &root,
        json!([{"add":"module swap : sim
fn apply<T>(x:T)->T { x }
patch flip on choose.select { around(a,b) { apply(next(b,a)) } }"}]),
    );
    let nested = edited(
        &revised,
        json!([{"add":"module undo : sim
patch keep on swap.flip at call apply { around(x) { next(host.a) } }"}]),
    );
    for (version, expected) in [(&root, 0), (&revised, 5), (&nested, 0)] {
        assert_eq!(run(version, "choose::compute"), expected);
        assert_eq!(run(version, "choose::frozen"), expected);
    }
}

#[test]
fn a_pure_builtin_boundary_uses_the_same_plan_when_frozen() {
    let root = Release::compile(&[
        SourceFile {
            path: "absent/core.fx".into(),
            text: include_str!("../../std/core.fx").into(),
            is_mod: false,
        },
        SourceFile {
            path: "absent/calc.fx".into(),
            text: "module calc : sim
fn compute()->i32 { max(3,8) }
const stored:i32 = compute()
fn frozen()->i32 { stored }"
                .into(),
            is_mod: false,
        },
    ])
    .unwrap();
    let revised = edited(
        &root,
        json!([{"add":"module cap : sim
patch adjust on std.core.max { around(a,b) { next(a,a) } }"}]),
    );
    for (version, expected) in [(&root, 8), (&revised, 3)] {
        assert_eq!(run(version, "calc::compute"), expected);
        assert_eq!(run(version, "calc::frozen"), expected);
    }
}

#[test]
fn staged_dynamic_inout_overlap_is_checked_before_replacement_and_next() {
    let source = "module calc : sim
fn bump(a:inout i32,b:inout i32)->i32 { a+=1; b+=2; a+b }
fn compute(i:i32)->i32 {
    var items=[3,7]
    bump(&items[0], &items[i])
}
const stored:i32 = compute(1)
fn frozen()->i32 { stored }";
    let root = base(source);
    let replace = "module cap : sim
patch skip on calc.compute at call bump { replace(a,b) { 17 } }";
    let retarget = "module wrap : sim
patch collide on calc.compute at call bump {
    around(a,b) { next(&host.items[1], &host.items[host.i]) }
}";
    assert_eq!(run(&root, "calc::frozen"), 13);
    assert_eq!(
        run(&edited(&root, json!([{"add":replace}])), "calc::frozen"),
        17
    );
    for edits in [
        json!([{"add":replace},{"revise":"calc::stored","body":"{ compute(0) }"}]),
        json!([{"add":retarget}]),
    ] {
        let failure = root
            .edit(&edits)
            .and_then(|r| r.instantiate().map_err(|e| format!("{e:?}")))
            .err()
            .unwrap();
        assert!(failure.contains("位置重叠"), "{failure}");
    }
}
