//! 装载期对常量和注册表求值，必须与运行时使用同一套语义位置和下游调用窗口。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn base(text: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "absent/stage.fox".into(),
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
                path: format!("{i}.fox"),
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
            path: "absent/core.fox".into(),
            text: include_str!("../../std/core.fox").into(),
            is_mod: false,
        },
        SourceFile {
            path: "absent/calc.fox".into(),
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

#[test]
fn binding_clauses_finish_before_the_following_statements() {
    let root = base(
        "module fees : sim
fn amount()->i32 {
    var base=1
    #charge: let due = base + 1
    due*10 + base
}
const stored:i32=amount()
fn frozen()->i32 { stored }",
    );
    for (clause, expected) in [
        ("after { host.base += 4 }", 25),
        ("around { host.base+=1; next(); host.base+=4 }", 36),
    ] {
        let patch =
            format!("module tax : sim\npatch bump on fees.amount at #charge {{ {clause} }}");
        let revised = edited(&root, json!([{"add":patch}]));
        assert_eq!(run(&revised, "fees::amount"), expected);
        assert_eq!(run(&revised, "fees::frozen"), expected);
    }
}

#[test]
fn extended_variants_use_the_explicit_case_before_the_payload_fallback() {
    let root = base(
        "module fees : sim
enum Price { Free, Paid(i32) }
fn charge(n:i32)->Price { Price.Paid(n) }
fn total(value:Price)->i32 { match value { Price.Free=>0, Price.Paid(n)=>n } }
fn amount()->i32 { total(charge(1))+total(charge(0)) }
const stored:i32=amount()
fn frozen()->i32 { stored }",
    );
    let extend = "module tax : sim
use fees.*
extend Price { Pair(x:i32,y:i32) else if x==0 { Price.Free } else { Price.Paid(x+y) } }
patch pair on fees.charge { replace(n) { Price.Pair(n,3) } }";
    let first = edited(&root, json!([{"add":extend}]));
    let branch = "module chargeback : sim
use fees.*
fn extra(x:i32)->i32 { x+5 }
patch pair on fees.total at match Price { case Price.Pair(x,y) { extra(x+y) } }";
    let second = edited(&first, json!([{"add":branch}]));
    let third = edited(
        &second,
        json!([{"add":"module bonus : sim
patch twice on chargeback.pair at call extra { around(n) { next(n)*2 } }"}]),
    );
    for (version, expected) in [(&root, 1), (&first, 4), (&second, 17), (&third, 34)] {
        assert_eq!(run(version, "fees::amount"), expected);
        assert_eq!(run(version, "fees::frozen"), expected);
    }
}

#[test]
fn value_clauses_can_surround_a_match_while_cases_extend_the_selection() {
    let root = base(
        "module fees : sim
enum Price { Free, Paid(i32) }
fn charge(n:i32)->Price { Price.Paid(n) }
fn total(value:Price)->i32 { #cost match value { Price.Free=>0, Price.Paid(n)=>n } }
fn amount()->i32 { total(charge(4)) }
const stored:i32=amount()
fn frozen()->i32 { stored }",
    );
    let branch = "module tax : sim
use fees.*
extend Price { Pair(x:i32,y:i32) else Price.Free }
patch pair on fees.charge { replace(n) { Price.Pair(n,3) } }
patch cases on fees.total at match Price { case Price.Pair(x,y) { x+y } }";
    let first = edited(&root, json!([{"add":branch}]));
    let second = edited(
        &first,
        json!([{"add":"module bonus : sim
patch cost on fees.total at #cost { around { next()*2 } }"}]),
    );
    for (version, expected) in [(&root, 4), (&first, 7), (&second, 14)] {
        assert_eq!(run(version, "fees::amount"), expected);
        assert_eq!(run(version, "fees::frozen"), expected);
    }
}

#[test]
fn case_return_leaves_just_the_new_arm_and_preserves_lexical_captures() {
    let root = base(
        "module fees : sim
enum Price { Free, Paid(i32) }
fn charge(n:i32)->Price { Price.Paid(n) }
fn total(value:Price)->i32 {
    let fee=9
    let result = #cost match value { Price.Free=>0, Price.Paid(n)=>n }
    result+1
}
fn amount()->i32 { total(charge(4)) }
const stored:i32=amount()
fn frozen()->i32 { stored }",
    );
    let branch = "module tax : sim
use fees.*
extend Price { Pair(x:i32,y:i32) else Price.Free }
patch pair on fees.charge { replace(n) { Price.Pair(n,3) } }
patch cases on fees.total at match Price { case Price.Pair(x,y) { return x+y+host.fee } }
patch cost on fees.total at #cost { around { next()*2 } }";
    let version = edited(&root, json!([{"add":branch}]));
    assert_eq!(run(&version, "fees::amount"), 33);
    assert_eq!(run(&version, "fees::frozen"), 33);
}

#[test]
fn downstream_returns_keep_their_lexical_destination() {
    let root = base(
        "module fees : sim
fn total(n:i32)->i32 {
    let cost = #cost if n<0 { return 7 } else { n }
    cost+1
}
fn amount()->i32 { total(-1)*10 + total(2) }
const stored:i32=amount()
fn frozen()->i32 { stored }",
    );
    let branch = "module tax : sim
patch cost on fees.total at #cost { around { let original = next(); return original*2 } }";
    let version = edited(&root, json!([{"add":branch}]));
    assert_eq!(run(&version, "fees::frozen"), 75);
    assert_eq!(run(&version, "fees::amount"), 75);
}

#[test]
fn a_case_guard_runs_only_after_pattern_match_and_can_resume_matching_or_fall_back() {
    let host = "module fees : sim
enum Price { Free, Paid(i32) }
fn total(p:Price)->i32 { match p { Price.Free=>0, Price.Paid(n)=>n } }
fn show(n:i32)->Price { Price.Paid(n) }
fn amount()->i32 { total(show(2)) }
fn other()->i32 { total(Price.Free) }";
    let extension = "module tax : sim
use fees.*
extend Price { Extra(n:i32) else Price.Paid(n+1) }
patch issue on fees.show { replace(n){ Price.Extra(n) } }
var flag:i32=0
fn set(n:i32){ flag=n }
fn check()->bool { 4/flag==2 }
patch special when check() on fees.total at match Price { case Price.Extra(x) { return x*5 } }
patch second when flag==1 on fees.total at match Price { case Price.Extra(x) { x*3 } }";
    let program = edited(&base(host), json!([{"add":extension}]));
    let mut service = program.instantiate().unwrap();
    assert_eq!(service.invoke("fees::other", &[]).unwrap(), 0);
    for (flag, result) in [(1, 6), (2, 10), (4, 3)] {
        service.invoke("tax::set", &[json!(flag)]).unwrap();
        assert_eq!(service.invoke("fees::amount", &[]).unwrap(), result);
    }
    let disabled = edited(
        &program,
        json!([{"revise":"tax::special","condition":true,"body":"{ false }"}]),
    );
    assert_eq!(run(&disabled, "fees::amount"), 3);
}

#[test]
fn case_guards_use_the_same_selection_order_when_evaluating_a_constant() {
    let host = "module fees : sim
enum Price { Free, Paid(i32) }
fn total(p:Price)->i32 { match p { Price.Free=>0, Price.Paid(n)=>n } }
fn show(n:i32)->Price { Price.Paid(n) }
fn amount()->i32 { total(show(2)) }
const saved:i32=amount()
fn frozen()->i32 { saved }";
    let extension = "module tax : sim
use fees.*
extend Price { Extra(n:i32) else Price.Paid(n+1) }
patch issue on fees.show { replace(n){ Price.Extra(n) } }
fn enabled()->bool { true }
patch special when enabled() on fees.total at match Price { case Price.Extra(x) { x*5 } }";
    let program = edited(&base(host), json!([{"add":extension}]));
    let disabled = edited(
        &program,
        json!([{"revise":"tax::enabled","body":"{ false }"}]),
    );
    for (version, result) in [(&program, 10), (&disabled, 3)] {
        assert_eq!(run(version, "fees::amount"), result);
        assert_eq!(run(version, "fees::frozen"), result);
    }
}

#[test]
fn a_separately_installed_module_cannot_make_a_case_guard_mutate_the_world() {
    let host = "module fees : sim
enum Price { Free, Paid(i32) }
var count:i32=0
fn enabled()->bool { count==0 }
fn total(p:Price)->i32 { match p { Price.Free=>0, Price.Paid(n)=>n } }";
    let guard = "module tax : sim
use fees.*
extend Price { Extra(n:i32) else Price.Paid(n+1) }
patch special when enabled() on fees.total at match Price { case Price.Extra(x) { x*5 } }";
    let update = "module late : sim
patch count on fees.enabled { before { fees.count+=1 } }";
    let mut graph = edited(&base(host), json!([{"add":guard}]))
        .modules()
        .to_vec();
    graph.push(edited(&base(host), json!([{"add":update}])).modules()[1].clone());
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let error = faux_pipeline::load(graph, &script)
        .err()
        .expect("impure guard accepted");
    assert!(
        error.contains("when") && error.contains("tax::special"),
        "{error}"
    );
}
