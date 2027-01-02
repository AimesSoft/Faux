//! 改函数和方法的签名。同模块的状态、其他函数、补丁和注册项的身份不随之改变，
//! 含义会变的旧用法须由作者确认。每次派生后都从归档重开，确认记录足以继续编辑。
use faux::SourceFile;
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};

const SERVICE: &str = include_str!("../../examples/evolving/service.fox");
const RULE: &str = include_str!("../../examples/evolving/rule.fox");
const CORRECTION: &str = include_str!("../../examples/evolving/correction.fox");
const RECEIVE: &str = "service::receive";

const SHOP: &str = "module shop : sim
var total:i32 = 0
var rate:i32 = 3
var marks:i32 = 0
struct Row { n:i32 }
fn mark(n:i32)->i32 { marks = marks * 10 + n; n }
fn price(item:i32, count:i32)->i32 { item * count }
fn sell(item:i32)->i32 { total += price(item, 2); total }
fn scaled(n:i32)->i32 { let f = fn(x:i32) { x + 1 }; f(n) * rate }
fn Row.cost(self:Row)->i32 { price(self.n, 1) + rate }
fn row(n:i32)->i32 { Row{n:n}.cost() }
fn read()->i32 { total }
";

fn file(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    }
}

fn shop() -> Vec<SourceFile> {
    vec![file("shop", SHOP, false)]
}

fn layered() -> Vec<SourceFile> {
    vec![
        file("service", SERVICE, false),
        file("rule", RULE, true),
        file("correction", CORRECTION, true),
    ]
}

fn compile(files: &[SourceFile]) -> Release {
    reopened(&Release::compile_project(files).unwrap())
}

fn reopened(release: &Release) -> Release {
    let archive = release.encode().unwrap();
    let full = Release::decode(&archive).unwrap();
    let source = Release::decode_project(&release.encode_project().unwrap()).unwrap();
    for fresh in [&full, &source] {
        assert_eq!(fresh.version(), release.version());
        assert_eq!(fresh.project_revision(), release.project_revision());
        assert_eq!(fresh.encode().unwrap(), archive);
        assert_eq!(
            fresh.project_files().unwrap(),
            release.project_files().unwrap()
        );
    }
    source
}

fn derive(base: &Release, files: &[SourceFile], extra: Value) -> Result<Release, String> {
    base.with_project_files(files, &Default::default(), &extra)
}

fn apply(base: &Release, files: &[SourceFile]) -> Release {
    let next = derive(base, files, json!([])).unwrap();
    next.check_project_base(base).unwrap();
    assert_eq!(next.project_files().unwrap(), files);
    reopened(&next)
}

fn replaced(files: &[SourceFile], at: usize, pairs: &[(&str, &str)]) -> Vec<SourceFile> {
    let mut files = files.to_vec();
    for (from, to) in pairs {
        assert_eq!(files[at].text.matches(from).count(), 1, "{from}");
        files[at].text = files[at].text.replace(from, to);
    }
    files
}

fn origin(release: &Release, name: &str) -> Value {
    let origin = release.inspect(name).unwrap()["origin"].clone();
    assert!(!origin.is_null(), "{name}");
    origin
}

fn names(release: &Release) -> Vec<String> {
    let all = release.inspect("").unwrap();
    ["definitions", "packages", "members"]
        .iter()
        .flat_map(|field| all[field].as_array().unwrap().clone())
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
}

/// 除 changed 列出的函数及其匿名函数外，每个定义的来源都不变。
fn retained(base: &Release, next: &Release, changed: &[&str]) {
    let mut reintroduced = vec![];
    for name in names(base) {
        let old = origin(base, &name);
        let owner = old["owner"].as_str().unwrap_or(&name);
        if changed.contains(&owner) {
            assert_ne!(old, origin(next, &name), "{name}");
            assert_eq!(old["ordinal"], origin(next, &name)["ordinal"], "{name}");
            reintroduced.push(name);
        } else {
            assert_eq!(old, origin(next, &name), "{name}");
        }
    }
    reintroduced.sort();
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!(reintroduced), "{impact}");
    assert_eq!(impact["removed"], json!([]), "{impact}");
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

fn failure(base: &Release, files: &[SourceFile]) -> Value {
    let error = derive(base, files, json!([])).err().unwrap();
    serde_json::from_str(&error).unwrap_or_else(|_| json!({"error":error}))
}

fn message(report: &Value) -> &str {
    report["error"].as_str().unwrap()
}

#[test]
fn optional_parameters_at_the_end_keep_every_identity_and_the_running_state() {
    let base = compile(&shop());
    for (what, edits, expected) in [
        (
            "尾部新增",
            vec![(
                "count:i32)->i32 { item * count }",
                "count:i32, extra:i32 = 5)->i32 { item * count + extra }",
            )],
            [27, 12],
        ),
        (
            "只加形参不改体",
            vec![("count:i32)->", "count:i32, extra:i32 = 5)->")],
            [22, 7],
        ),
        (
            "默认值引用前面的形参和状态",
            vec![(
                "count:i32)->i32 { item * count }",
                "count:i32, extra:i32 = item + rate, more:i32 = extra * 2)->i32 { item * count + more }",
            )],
            [48, 21],
        ),
        (
            "已有形参可以省略",
            vec![
                ("count:i32)->", "count:i32 = 2)->"),
                ("price(item, 2)", "price(item)"),
            ],
            [22, 7],
        ),
        (
            "方法",
            vec![(
                "self:Row)->i32 { price(self.n, 1) + rate }",
                "self:Row, times:i32 = 2)->i32 { price(self.n, times) + rate }",
            )],
            [22, 11],
        ),
    ] {
        let files = replaced(&shop(), 0, &edits);
        let next = apply(&base, &files);
        retained(&base, &next, &[]);
        assert!(origin(&next, "shop::price").get("addition").is_none());
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke("shop::sell", &[json!(1)]).unwrap(), 2);
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(
            live.invoke("shop::sell", &[json!(10)]).unwrap(),
            expected[0],
            "{what}"
        );
        assert_eq!(
            live.invoke("shop::row", &[json!(4)]).unwrap(),
            expected[1],
            "{what}"
        );
        // 回到原版时累计值保留，签名的历史不影响状态。
        let plan = live.prepare_release(&base, Default::default()).unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke("shop::read", &[]).unwrap(), expected[0]);
    }
}

#[test]
fn an_incompatible_signature_only_reintroduces_that_function() {
    let base = compile(&shop());
    for (what, edits, changed, sold) in [
        (
            "新增必填",
            vec![
                (
                    "count:i32)->i32 { item * count }",
                    "count:i32, extra:i32)->i32 { item * count + extra }",
                ),
                ("price(item, 2)", "price(item, 2, 7)"),
                ("price(self.n, 1)", "price(self.n, 1, 0)"),
            ],
            "shop::price",
            29,
        ),
        (
            "删去形参",
            vec![
                (
                    "(item:i32, count:i32)->i32 { item * count }",
                    "(item:i32)->i32 { item * 9 }",
                ),
                ("price(item, 2)", "price(item)"),
                ("price(self.n, 1)", "price(self.n)"),
            ],
            "shop::price",
            92,
        ),
        (
            "改类型",
            vec![
                (
                    "(item:i32, count:i32)->i32 { item * count }",
                    "(item:i32, count:i64)->i32 { item * 4 }",
                ),
                ("price(item, 2)", "price(item, count: 2)"),
                ("price(self.n, 1)", "price(self.n, count: 1)"),
            ],
            "shop::price",
            42,
        ),
        (
            "改结果类型",
            vec![("fn read()->i32 { total }", "fn read()->i64 { 1 }")],
            "shop::read",
            22,
        ),
        (
            "匿名函数的外层改签名",
            vec![("fn scaled(n:i32)->i32", "fn scaled(n:i32, more:i32)->i32")],
            "shop::scaled",
            22,
        ),
        (
            "方法",
            vec![
                ("fn Row.cost(self:Row)", "fn Row.cost(self:Row, more:i32)"),
                (".cost()", ".cost(1)"),
            ],
            "shop::Row.cost",
            22,
        ),
    ] {
        let files = replaced(&shop(), 0, &edits);
        let next = apply(&base, &files);
        retained(&base, &next, &[changed]);
        assert!(origin(&next, changed)["addition"].is_string(), "{what}");
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke("shop::sell", &[json!(1)]).unwrap(), 2);
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(
            live.invoke("shop::sell", &[json!(10)]).unwrap(),
            sold,
            "{what}"
        );
        // 写回原来的签名仍是一次新的引入，之后的函数体修订沿用它。
        let back = apply(&next, &shop());
        retained(&next, &back, &[changed]);
        assert_ne!(origin(&back, changed), origin(&base, changed), "{what}");
        let edited = apply(
            &back,
            &replaced(&shop(), 0, &[("{ total }", "{ total + 1 }")]),
        );
        retained(&back, &edited, &[]);
    }
}

#[test]
fn calls_that_still_type_check_must_keep_their_meaning() {
    let base = compile(&shop());
    // 交换两个同类型的形参，或让字面量改按另一种类型定型，都能通过类型检查。
    for (edits, confirm) in [
        (
            vec![("(item:i32, count:i32)", "(count:i32, item:i32)")],
            vec![
                ("price(item, 2)", "price(item: item, count: 2)"),
                ("price(self.n, 1)", "price(count: 1, item: self.n)"),
            ],
        ),
        (
            vec![(
                "(item:i32, count:i32)->i32 { item * count }",
                "(item:i32, count:i64)->i32 { item * 4 }",
            )],
            vec![
                ("price(item, 2)", "price(item, count: 2)"),
                ("price(self.n, 1)", "price(self.n, count: 1)"),
            ],
        ),
    ] {
        let mut files = replaced(&shop(), 0, &edits);
        Release::compile_project(&files).unwrap();
        for (at, pair) in confirm.iter().enumerate() {
            // 尚未改写的调用全部列出，改过的不再列。
            let report = failure(&base, &files);
            assert!(message(&report).contains("shop::price"), "{report}");
            for (i, (text, _)) in confirm.iter().enumerate() {
                let line = SHOP.lines().position(|line| line.contains(text)).unwrap() + 1;
                let listed = message(&report).contains(&format!("shop.fox:{line}:"));
                assert_eq!(listed, i >= at, "{report}");
            }
            files = replaced(&files, 0, &[*pair]);
        }
        let next = apply(&base, &files);
        retained(&base, &next, &["shop::price"]);
    }

    // 省略的实参在调用处依次求值，形参换序会改变副作用的先后。
    let source = |params: &str| {
        let extra = format!(
            "fn both(a:i32, {params})->i32 {{ a + b + c }}\nfn run()->i32 {{ marks = 0; both(0); marks }}\n"
        );
        vec![file("shop", &format!("{SHOP}{extra}"), false)]
    };
    let base = compile(&source("b:i32 = mark(1), c:i32 = mark(2)"));
    assert_eq!(call(&base, "shop::run", &[]), 12);
    let swapped = source("c:i32 = mark(2), b:i32 = mark(1)");
    assert_eq!(
        call(
            &Release::compile_project(&swapped).unwrap(),
            "shop::run",
            &[]
        ),
        21
    );
    assert!(message(&failure(&base, &swapped)).contains("shop::both"));
    // 不再求有副作用的默认值也要确认，字面常量可以直接删去。
    let removed = replaced(&source("b:i32 = mark(1)"), 0, &[("a + b + c", "a + b")]);
    assert!(message(&failure(&base, &removed)).contains("shop::both"));
    let plain = compile(&source("b:i32 = mark(1), c:i32 = 2"));
    let next = apply(&plain, &removed);
    retained(&plain, &next, &["shop::both"]);
    assert_eq!(call(&next, "shop::run", &[]), 1);
}

#[test]
fn every_kind_of_use_is_compared_with_the_new_signature() {
    let host = "module host : sim
struct Item { n:i32 }
enum Kind { Value(i32) }
registry Stock:Item
form entry for Stock { count:n }
fn area(w:i32, h:i32)->i32 pure { w * 10 + h }
fn plain()->i32 { 0 }
var kept:i32 = 0
";
    let edited = host.replace("area(w:i32, h:i32)", "area(h:i32, w:i32)");
    for (what, item) in [
        (
            "匿名函数",
            "fn use_it()->i32 { let f = fn(x:i32) { area(x, 2) }; f(1) }",
        ),
        (
            "带标签的调用",
            "struct Row { n:i32 = #size area(1, 2) }\nfn use_it()->i32 { #sum area(1, 2) + Row{}.n }",
        ),
        (
            "变体回退",
            "extend host.Kind { Extra(n:i32) else host.Kind.Value(area(n, 2)), More(n:i32) else host.Kind.Value(#size area(n, 2)) }",
        ),
        (
            "字段默认值",
            "struct Row { n:i32 = area(1, 2) }\nfn use_it()->i32 { Row{}.n }",
        ),
        ("扩展字段", "extend host.Item { more:i32 = area(1, 2) }"),
        ("形参默认值", "fn use_it(n:i32 = area(1, 2))->i32 { n }"),
        ("常量", "const size:i32 = area(1, 2)"),
        ("状态初值", "var size:i32 = area(1, 2)"),
        (
            "登记",
            "define host.Stock.first = host.Item { n:area(1, 2) }",
        ),
        ("登记形式", "entry first count area(1, 2)"),
        (
            "补丁",
            "patch up on host.plain { map(v) { v + area(1, 2) } }",
        ),
        (
            "条件",
            "patch up when area(1, 2) > 0 on host.plain { map(v) { v + 1 } }",
        ),
        (
            "恒假条件",
            "patch up when area(1, 2) > 90 on host.plain { map(v) { v + 1 } }",
        ),
        ("数值调整", "patch up on host.plain { add area(1, 2) }"),
        ("任务", "task use_it() { yield; host.kept = area(1, 2) }"),
        (
            "方法",
            "fn host.Item.use_it(self:host.Item)->i32 { area(self.n, 2) }",
        ),
        (
            "实现",
            "interface Size { fn size(self)->i32 }\nimpl Size for host.Item { fn size(self)->i32 { area(self.n, 2) } }",
        ),
    ] {
        let user = format!("module user : sim\nuse host.*\n{item}\n");
        let files = [file("host", host, false), file("user", &user, true)];
        // 有些位置本来就不能调用函数。
        let Ok(base) = Release::compile_project(&files) else {
            assert!(["数值调整", "常量"].contains(&what), "{what}");
            continue;
        };
        let draft = [file("host", &edited, false), files[1].clone()];
        let report = failure(&base, &draft);
        assert!(
            message(&report).contains("host::area") && message(&report).contains("user.fox:"),
            "{what}: {report}"
        );
        // 写明实参名以后，两份程序的取值相同。
        let named = item.replace("area(1, 2)", "area(w: 1, h: 2)");
        let named = named.replace("area(self.n, 2)", "area(w: self.n, h: 2)");
        let named = named.replace("area(x, 2)", "area(w: x, h: 2)");
        let named = named.replace("area(n, 2)", "area(w: n, h: 2)");
        let named = format!("module user : sim\nuse host.*\n{named}\n");
        let next = apply(&base, &[draft[0].clone(), file("user", &named, true)]);
        assert_eq!(origin(&base, "host::kept"), origin(&next, "host::kept"));
        // 末尾新增可选形参时，任何位置都不用改。
        let grown = host.replace("h:i32)", "h:i32, d:i32 = 3)");
        let next = apply(&base, &[file("host", &grown, false), files[1].clone()]);
        retained(&base, &next, &[]);
    }
}

#[test]
fn a_new_parameter_cannot_take_over_a_name_used_in_the_body() {
    let base = compile(&shop());
    let shadowed = replaced(
        &shop(),
        0,
        &[("fn scaled(n:i32)", "fn scaled(n:i32, rate:i32 = 1)")],
    );
    assert_eq!(
        call(
            &Release::compile_project(&shadowed).unwrap(),
            "shop::scaled",
            &[json!(2), json!(1)]
        ),
        3
    );
    let report = failure(&base, &shadowed);
    assert!(
        message(&report).contains("rate") && message(&report).contains("shop.fox:9:"),
        "{report}"
    );
    // 换个名字，或在同一份草稿里改写函数体。
    let renamed = replaced(
        &shop(),
        0,
        &[("fn scaled(n:i32)", "fn scaled(n:i32, by:i32 = 1)")],
    );
    retained(&base, &apply(&base, &renamed), &[]);
    let written = replaced(&shadowed, 0, &[("f(n) * rate", "f(n) * rate + 0")]);
    let next = apply(&base, &written);
    assert_eq!(call(&next, "shop::scaled", &[json!(2), json!(7)]), 21);

    // 删去形参后，体内的引用不能改指同名的状态。
    let text = SHOP.replace("fn read()", "fn local(rate:i32)->i32 { rate }\nfn read()");
    let base = compile(&[file("shop", &text, false)]);
    let lost = [file(
        "shop",
        &text.replace("local(rate:i32)", "local()"),
        false,
    )];
    Release::compile_project(&lost).unwrap();
    let report = failure(&base, &lost);
    assert!(message(&report).contains("rate"), "{report}");
}

#[test]
fn patches_follow_a_compatible_signature_or_are_adapted_in_the_same_draft() {
    let files = layered();
    let base = compile(&files);
    assert_eq!(call(&base, RECEIVE, &[json!("two")]), 5);
    // weight 的调用由 correction 包住，多出的实参仍要由作者决定怎样下传。
    let grown = replaced(
        &files,
        1,
        &[(
            "weight(value: i32) -> i32 { value * 2 }",
            "weight(value: i32, by: i32 = 2) -> i32 { value * by }",
        )],
    );
    let report = failure(&base, &grown);
    assert!(
        message(&report).contains("correction.fox:3:") && message(&report).contains('2'),
        "{report}"
    );
    let adapted = replaced(
        &grown,
        2,
        &[(
            "around(value) { next(value) + 3 }",
            "around(value, by) { next(value, by + 1) + 3 }",
        )],
    );
    let next = apply(&base, &adapted);
    retained(&base, &next, &[]);
    assert_eq!(call(&next, RECEIVE, &[json!("two")]), 6);
    assert_eq!(
        next.inspect("correction::premium").unwrap()["explicitlyRetargeted"],
        false
    );
    // 之后只改通知体，仍是同一条补丁。
    let later = replaced(&adapted, 2, &[("+ 3", "+ 5")]);
    let last = apply(&next, &later);
    retained(&next, &last, &[]);
    assert_eq!(call(&last, RECEIVE, &[json!("two")]), 8);

    // 不接收实参的通知不必改写，选中的位置不变。
    let mapped = replaced(
        &files,
        2,
        &[("around(value) { next(value) + 3 }", "map(v) { v + 3 }")],
    );
    let base = compile(&mapped);
    let mut grown = grown.clone();
    grown[2] = mapped[2].clone();
    let next = apply(&base, &grown);
    retained(&base, &next, &[]);
    assert_eq!(call(&next, RECEIVE, &[json!("two")]), 5);
}

#[test]
fn a_patch_on_a_resigned_function_is_confirmed_by_its_author() {
    let host = "module host : sim
var seen:i32 = 0
fn step(n:i32, by:i32)->i32 { #out (n + by) }
fn read()->i32 { #first step(1, 2) + step(3, 4) }
";
    let layer = "module layer : sim
var hits:i32 = 0
patch entry on host.step { before { hits += 1 } }
patch inner on host.step at expr #out { map(v) { v * 10 } }
patch used on host.read at #first { map(v) { v + 100 } }
fn count()->i32 { hits }
";
    let files = [file("host", host, false), file("layer", layer, true)];
    let base = compile(&files);
    assert_eq!(call(&base, "host::read", &[]), 200);
    let draft = replaced(
        &files,
        0,
        &[
            (
                "(n:i32, by:i32)->i32 { #out (n + by) }",
                "(n:i32, by:i64)->i32 { #out (n + 1) }",
            ),
            ("step(1, 2)", "step(1, by: 2)"),
            ("step(3, 4)", "step(3, by: 4)"),
        ],
    );
    let report = failure(&base, &draft);
    let items = report["selectors"].as_array().unwrap();
    let clauses = items.iter().map(|item| item["clause"].as_str().unwrap());
    assert_eq!(
        clauses.collect::<Vec<_>>(),
        ["layer::entry", "layer::inner", "layer::used"]
    );
    assert!(
        items.iter().all(|item| item["kind"] == "signature"),
        "{report}"
    );
    // 单独确认一条还不够，完整的组合经过检查后列出。
    let combination = &report["combinations"][0];
    assert_eq!(
        combination["choices"].as_array().unwrap().len(),
        3,
        "{report}"
    );
    let inner = base.inspect("layer::inner").unwrap()["editableTarget"]["key"].clone();
    let confirm = |names: &[(&str, &str, &str)]| {
        let retarget = names.iter().map(|(clause, target, key)| {
            json!({"retarget":format!("layer::{clause}"),"target":format!("host::{target}"),"key":key})
        });
        Value::Array(retarget.collect())
    };
    let all = [
        ("entry", "step", "$entry"),
        ("inner", "step", inner.as_str().unwrap()),
        ("used", "read", "first"),
    ];
    for missing in 0..all.len() {
        let mut some = all.to_vec();
        some.remove(missing);
        let error = derive(&base, &draft, confirm(&some)).err().unwrap();
        assert!(
            error.contains(&format!("layer::{}", all[missing].0)),
            "{error}"
        );
    }
    let next = reopened(&derive(&base, &draft, confirm(&all)).unwrap());
    retained(&base, &next, &["host::step"]);
    for (clause, ..) in all {
        let info = next.inspect(&format!("layer::{clause}")).unwrap();
        assert_eq!(info["explicitlyRetargeted"], true);
    }
    assert_eq!(
        next.inspect("layer::entry").unwrap()["introducedTargetOrigin"],
        origin(&base, "host::step")
    );
    assert_eq!(call(&next, "host::read", &[]), 160);
    let mut live = base.instantiate().unwrap();
    live.invoke("host::read", &[]).unwrap();
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    live.invoke("host::read", &[]).unwrap();
    assert_eq!(live.invoke("layer::count", &[]).unwrap(), 4);
}

#[test]
fn structured_edits_rewrite_only_the_signature_text() {
    let text = SHOP.replace(
        "fn price(item:i32, count:i32)->i32 { item * count }",
        "fn price(item:i32, // 单价\n    count:i32)->i32 {\n    // 小计\n    item * count\n}",
    );
    let base = compile(&[file("shop", &text, false)]);
    let info = base.inspect("shop::price").unwrap();
    assert_eq!(info["editableSignature"], info["introducedSignature"]);
    for (header, old, new) in [
        (
            "fn price(item:i32, count:i32, extra:i32 = 1, last:bool = true)->i32",
            "count:i32)",
            "count:i32, extra: i32 = 1, last: bool = true)",
        ),
        (
            "fn price(item:i32, count:i32 = 4)->i32",
            "count:i32)",
            "count: i32 = 4)",
        ),
    ] {
        let edit = json!([{"signature":"shop::price","declaration":header}]);
        let (change, next) = base.preview(&edit).unwrap();
        assert!(change.edits()[0]["declaration"]["decl"].is_object());
        let next = reopened(&next);
        assert_eq!(
            next.project_files().unwrap()[0].text,
            text.replace(old, new)
        );
        retained(&base, &next, &[]);
        let saved: faux_pipeline::release::Change =
            serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
        assert_eq!(
            base.derive(&saved).unwrap().encode().unwrap(),
            next.encode().unwrap()
        );
        // 引入时的头部可以原样放回，撤回后没有旧调用需要确认。
        let undo = json!([{"signature":"shop::price",
            "declaration":next.inspect("shop::price").unwrap()["introducedSignature"]}]);
        let back = reopened(&next.edit(&undo).unwrap());
        retained(&next, &back, &["shop::price"]);
        assert_eq!(call(&back, "shop::sell", &[json!(3)]), 6);
    }
    // 没有形参的函数，以及只改形参的一条通知。
    let next = base
        .edit(
            &json!([{"signature":"shop::read","declaration":"fn read(plus:i32 = 0)->i32"},
            {"revise":"shop::read","body":"{ total + plus }"}]),
        )
        .unwrap();
    let written = reopened(&next).project_files().unwrap();
    assert_eq!(
        written[0].text,
        text.replace(
            "fn read()->i32 { total }",
            "fn read(plus: i32 = 0)->i32 { total + plus }"
        )
    );
    let layer = compile(&layered());
    let next = layer
        .edit(&json!([
            {"signature":"rule::weight","declaration":"fn weight(value: i32, by: i32 = 2) -> i32"},
            {"revise":"rule::weight","body":"{ value * by }"},
            {"signature":"correction::premium","declaration":"around(value, by)"},
            {"revise":"correction::premium","body":"{ next(value, by) + 3 }"}
        ]))
        .unwrap();
    let next = reopened(&next);
    retained(&layer, &next, &[]);
    assert_eq!(call(&next, RECEIVE, &[json!("two")]), 5);

    for (edit, part) in [
        (
            json!({"signature":"shop::price","declaration":"fn price(item:i32, count:i32)->i32"}),
            "没有变化",
        ),
        (
            json!({"signature":"shop::price","declaration":"fn cost(item:i32, count:i32)->i32"}),
            "cost",
        ),
        (
            json!({"signature":"shop::price","declaration":"fn price(item:i32)->i32 { item }"}),
            "shop::price",
        ),
        (
            json!({"signature":"shop::none","declaration":"fn none()"}),
            "找不到",
        ),
        (
            json!({"signature":"other::price","declaration":"fn price()"}),
            "模块",
        ),
        (
            json!({"signature":"shop::price","declaration":"fn price(item:i32, count:i32, z:i32=1)->i32","defaults":["z"]}),
            "z",
        ),
    ] {
        let error = base.edit(&json!([edit])).err().unwrap();
        assert!(error.contains(part), "{edit}: {error}");
    }
    let edit = json!({"signature":"shop::price","declaration":"fn price(item:i32, count:i32, z:i32=1)->i32"});
    assert!(
        base.edit(&json!([edit, edit]))
            .err()
            .unwrap()
            .contains("重复")
    );
    assert!(
        base.edit(&json!([{"remove":"shop"},{"add":text},edit]))
            .is_err()
    );
}

#[test]
fn rewriting_a_header_leaves_comments_and_the_other_parts_alone() {
    let text = "module notes : sim
// 开头
fn a( x:i32 )->i32 {
  // 体内
  x + 1
}
fn b( // 形参
  x:i32 ) {
  // 空结果
  let y = x
}
interface S {
  // 说明
  fn p()->i32 // 尾注
  fn q(self, k:i32)->i32
}
struct R { n:i32 }
impl S for R {
  fn p()->i32 { 1 }
  fn q(self, k:i32)->i32 { // 体
    k }
}
fn run()->i32 { a(1) }
";
    let base = compile(&[file("notes", text, false)]);
    let replaced = |pairs: &[(&str, &str)]| {
        pairs.iter().fold(text.to_owned(), |text, (from, to)| {
            assert!(text.contains(from), "{from}");
            text.replace(from, to)
        })
    };
    let revise = |name: &str, body: &str| json!({"revise":format!("notes::{name}"),"body":body});
    let sign =
        |name: &str, head: &str| json!({"signature":format!("notes::{name}"),"declaration":head});
    for (edits, expected) in [
        (
            json!([sign("a", "fn a(x:i32)->i32 nosuspend")]),
            replaced(&[("x:i32 )->i32 {", "x:i32 ) -> i32 nosuspend {")]),
        ),
        (
            json!([sign("b", "fn b<T>(x:i32)->i32"), revise("b", "{ x }")]),
            replaced(&[
                ("fn b( //", "fn b<T>( //"),
                ("x:i32 ) {", "x:i32 ) -> i32 {"),
                ("let y = x", "x"),
            ]),
        ),
        (
            json!([sign("a", "private fn a(x:i32)->i32")]),
            replaced(&[("fn a(", "private fn a(")]),
        ),
        (
            json!([
                sign("a", "fn a()->i32"),
                revise("a", "{ 1 }"),
                revise("run", "{ a() }")
            ]),
            replaced(&[("( x:i32 )", "(  )"), ("x + 1", "1"), ("a(1)", "a()")]),
        ),
        // 接口的每个方法和它的实现分别改写。
        (
            json!([
                sign("S", "interface S { fn p(z:i32)\n fn q(self, k:i32)->i32 }"),
                sign("$impl.4.p", "fn p(z:i32)"),
                revise("$impl.4.p", "{ }")
            ]),
            replaced(&[
                ("fn p()->i32 //", "fn p(z: i32) //"),
                ("fn p()->i32 { 1 }", "fn p(z: i32) {}"),
            ]),
        ),
    ] {
        let next = reopened(&base.edit(&edits).unwrap());
        assert_eq!(next.project_files().unwrap()[0].text, expected, "{edits}");
    }
    // 增减形参时，留下来的形参和它们之间的注释都不动。
    let money = "module money : sim
fn f(a:i32, // 单位是分
     b:i32, c:i32 = 3)->i32 { a + b }
";
    let release = compile(&[file("money", money, false)]);
    for (head, body, from, to) in [
        ("a:i32, b:i32", "b + a", ", c:i32 = 3", ""),
        ("a:i32, c:i32 = 3", "a", "b:i32, ", ""),
        ("b:i32, c:i32 = 3", "b", "a:i32, // 单位是分\n     ", ""),
        (
            "a:i32",
            "a",
            ", // 单位是分\n     b:i32, c:i32 = 3",
            " // 单位是分\n     ",
        ),
        (
            "z:i32, a:i32, b:i32, c:i32 = 3",
            "a + z",
            "f(a",
            "f(z: i32, a",
        ),
        (
            "a:i32, b:i32, d:i32, c:i32 = 3",
            "a + d",
            "b:i32, ",
            "b:i32, d: i32, ",
        ),
        ("a:i64, b:i32, c:i32 = 3", "b", "a:i32", "a: i64"),
        (
            "a:i32, b:i32, c:i32 = 3, d:i32 = 4",
            "a + d",
            "c:i32 = 3",
            "c:i32 = 3, d: i32 = 4",
        ),
    ] {
        let edits = json!([{"signature":"money::f","declaration":format!("fn f({head})->i32")},
            {"revise":"money::f","body":format!("{{ {body} }}")}]);
        let next = reopened(&release.edit(&edits).unwrap());
        let expected = money.replace(from, to);
        let expected = expected.replace("{ a + b }", &format!("{{ {body} }}"));
        assert_eq!(next.project_files().unwrap()[0].text, expected, "{head}");
    }
    let both = "module both : sim
fn f(a:i32,b:i32, // b 的单位是分
     c:i32,d:i32)->i32 { b + c }
fn g(a:i32,)->i32 { 0 }
";
    let release = compile(&[file("both", both, false)]);
    let edits = json!([
        {"signature":"both::f","declaration":"fn f(b:i32,c:i32)->i32"},
        {"signature":"both::g","declaration":"fn g()->i32"}
    ]);
    let next = reopened(&release.edit(&edits).unwrap());
    let expected = both
        .replace("f(a:i32,b", "f(b")
        .replace("c:i32,d:i32", "c:i32")
        .replace("g(a:i32,)", "g()");
    assert_eq!(next.project_files().unwrap()[0].text, expected);
    let hidden = compile(&[file(
        "notes",
        &text.replace("fn a(", "private  fn a("),
        false,
    )]);
    let next = hidden
        .edit(&json!([sign("a", "fn a(x:i32)->i32")]))
        .unwrap();
    assert_eq!(reopened(&next).project_files().unwrap()[0].text, text);
}

#[test]
fn moving_parameters_keeps_their_text_and_the_comments_between_them() {
    for (what, params, head, expected) in [
        (
            "首个移到末尾",
            "a:i32,b:i32, // b 的单位是分\n     c:i32",
            "b:i32,c:i32,a:i32",
            "b:i32, // b 的单位是分\n     c:i32, a:i32",
        ),
        (
            "末尾移到最前",
            "a:i32, // 甲\n     b:i32, // 乙\n     c : i32",
            "c:i32,a:i32,b:i32",
            "c : i32, a:i32, // 甲\n     b:i32 // 乙\n     ",
        ),
        (
            "相邻两个换位",
            "a : i32, // 甲\n     b : i32",
            "b:i32,a:i32",
            "b : i32, a : i32 // 甲\n     ",
        ),
        (
            "移走的形参后面有注释",
            "a:i32, // 甲\n     b:i32, c:i32",
            "b:i32,c:i32,a:i32",
            " // 甲\n     b:i32, c:i32, a:i32",
        ),
        (
            "移走两个并新增一个",
            "a:i32, // 甲\n     b:i32, // 乙\n     c:i32, d:i32, e:i32",
            "z:i32,c:i32,d:i32,e:i32,a:i32,b:i32",
            "z: i32 // 甲\n     , // 乙\n     c:i32, d:i32, e:i32, a:i32, b:i32",
        ),
        (
            "删去没有逗号的末项",
            "a:i32 // 单位是分\n     b:i32",
            "a:i32",
            "a:i32 // 单位是分\n     ",
        ),
        (
            "删去没有逗号的首项",
            "a:i32 // 甲\n     // 乙\n     b:i32",
            "b:i32",
            "// 乙\n     b:i32",
        ),
        (
            "逗号写在注释后面",
            "a:i32 // 甲\n     , b:i32",
            "a:i32",
            "a:i32 // 甲\n      ",
        ),
        (
            "换位并改首个类型",
            "a:i32,b:i32",
            "b:i32,a:i64",
            "b:i32, a: i64",
        ),
        (
            "换位并改两个类型",
            "a:i32,b:i32",
            "b:i64,a:i64",
            "b: i64, a: i64",
        ),
        (
            "前面新增并改首个类型",
            "a:i32, // 甲\n     b:i32",
            "z:i32,a:i64,b:i32",
            "z: i32, a: i64, // 甲\n     b:i32",
        ),
    ] {
        let text = |params: &str| format!("module m : sim\nfn f({params})->i32 {{ 1 }}\n");
        let base = compile(&[file("m", &text(params), false)]);
        let edit = json!([{"signature":"m::f","declaration":format!("fn f({head})->i32")}]);
        let next = reopened(
            &base
                .edit(&edit)
                .unwrap_or_else(|error| panic!("{what}: {error}")),
        );
        assert_eq!(
            next.project_files().unwrap()[0].text,
            text(expected),
            "{what}"
        );
        retained(&base, &next, &["m::f"]);
    }
}

#[test]
fn registered_entries_receive_added_constant_arguments() {
    let base = compile(&shop());
    let step = |files: &[(&str, &str)]| replaced(&shop(), 0, files);
    let first = step(&[(
        "sell(item:i32)->i32 { total += price(item, 2)",
        "sell(item:i32, times:i32 = 5)->i32 { total += price(item, times)",
    )]);
    let second = replaced(&first, 0, &[("times:i32 = 5", "times:i32 = 7")]);
    let state = replaced(&first, 0, &[("times:i32 = 5", "times:i32 = rate")]);
    let resigned = replaced(
        &first,
        0,
        &[
            ("item:i32, times:i32 = 5", "item:i64, times:i32 = 5"),
            ("price(item, times)", "price(1, times)"),
        ],
    );
    let mut live = base.instantiate().unwrap();
    let entry = live.register_entry("shop::sell").unwrap();
    let args = [json!(1)];
    assert_eq!(live.deliver(&entry, &args).unwrap(), 2);
    let mut current = base.clone();
    let mut adopt = |live: &mut faux_pipeline::evolution::Instance<'_>, files: &[SourceFile]| {
        let next = apply(&current, files);
        let plan = live
            .prepare_project(&current, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        current = next;
    };
    adopt(&mut live, &first);
    // 同一版本里再次投递也要补齐，直接调用仍按完整签名。
    assert_eq!(live.deliver(&entry, &args).unwrap(), 7);
    assert_eq!(live.deliver(&entry, &args).unwrap(), 12);
    assert!(live.deliver(&entry, &[json!(1), json!(1)]).is_err());
    assert!(live.invoke("shop::sell", &args).is_err());
    let full = live.register_entry("shop::sell").unwrap();
    assert_eq!(live.deliver(&full, &[json!(1), json!(1)]).unwrap(), 13);
    adopt(&mut live, &second);
    assert_eq!(live.deliver(&entry, &args).unwrap(), 20);
    // 需要求值的默认值不在宿主侧计算。
    adopt(&mut live, &state);
    assert_eq!(live.deliver(&entry, &args), Err(Error::Stale));
    adopt(&mut live, &shop());
    // 撤下形参使函数重新引入，按旧签名注册的消息不能自动接上。
    assert_eq!(live.deliver(&entry, &args), Err(Error::Stale));
    assert_eq!(
        live.deliver(&full, &[json!(1), json!(1)]),
        Err(Error::Stale)
    );
    adopt(&mut live, &resigned);
    assert_eq!(live.deliver(&entry, &args), Err(Error::Stale));
    assert_eq!(live.invoke("shop::read", &[]).unwrap(), 20);
    // 直接回到注册时的版本，契约又完全相同。
    let plan = live.prepare_release(&base, Default::default()).unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.deliver(&entry, &args).unwrap(), 22);
}

#[test]
fn waiting_tasks_and_stored_functions_keep_the_signature_they_started_with() {
    let text = "module jobs : sim
struct Callbacks { items:[escaping fn(i32)->i32] = [] }
var total:i32 = 0
var saved:Callbacks = default
fn unit(n:i32)->i32 pure { n }
fn keep() {
    let f:escaping fn(i32)->i32 = fn(x:i32) { unit(x) + 1 }
    saved.items = [f]
}
task work() { total += 2; yield; total += unit(1) * 10 }
fn read()->i32 { total }
";
    let base = compile(&[file("jobs", text, false)]);
    let grown = text.replace(
        "unit(n:i32)->i32 pure { n }",
        "unit(n:i32, by:i32 = 3)->i32 pure { n * by }",
    );
    let next = apply(&base, &[file("jobs", &grown, false)]);
    retained(&base, &next, &[]);
    let mut live = base.instantiate().unwrap();
    live.work("jobs::work", &[]).unwrap();
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
    live.drain_once().unwrap();
    live.invoke("jobs::keep", &[]).unwrap();
    let blocked = live.adopt(&plan).unwrap_err().to_string();
    assert!(
        blocked.contains("jobs::saved") && !blocked.contains("异源"),
        "{blocked}"
    );
    assert_eq!(live.invoke("jobs::read", &[]).unwrap(), 12);
    let migration = serde_json::from_value(json!([{"initialize":"jobs::saved"}])).unwrap();
    let plan = live.prepare_project(&base, &next, migration).unwrap();
    live.adopt(&plan).unwrap();
    live.work("jobs::work", &[]).unwrap();
    live.drain_once().unwrap();
    assert_eq!(live.invoke("jobs::read", &[]).unwrap(), 44);
}

#[test]
fn functions_added_later_can_change_their_signature_too() {
    let base = compile(&shop());
    let helper = |head: &str, body: &str| {
        vec![file(
            "shop",
            &format!("{SHOP}fn helper({head})->i32 {{ {body} }}\nfn ask()->i32 {{ helper(2) }}\n"),
            false,
        )]
    };
    let first = apply(&base, &helper("n:i32", "n"));
    let second = apply(&first, &helper("n:i32, by:i32 = 4", "n * by"));
    retained(&first, &second, &[]);
    assert_eq!(call(&second, "shop::ask", &[]), 8);
    let resigned = replaced(&helper("n:i32, by:i64 = 4", "n * 5"), 0, &[]);
    // 省略的默认值改了类型，旧调用须确认。
    assert!(message(&failure(&second, &resigned)).contains("shop::helper"));
    let resigned = replaced(&resigned, 0, &[("helper(2)", "helper(n: 2)")]);
    let third = apply(&second, &resigned);
    retained(&second, &third, &["shop::helper"]);
    // 改过签名的模块还能继续追加函数。
    let mut more = resigned.clone();
    more[0]
        .text
        .push_str("fn after(x:i32 = 1)->i32 { helper(x) }\n");
    let fourth = apply(&third, &more);
    retained(&third, &fourth, &[]);
    assert_eq!(call(&fourth, "shop::ask", &[]), 10);
    let fifth = apply(
        &fourth,
        &replaced(
            &more,
            0,
            &[("after(x:i32 = 1)", "after(x:i32 = 1, y:i32 = 2)")],
        ),
    );
    retained(&fourth, &fifth, &[]);
}

const SHAPES: &str = "module shapes : sim
struct Row { n:i32 }
var kept:i32 = 0
interface Score {
    // 第一项
    fn score(self, by:i32, plus:i32)->i32
    fn other(self)->i32
}
impl Score for Row {
    fn score(self, by:i32, plus:i32)->i32 { self.n * by + plus }
    fn other(self)->i32 { 7 }
}
fn read()->i32 { Row{n:1}.score(2, 3) + Row{n:1}.other() }
fn all<T: Score>(row:T)->i32 { row.score(5, 6) }
fn quiet<T: Score>(row:T)->i32 { 0 }
fn top()->i32 { kept += 1; all(Row{n:2}) + read() + quiet(Row{n:2}) }
";

fn shapes(pairs: &[(&str, &str)]) -> Vec<SourceFile> {
    let mut text = SHAPES.to_owned();
    for (from, to) in pairs {
        assert!(text.contains(from), "{from}");
        text = text.replace(from, to);
    }
    vec![file("shapes", &text, false)]
}

#[test]
fn an_interface_method_changes_with_its_implementations_only() {
    let base = compile(&shapes(&[]));
    assert_eq!(call(&base, "shapes::top", &[]), 28);
    let both = ["shapes::Score", "shapes::$impl.3.score"];
    for (pairs, top) in [
        (
            vec![
                ("plus:i32)", "plus:i32, more:i32)"),
                (".score(2, 3)", ".score(2, 3, 0)"),
                (".score(5, 6)", ".score(5, 6, 0)"),
            ],
            28,
        ),
        (
            vec![
                ("by:i32, plus:i32)", "plus:i32, by:i32)"),
                (".score(2, 3)", ".score(by: 2, plus: 3)"),
                (".score(5, 6)", ".score(plus: 6, by: 5)"),
            ],
            28,
        ),
    ] {
        let next = apply(&base, &shapes(&pairs));
        retained(&base, &next, &both);
        assert_eq!(call(&next, "shapes::top", &[]), top);
        let mut live = base.instantiate().unwrap();
        live.invoke("shapes::top", &[]).unwrap();
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        assert!(plan.blockers().is_empty());
        live.adopt(&plan).unwrap();
        live.invoke("shapes::top", &[]).unwrap();
        // 写回原来的签名仍是一次新的引入。
        let back = apply(&next, &shapes(&[]));
        retained(&next, &back, &both);
    }
    // 没有改写的调用逐处列出，只涉及改了签名的那个方法。
    let swapped = shapes(&[("by:i32, plus:i32)", "plus:i32, by:i32)")]);
    let report = failure(&base, &swapped);
    for part in [
        "shapes::all（shapes.fox:14:32）",
        "shapes::read（shapes.fox:13:18）",
        "接口方法 shapes::Score.score",
    ] {
        assert!(message(&report).contains(part), "{part}: {report}");
    }
    assert!(!message(&report).contains("other"), "{report}");
    // 只改实现方法的承诺，接口不变。公开接口也不改变来源。
    let promised = shapes(&[(
        "fn other(self)->i32 { 7 }",
        "fn other(self)->i32 nosuspend { 7 }",
    )]);
    let next = apply(&base, &promised);
    retained(&base, &next, &["shapes::$impl.3.other"]);
    let hidden = compile(&shapes(&[("interface", "private interface")]));
    let public = apply(&hidden, &shapes(&[]));
    retained(&hidden, &public, &[]);
    retained(
        &public,
        &apply(&public, &shapes(&[("interface", "private interface")])),
        &["shapes::Score"],
    );
}

#[test]
fn implementations_keep_their_names_and_shared_types_when_a_method_changes() {
    let text = "module counts : sim
interface Tag { fn tag(self)->i32 }
struct Row { n:i32 }
var kept:i32 = 0
impl<T: Tag, const N: i32> Count for [T; N] { fn count(self, k:i32)->i32 { N + k } }
interface Count { fn count(self, k:i32)->i32 }
impl Tag for Row { fn tag(self)->i32 { self.n } }
fn total(rows:[Row; 2])->i32 { rows.count(1) }
fn run()->i32 { total([Row{n:1}, Row{n:2}]) }
";
    let base = compile(&[file("counts", text, false)]);
    assert_eq!(call(&base, "counts::run", &[]), 3);
    let edited = text
        .replace("count(self, k:i32)", "count(self, k:i32, j:i32)")
        .replace("N + k", "N + k + j")
        .replace("rows.count(1)", "rows.count(1, 5)");
    // 同一份草稿还在未命名的实现前面插入一个类型，实现仍按原来的编号记录。
    let inserted = edited.replace("struct Row", "struct Before { b:i32 = 1 }\nstruct Row");
    for draft in [&edited, &inserted] {
        let next = apply(&base, &[file("counts", draft, false)]);
        retained(&base, &next, &["counts::Count", "counts::$impl.3.count"]);
        assert_eq!(call(&next, "counts::run", &[]), 8);
    }
    // 实现的泛型和约束属于 impl，随它重新引入。
    let next = apply(
        &base,
        &[file(
            "counts",
            &text.replace("<T: Tag, const", "<T, const"),
            false,
        )],
    );
    assert_ne!(origin(&base, "counts::kept"), origin(&next, "counts::kept"));
}

#[test]
fn other_modules_keep_their_sources_when_an_interface_changes() {
    let lib = "module lib : sim
interface Score { fn score(self, by:i32)->i32 }
var kept:i32 = 0
fn sum<T: Score>(row:T)->i32 { row.score(3) }
";
    let user = "module user : sim
use lib.*
struct Row { n:i32 }
var mine:i32 = 1
impl Score for Row { fn score(self, by:i32)->i32 { self.n * by } }
fn run()->i32 { lib.sum(Row{n:2}) + Row{n:1}.score(4) }
";
    let files = |lib: &str, user: &str| vec![file("lib", lib, false), file("user", user, true)];
    let grow = |text: &str| {
        text.replace("by:i32)", "by:i32, more:i32)")
            .replace("score(3)", "score(3, 1)")
            .replace("score(4)", "score(4, 1)")
    };
    let base = compile(&files(lib, user));
    let grown = files(&grow(lib), &grow(user));
    let next = apply(&base, &grown);
    retained(&base, &next, &["lib::Score", "user::$impl.2.score"]);
    // 对方新写的实现、约束和调用都没有见过新签名。
    for (item, allowed) in [
        (
            "struct Col { n:i32 }\nimpl Score for Col { fn score(self, by:i32)->i32 { self.n } }",
            false,
        ),
        ("fn two<T: Score>(row:T)->i32 { 1 }", false),
        ("fn two()->i32 { Row{n:1}.score(9) }", false),
        ("fn two()->i32 { mine }", true),
    ] {
        let other = files(lib, &format!("{user}{item}\n"));
        for (left, right) in [(&grown, &other), (&other, &grown)] {
            let result = merged(&base, &apply(&base, left), right);
            match (result, allowed) {
                (Ok(next), true) => assert_eq!(call(&next, "user::run", &[]), 10),
                (Err(error), false) => assert!(error.contains("合并冲突"), "{item}: {error}"),
                (result, _) => panic!("{item}: {:?}", result.err()),
            }
        }
    }
    // 独立编制的变更同样核对声明头中写到的接口。
    let base = base.without_project();
    let resign = base
        .change(&json!([
            {"signature":"lib::Score","declaration":"interface Score { fn score(self, by:i32, more:i32)->i32 }"},
            {"signature":"user::$impl.2.score","declaration":"fn score(self, by:i32, more:i32)->i32"},
            {"revise":"lib::sum","body":"{ row.score(3, 1) }"},
            {"revise":"user::run","body":"{ lib.sum(Row{n:2}) + Row{n:1}.score(4, 1) }"}
        ]))
        .unwrap();
    for (add, allowed) in [
        ("fn two<T: lib.Score>(row:T)->i32 { 1 }", false),
        ("fn two()->i32 { 1 }", true),
    ] {
        let add = base
            .change(&json!([{"add":format!("module more : sim\n{add}")}]))
            .unwrap();
        for order in [[&resign, &add], [&add, &resign]] {
            let result = base.derive_batch(&order.map(Clone::clone));
            assert_eq!(result.is_ok(), allowed, "{:?}", result.err());
        }
    }
}

#[test]
fn adding_methods_and_external_functions_follow_their_own_rules() {
    // 增删接口方法会改变每份实现，仍随模块重新引入。
    let base = compile(&shapes(&[]));
    let more = shapes(&[
        (
            "other(self)->i32\n",
            "other(self)->i32\n    fn last(self)->i32\n",
        ),
        ("{ 7 }\n", "{ 7 }\n    fn last(self)->i32 { 8 }\n"),
    ]);
    let next = apply(&base, &more);
    assert_ne!(origin(&base, "shapes::kept"), origin(&next, "shapes::kept"));
    // 宿主按签名提供外部函数，这里看不到实现，加可选形参也要重新确认。
    let text = "module host : sim\nvar kept:i32 = 0\nextern fn tick(n:i32)->i32\n";
    let base = compile(&[file("host", text, false)]);
    let host = text.replace("tick(n:i32)", "tick(n:i32, by:i32 = 1)");
    let next = apply(&base, &[file("host", &host, false)]);
    retained(&base, &next, &["host::tick"]);
}

const TABLE: &str = "module table : sim
struct Action { apply:sim fn(i32,i32)->i32 }
registry Actions:Action
form actionrow for Actions { body:apply }
var kept:i32 = 0
actionrow record(a:i32,b:i32)->i32 { a*10+b }
fn read()->i32 { record(1,2) }
fn all()->i32 { kept += 1; var t = 0; for (_, row) in Actions { let g = row.apply; t += g(1,2) }; t }
";

#[test]
fn a_registered_callback_changes_without_its_table_or_module() {
    let base = compile(&[file("table", TABLE, false)]);
    let edit = |pairs: &[(&str, &str)]| replaced(&[file("table", TABLE, false)], 0, pairs);
    // 登记按位置调用回调，形参换序能通过类型检查，直接调用的含义却变了。
    let swapped = edit(&[("record(a:i32,b:i32)", "record(b:i32,a:i32)")]);
    let fresh = Release::compile_project(&swapped).unwrap();
    assert_eq!(call(&fresh, "table::read", &[]), 21);
    let report = failure(&base, &swapped);
    assert!(
        message(&report).contains("table::read（table.fox:7:18）"),
        "{report}"
    );
    assert!(!message(&report).contains("$Actions"), "{report}");
    let renamed = edit(&[
        (
            "record(a:i32,b:i32)->i32 { a*10+b }",
            "record(x:i32,y:i32)->i32 { x*10+y }",
        ),
        ("record(1,2)", "record(x:1,y:2)"),
    ]);
    let next = apply(&base, &renamed);
    retained(&base, &next, &["table::record"]);
    for name in ["table::read", "table::all"] {
        assert_eq!(call(&next, name, &[]), 12);
    }
    let mut live = base.instantiate().unwrap();
    live.invoke("table::all", &[]).unwrap();
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("table::all", &[]).unwrap(), 12);

    // 默认值随新的形参名查询和修订，引入时的头部可以放回。
    let text = TABLE
        .replace("fn(i32,i32)", "fn(i32)")
        .replace(
            "record(a:i32,b:i32)->i32 { a*10+b }",
            "record(n:i32 = 2)->i32 { n }",
        )
        .replace("record(1,2)", "record()")
        .replace("g(1,2)", "g(5)");
    let base = compile(&[file("table", &text, false)]);
    let renamed = text.replace(
        "record(n:i32 = 2)->i32 { n }",
        "record(k:i32 = 2)->i32 { k }",
    );
    // 省略的实参只取字面常量，形参改名不影响这处调用。
    let next = apply(&base, &[file("table", &renamed, false)]);
    retained(&base, &next, &["table::record"]);
    assert!(
        next.inspect("table::record").unwrap()["defaultArguments"]["k"]["introducedBody"]
            .is_object()
    );
    let revised = next
        .edit(&json!([{"revise":"table::record","parameter":"k","body":"{ 7 }"}]))
        .unwrap();
    let revised = reopened(&revised);
    retained(&next, &revised, &[]);
    assert_eq!(call(&revised, "table::read", &[]), 7);
    let written = revised.project_files().unwrap();
    assert_eq!(written[0].text, renamed.replace("k:i32 = 2", "k:i32 = 7"));
    let last = revised
        .edit(&json!([
            {"signature":"table::record","declaration":"fn record(k:i32)->i32"},
            {"revise":"table::read","body":"{ record(3) }"}
        ]))
        .unwrap();
    assert_eq!(call(&reopened(&last), "table::read", &[]), 3);
}

const MANY: &str = "module many : sim
fn f(a:i32, b:i32)->i32 { a*10+b }
fn read()->i32 { f(1,2) + f(3,4) }
fn value()->i32 { let g = f; g(1,2) }
fn none()->i32 { 0 }
";

#[test]
fn an_author_confirms_old_uses_one_declaration_at_a_time() {
    let text = MANY;
    let base = compile(&[file("many", text, false)]);
    let draft = |pairs: &[(&str, &str)]| {
        let files = replaced(
            &[file("many", text, false)],
            0,
            &[("f(a:i32, b:i32)", "f(b:i32, a:i32)")],
        );
        replaced(&files, 0, pairs)
    };
    let swapped = draft(&[]);
    let report = failure(&base, &swapped);
    assert!(message(&report).contains("many::value（many.fox:4:27）中的函数值引用"));
    assert_eq!(report["signatures"]["uses"].as_array().unwrap().len(), 3);
    // 报告给出的操作可以直接提交。
    let operations = report["signatures"]["operations"].clone();
    assert_eq!(
        operations,
        json!([{"confirm":"many::f","callers":["many::read","many::value"]}])
    );
    assert_eq!(report["signatures"]["valid"], true);
    let next = reopened(&derive(&base, &swapped, operations).unwrap());
    retained(&base, &next, &["many::f"]);
    assert_eq!(call(&next, "many::read", &[]), 64);
    assert_eq!(call(&next, "many::value", &[]), 21);
    // 确认不留在归档里，再改一次签名仍要确认。
    let back = [file("many", text, false)];
    assert!(message(&failure(&next, &back)).contains("many::read"));

    let confirm = |callers: Value| json!([{"confirm":"many::f","callers":callers}]);
    for (extra, part) in [
        (confirm(json!([])), "没有列出"),
        (confirm(json!(["many::read"])), "many::value"),
        (
            confirm(json!(["many::read", "many::read", "many::value"])),
            "重复",
        ),
        (
            confirm(json!(["many::read", "many::value", "many::none"])),
            "many::none",
        ),
        (
            json!([{"confirm":"many::none","callers":["many::read"]}]),
            "many::none",
        ),
    ] {
        let error = derive(&base, &swapped, extra.clone()).err().unwrap();
        assert!(error.contains(part), "{extra}: {error}");
    }
    // 没有改签名时，确认没有所指。
    let error = derive(&base, &back, confirm(json!(["many::read"])));
    assert!(error.err().unwrap().contains("many::read"));

    // 函数体改写后整段重新编号，原文没有变的那一处仍按旧用法核对，报告草稿中的行列。
    let value = ("let g = f; g(1,2)", "f(a:1, b:2)");
    for (body, listed) in [
        ("f(a:1, b:2) + f(3, 4)", Some("many.fox:3:32")),
        ("0 + f(1,2)", Some("many.fox:3:22")),
        ("f(a:1, b:2) + f(a:3, b:4)", None),
        ("f(2,1) + f(4,3)", None),
    ] {
        let files = draft(&[value, ("f(1,2) + f(3,4)", body)]);
        match listed {
            Some(at) => {
                let report = failure(&base, &files);
                assert!(message(&report).contains(at), "{body}: {report}");
                let uses = report["signatures"]["uses"].as_array().unwrap();
                assert_eq!(uses.len(), 1, "{body}: {report}");
            }
            None => assert_eq!(call(&apply(&base, &files), "many::read", &[]), 46),
        }
    }
    let nested = text.replace("f(1,2) + f(3,4)", "f(f(1,2), f(3,4))");
    let base = compile(&[file("many", &nested, false)]);
    let draft = nested
        .replace("f(a:i32, b:i32)", "f(b:i32, a:i32)")
        .replace("f(f(1,2), f(3,4))", "f(f(a:1, b:2), f(a:3, b:4))")
        .replace("let g = f; g(1,2)", "f(a:1, b:2)");
    let report = failure(&base, &[file("many", &draft, false)]);
    let uses = report["signatures"]["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{report}");
    assert_eq!(uses[0]["at"], "many.fox:3:18");
    // 接收者也不算这次调用的写法。
    let text = "module deal : sim
struct Row { n:i32 }
fn Row.cost(self:Row, by:i32, plus:i32)->i32 { self.n * by + plus }
fn read(n:i32)->i32 { Row{n:n}.cost(2, 1) }
";
    let base = compile(&[file("deal", text, false)]);
    let draft = text
        .replace("by:i32, plus:i32", "plus:i32, by:i32")
        .replace("read(n:i32)->i32 { Row{n:n}", "read(v:i32)->i32 { Row{n:v}");
    let report = failure(&base, &[file("deal", &draft, false)]);
    assert!(
        message(&report).contains("deal::read（deal.fox:4:23）"),
        "{report}"
    );
    let base = compile(&[file("many", MANY, false)]);
    let mut moved = swapped.clone();
    moved[0].text = moved[0].text.replace("sim\n", "sim\n// 说明\n\n").replace(
        "fn read()->i32 { f(1,2)",
        "fn read()->i32 {\n  let 数 = 1\n  f(1,2)",
    );
    let report = failure(&base, &moved);
    for at in ["many.fox:7:3", "many.fox:7:12", "many.fox:8:27"] {
        assert!(message(&report).contains(at), "{at}: {report}");
    }
}

#[test]
fn an_old_call_is_recognized_by_the_arguments_left_in_place() {
    // 交换 f 和方法的两个形参，同时改写 read 的函数体。
    let text = |body: &str| {
        format!(
            "module left : sim
struct R {{ k:i32 }}
fn R.at(self:R, a:i32, b:i32)->i32 {{ self.k*100 + a*10 + b }}
fn R.get(self:R)->i32 {{ self.k }}
fn f(a:i32, b:i32)->i32 {{ a*10 + b }}
fn id(n:i32)->i32 {{ n }}
fn read(n:i32)->i32 {{ {body} }}
"
        )
    };
    let swapped = |body: &str| text(body).replace("a:i32, b:i32", "b:i32, a:i32");
    for (old, new, stale) in [
        ("f(1,2)", "0 + f(1, 2)", true),
        ("f(1,2)", "0 + (f((1), (2)))", true),
        ("f(1,2)", "0 + f(#x 1, 2)", true),
        ("f(1,2)", "0 + ({ let h = fn() { f(1,2) }; h() })", true),
        // 改名、改里层和改接收者都没有重新摆放实参。
        ("({ let q = 5; f(q,2) })", "({ let r = 5; f(r,2) })", true),
        (
            "({ let q = R{k:1}; f(q.get(),2) })",
            "({ let r = R{k:1}; f(r.get(),2) })",
            true,
        ),
        ("f(1,2)", "f(id(1),2)", true),
        ("f(id(1),2)", "f(id(3),2)", true),
        ("R{k:1}.at(1,2)", "R{k:2}.at(1,2)", true),
        // 实参重新摆放、写出名字或全部换过，由作者按新签名写下。
        ("f(1,2)", "f(2,1)", false),
        ("f(1,2)", "f(b:2, a:1)", false),
        ("f(1,2)", "f(3,4)", false),
        ("f(1,2)", "id(3)", false),
    ] {
        let base = compile(&[file("left", &text(old), false)]);
        let draft = [file("left", &swapped(new), false)];
        match (derive(&base, &draft, json!([])), stale) {
            (Ok(next), false) => drop(reopened(&next)),
            (Err(error), true) => assert!(error.contains("left::read"), "{old} {new}: {error}"),
            (result, _) => panic!("{old} {new}: {:?}", result.err()),
        }
    }
    // 给别的实参补上名字，或在末尾多写一个，原位没有动的两个仍按旧签名摆放。
    let tail = |call: &str| {
        format!(
            "module tail : sim
fn f(a:i32, b:i32, c:i32 = 0)->i32 {{ a*10 + b }}
fn read()->i32 {{ {call} }}
"
        )
    };
    for (old, new) in [
        ("f(1,2,3)", "f(1,2,c:3)"),
        ("f(1,2)", "f(1,2,3)"),
        ("f(1,2)", "f(1,2,c:3)"),
    ] {
        let base = compile(&[file("tail", &tail(old), false)]);
        let draft = tail(new).replace("a:i32, b:i32", "b:i32, a:i32");
        let report = failure(&base, &[file("tail", &draft, false)]);
        assert!(
            message(&report).contains("tail::read"),
            "{old} {new}: {report}"
        );
        // 签名没有改到它们时不必确认。
        let required = tail(new).replace("c:i32 = 0", "c:i32");
        apply(&base, &[file("tail", &required, false)]);
    }
    // 同名的 `#` 标签直接对应，别处相近的调用不能代替它。
    let marked = |body: &str| {
        format!(
            "module marked : sim
fn f(a:i32, b:i32, c:i32, d:i32)->i32 {{ a*10 + b }}
fn read()->i32 {{ {body} }}
"
        )
    };
    let old = marked("#x f(1,2,3,4) + #y f(3,4,5,6)");
    let base = compile(&[file("marked", &old, false)]);
    let draft = marked("#x f(1,2,5,6) + #y f(4,3,5,6)").replace("a:i32, b:i32", "b:i32, a:i32");
    let report = failure(&base, &[file("marked", &draft, false)]);
    let uses = report["signatures"]["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{report}");
    assert_eq!(uses[0]["at"], "marked.fox:3:21", "{report}");
    // 只有原样留下的实参要核对。另一个形参换了类型，它的实参已由作者改写。
    let base = compile(&[file("left", &text("f(1,2)"), false)]);
    let typed = text("f(1,id(2))")
        .replace(
            "fn f(a:i32, b:i32)->i32 { a*10 + b }",
            "fn f(a:i32, b:i64)->i32 { a }",
        )
        .replace("fn id(n:i32)->i32 { n }", "fn id(n:i32)->i64 { 7 }");
    let next = apply(&base, &[file("left", &typed, false)]);
    retained(&base, &next, &["left::f", "left::id"]);
}

#[test]
fn an_argument_left_in_place_is_found_however_the_call_is_rewritten() {
    // 交换前两个形参，同时按 new 改写 read。原来的两个实参没有动，改按新签名落到别的形参。
    let swapped = |text: &str| {
        let text = text.replace("a:i32,b:i32", "b:i32,a:i32");
        text.replace("a:i32=0,b:i32=0", "b:i32=0,a:i32=0")
            .replace("a:fix,b:fix", "b:fix,a:fix")
    };
    let tail = "fn f(a:i32,b:i32,c:i32=0)->i32 { a*10+b }";
    let optional = "fn f(a:i32=0,b:i32=0,c:i32=0)->i32 { a*10+b }";
    let sized = "fn f<const N:i32>(a:i32,b:i32)->i32 { N+a*10+b }";
    let plain = "fn f(a:i32,b:i32)->i32 { a*10+b }";
    let fixed = "fn f(a:fix,b:fix)->i32 { if a > b { 21 } else { 12 } }";
    for (what, function, old, new, named, values) in [
        (
            "前面补上具名实参",
            tail,
            "f(1,2)",
            "f(c:3,1,2)",
            "f(c:3,a:1,b:2)",
            (12, 21),
        ),
        (
            "具名实参移到前面",
            tail,
            "f(1,2,c:3)",
            "f(c:3,1,2)",
            "f(c:3,b:2,a:1)",
            (12, 21),
        ),
        (
            "另一处没有实参",
            optional,
            "f(1,2,3)+f()",
            "f(1,2,4)+f()",
            "f(a:1,b:2,c:4)+f()",
            (12, 21),
        ),
        (
            "常量实参加分隔符",
            sized,
            "f::<1000>(1,2)",
            "f::<1_000>(1,2)",
            "f::<1_000>(a:1,b:2)",
            (1012, 1021),
        ),
        (
            "实参加分隔符",
            plain,
            "f(1000,2000)",
            "f(1_000,2_000)",
            "f(a:1_000,b:2_000)",
            (12000, 21000),
        ),
        (
            "实参加零",
            plain,
            "f(1,2)",
            "f(01,002)",
            "f(a:01,b:002)",
            (12, 21),
        ),
        (
            "实参补小数",
            fixed,
            "f(1,2.5)",
            "f(1.0,2.50)",
            "f(a:1.0,b:2.50)",
            (12, 21),
        ),
    ] {
        let text =
            |body: &str| format!("module m : sim\n{function}\nfn read()->i32 {{ {body} }}\n");
        let base = compile(&[file("m", &text(old), false)]);
        assert_eq!(call(&base, "m::read", &[]), values.0, "{what}");
        let draft = [file("m", &swapped(&text(new)), false)];
        let report = failure(&base, &draft);
        let uses = report["signatures"]["uses"].as_array().unwrap();
        assert_eq!(uses.len(), 1, "{what}: {report}");
        assert_eq!(uses[0]["caller"], "m::read", "{what}: {report}");
        let confirm = json!([{"confirm":"m::f","callers":["m::read"]}]);
        let next = reopened(&derive(&base, &draft, confirm).unwrap());
        assert_eq!(call(&next, "m::read", &[]), values.1, "{what}");
        // 写明实参名后不必确认，结果不变。没有改签名时怎样写都可以。
        let next = apply(&base, &[file("m", &swapped(&text(named)), false)]);
        assert_eq!(call(&next, "m::read", &[]), values.0, "{what}");
        let next = apply(&base, &[file("m", &text(new), false)]);
        assert_eq!(call(&next, "m::read", &[]), values.0, "{what}");
    }
    // `#` 标签只在一条声明里区分位置，别的声明中的同名标签与它无关。
    let text = |read: &str, other: &str| {
        format!("module m : sim\n{plain}\nfn read()->i32 {{ {read} }}\n{other}")
    };
    let other = "fn other()->i32 { #x f(a:3,b:4) }\n";
    for other in [other, ""] {
        let base = compile(&[file("m", &text("#x f(1,2)", other), false)]);
        let draft = swapped(&text("f(1,2)", other));
        let report = failure(&base, &[file("m", &draft, false)]);
        let uses = report["signatures"]["uses"].as_array().unwrap();
        assert_eq!(uses.len(), 1, "{report}");
        assert_eq!(uses[0]["caller"], "m::read", "{report}");
    }
}

#[test]
fn a_qualified_name_in_an_argument_is_still_the_same_argument() {
    // 交换两个形参，同时给实参里的名字补上或去掉模块名。指的仍是原来的声明，就不算改写。
    let text = |f: &str, body: &str| {
        format!(
            "module m : sim
const one:i32 = 1
const two:i32 = 2
struct Row {{ n:i32 }}
enum Kind {{ A, B }}
var seen<T>:i32 = 0
fn id(n:i32)->i32 {{ n }}
fn rank(k:Kind)->i32 {{ match k {{ Kind.A => 1, Kind.B => 2 }} }}
fn g(a:Row,b:Row)->i32 {{ a.n*10 + b.n }}
fn k(a:Kind,b:Kind)->i32 {{ rank(a)*10 + rank(b) }}
fn {f}(a:i32,b:i32)->i32 {{ a*10 + b }}
fn read()->i32 {{ {body} }}
"
        )
    };
    let swapped = |f: &str, body: &str| {
        let text = text(f, body).replace("a:i32,b:i32", "b:i32,a:i32");
        text.replace("a:Row,b:Row", "b:Row,a:Row")
            .replace("a:Kind,b:Kind", "b:Kind,a:Kind")
    };
    // 另一个模块的同名函数。
    let other = file(
        "other",
        "module other : sim\nfn id(n:i32)->i32 { n }\n",
        false,
    );
    let files = |text: String| [file("m", &text, false), other.clone()];
    for (old, new, stale, value) in [
        ("f(id(1),id(2))", "f(m.id(1),m.id(2))", true, 21),
        ("f(m.id(1),m.id(2))", "f(id(1),id(2))", true, 21),
        ("f(id(1),2)", "f(m.id(3),2)", true, 23),
        ("f(id(id(1)),id(2))", "f(m.id(id(1)),m.id(2))", true, 21),
        ("f(id(1)+0,id(2)+0)", "f(m.id(1)+0,m.id(2)+0)", true, 21),
        ("f(one,two)", "f(m.one,m.two)", true, 21),
        ("g(Row{n:1},Row{n:2})", "g(m.Row{n:1},m.Row{n:2})", true, 21),
        ("k(Kind.A,Kind.B)", "k(m.Kind.A,m.Kind.B)", true, 21),
        (
            "f(1+seen<Row>,2+seen<Row>)",
            "f(1+m.seen<m.Row>,2+m.seen<m.Row>)",
            true,
            21,
        ),
        // 局部变量遮住原来的声明时，这次调用的原文没有动。
        (
            "f(one,two)",
            "({ let one = 1; let two = 2; f(one,two) })",
            true,
            21,
        ),
        // 换成另一个声明，或重新摆放，由作者按新签名写下。
        ("f(id(1),id(2))", "f(other.id(1),other.id(2))", false, 21),
        ("f(id(1),two)", "f(m.two,m.id(1))", false, 12),
        ("f(id(1),id(2))", "f(b:m.id(2),a:m.id(1))", false, 12),
        ("f(one,two)", "f(m.two,m.one)", false, 12),
        ("k(Kind.A,Kind.B)", "k(m.Kind.B,m.Kind.A)", false, 12),
    ] {
        let base = compile(&files(text("f", old)));
        assert_eq!(call(&base, "m::read", &[]), 12, "{old}");
        // 没有改签名时可以随意加上或去掉模块名。
        apply(&base, &files(text("f", new)));
        let draft = files(swapped("f", new));
        if !stale {
            let next = apply(&base, &draft);
            assert_eq!(call(&next, "m::read", &[]), value, "{new}");
            continue;
        }
        let report = failure(&base, &draft);
        let uses = report["signatures"]["uses"].as_array().unwrap();
        assert_eq!(uses.len(), 1, "{old} {new}: {report}");
        assert_eq!(uses[0]["caller"], "m::read", "{old} {new}: {report}");
        let confirm = report["signatures"]["operations"].clone();
        let next = reopened(&derive(&base, &draft, confirm).unwrap());
        assert_eq!(call(&next, "m::read", &[]), value, "{old} {new}");
    }
    // 同一批里还给外层或里层的函数改名，旧用法照样要确认。
    for (from, to, body) in [
        ("fn f(", "was f fn h(", "h(m.id(1),m.id(2))"),
        ("fn id(", "was id fn same(", "f(m.same(1),m.same(2))"),
    ] {
        let base = compile(&files(text("f", "f(id(1),id(2))")));
        let named = text("f", body).replace(from, to);
        let next = apply(&base, &files(named.clone()));
        assert_eq!(call(&next, "m::read", &[]), 12, "{body}");
        let draft = files(named.replace("a:i32,b:i32", "b:i32,a:i32"));
        let report = failure(&base, &draft);
        let uses = report["signatures"]["uses"].as_array().unwrap();
        assert_eq!(uses.len(), 1, "{body}: {report}");
        let confirm = report["signatures"]["operations"].clone();
        let next = reopened(&derive(&base, &draft, confirm).unwrap());
        assert_eq!(call(&next, "m::read", &[]), 21, "{body}");
    }
}

#[test]
fn calls_through_other_receivers_are_not_paired_with_each_other() {
    let text = SHAPES
        .replace(
            "fn read()",
            "struct Col { n:i32 }
impl Score for Col {
    fn score(self, by:i32, plus:i32)->i32 { self.n }
    fn other(self)->i32 { self.n }
}
fn read()",
        )
        .replace(
            "Row{n:1}.score(2, 3) + Row{n:1}.other()",
            "Row{n:1}.other() + Col{n:2}.other()",
        );
    let base = compile(&[file("shapes", &text, false)]);
    let draft = text
        .replace("plus:i32)", "plus:i32, more:i32)")
        .replace("row.score(5, 6)", "row.score(5, 6, 0)")
        .replace("Col{n:2}.other()", "Col{n:2}.other() + 0");
    let next = apply(&base, &[file("shapes", &draft, false)]);
    assert_eq!(call(&next, "shapes::read", &[]), 9);
    assert_eq!(origin(&base, "shapes::read"), origin(&next, "shapes::read"));
}

#[test]
fn a_patch_on_an_interface_call_does_not_follow_another_implementation() {
    let text = "module rows : sim
struct A { n:i32 = 0 }
struct B { n:i32 = 0 }
interface Score { fn score(self)->i32 }
impl Score for A { fn score(self)->i32 { 1 } }
impl Score for B { fn score(self)->i32 { 2 } }
fn read()->i32 { let x = A{}; #spot x.score() }
";
    let tip = "module tip : sim\npatch up on rows.read at #spot { map(v) { v + 10 } }\n";
    let files = [file("rows", text, false), file("tip", tip, true)];
    let base = compile(&files);
    assert_eq!(call(&base, "rows::read", &[]), 11);
    let draft = replaced(&files, 0, &[("let x = A{}", "let x = B{}")]);
    assert!(derive(&base, &draft, json!([])).is_err());
    let retarget = json!([{"retarget":"tip::up","target":"rows::read","key":"spot"}]);
    let next = reopened(&derive(&base, &draft, retarget).unwrap());
    assert_eq!(call(&next, "rows::read", &[]), 12);
}

#[test]
fn headers_written_as_text_follow_the_same_rules_as_source() {
    // 实现的常量形参与 impl 共用节点，单独写下的头部另行编号。
    let text = "module early : sim
impl<const N:i32> Width for [i32;N] as fixed {
    fn width(self:ref Self)->i32 { N }
}
interface Width { fn width(self:ref Self)->i32 }
struct R { n:i32 }
interface S { fn score(self, k:i32)->i32 }
impl S for R as plain { fn score(self, k:i32)->i32 { self.n + k } }
fn read()->i32 { R{n:1}.score(2) }
";
    let base = compile(&[file("early", text, false)]);
    let sign =
        |name: &str, head: &str| json!([{"signature":format!("early::{name}"),"declaration":head}]);
    let head = "fn width(self:ref Self)->i32 nosuspend";
    let next = base.edit(&sign("fixed.width", head)).unwrap();
    retained(&base, &reopened(&next), &["early::fixed.width"]);
    // 源码里不能这样写的头部，结构化编辑同样拒绝。
    for (name, head, part) in [
        ("plain.score", "fn score(self, k:i32 = 1)->i32", "默认参数"),
        (
            "plain.score",
            "fn score<T>(self, k:i32)->i32",
            "plain.score",
        ),
        (
            "plain.score",
            "private fn score(self, k:i32)->i32",
            "private",
        ),
        (
            "S",
            "interface S { fn other(self, k:i32)->i32 }",
            "接口的方法",
        ),
        (
            "S",
            "interface S { fn score(self, k:i32 = 1)->i32 }",
            "签名",
        ),
    ] {
        for base in [&base, &base.without_project()] {
            let error = base.edit(&sign(name, head)).err().unwrap();
            assert!(error.contains(part), "{head}: {error}");
        }
    }
    for (name, part) in [("plain.score", "默认参数"), ("S", "签名")] {
        let info = base.inspect(&format!("early::{name}")).unwrap();
        let mut head = info["editableSignature"].clone();
        let decl = &mut head["decl"]["kind"];
        let params = match name {
            "S" => &mut decl["Interface"]["methods"][0]["params"],
            _ => &mut decl["Routine"]["params"],
        };
        params[1]["default"] = json!({"id":900,"pos":{"line":1,"col":1},"kind":{"Int":"1"}});
        let edits = json!([{"signature":format!("early::{name}"),"declaration":head}]);
        let error = base.without_project().edit(&edits).err().unwrap();
        assert!(error.contains(part), "{name}: {error}");
    }
    // 登记的回调没有 private，不能悄悄丢掉。
    let table = compile(&[file("table", TABLE, false)]);
    let private =
        json!([{"signature":"table::record","declaration":"private fn record(a:i32,b:i32)->i32"}]);
    let error = table.edit(&private).err().unwrap();
    assert!(error.contains("private"), "{error}");

    // 文本写下的头部也要给出补丁的候选。
    let host =
        "module host : sim\nfn f(a:i32, b:i32)->i32 { a*10+b }\nfn read()->i32 { #one f(1,2) }\n";
    let tip = "module tip : sim\npatch up on host.read at #one { map(v) { v + 100 } }\n";
    let base = compile(&[file("host", host, false), file("tip", tip, true)]);
    let edits = json!([{"signature":"host::f","declaration":"fn f(b:i32,a:i32)->i32"}]);
    let report = base.preview_with_conflicts(&edits).err().unwrap();
    assert_eq!(
        report["signatures"]["operations"].as_array().unwrap().len(),
        1
    );
    assert_eq!(report["selectors"][0]["clause"], "tip::up", "{report}");
    assert_eq!(
        report["selectors"][0]["candidates"][0]["valid"], true,
        "{report}"
    );
}

#[test]
fn a_function_named_in_a_registration_argument_is_still_a_use() {
    let text = |name: &str| {
        format!(
            "module plans : sim
struct Action {{ apply:sim fn(i32,i32)->i32 }}
registry Actions:Action
form plan for Actions {{ using:apply }}
fn record(a:i32,b:i32)->i32 {{ a*10+b }}
plan {name} using record
fn read()->i32 {{ let g = Actions[Actions.{name}].apply; g(1,2) }}
"
        )
    };
    // 登记可以与函数同名，引用是作者写下的。
    for name in ["record", "saved"] {
        let base = compile(&[file("plans", &text(name), false)]);
        assert_eq!(call(&base, "plans::read", &[]), 12);
        let draft = text(name).replace("record(a:i32,b:i32)", "record(b:i32,a:i32)");
        let report = failure(&base, &[file("plans", &draft, false)]);
        let caller = format!("plans::$Actions.{name}（plans.fox:6:");
        assert!(message(&report).contains(&caller), "{report}");
        assert_eq!(report["signatures"]["valid"], true, "{report}");
    }
    // 只改登记的子句，不算改写回调里的引用。
    let text = "module calc : sim
struct Item { n:i32, run:sim fn(i32,i32)->i32 }
registry Items:Item
form item for Items { count:n, body:run }
fn sum(a:i32,b:i32)->i32 { a*10+b }
item first(x:i32,y:i32)->i32 count 3 { sum(a:x,b:y) }
fn read()->i32 { var t = 0; for (_, i) in Items { let g = i.run; t += i.n*100 + g(1,2) }; t }
";
    let files = [file("calc", text, false)];
    let bare = Release::compile(&files).unwrap();
    let change = |edits: Value| bare.change(&edits).unwrap();
    let swap = change(json!([{"signature":"calc::sum","declaration":"fn sum(b:i32,a:i32)->i32"}]));
    for (body, allowed) in [("{ 6 }", true), ("{ sum(0,6) }", false)] {
        let count = change(json!([{"revise":"calc::$Items.first","formArgument":0,"body":body}]));
        for order in [[&swap, &count], [&count, &swap]] {
            match (bare.derive_batch(&order.map(Clone::clone)), allowed) {
                (Ok(next), true) => assert_eq!(call(&next, "calc::read", &[]), 612),
                (Err(error), false) => assert!(error.contains("calc::sum"), "{error}"),
                (result, _) => panic!("{body}: {:?}", result.err()),
            }
        }
    }
    let base = compile(&files);
    let swapped = replaced(&files, 0, &[("sum(a:i32,b:i32)", "sum(b:i32,a:i32)")]);
    let counted = replaced(&files, 0, &[("count 3", "count 6")]);
    for (left, right) in [(&swapped, &counted), (&counted, &swapped)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "calc::read", &[]), 612);
    }
    // 一侧改回调的形参，另一侧改同一条登记的子句，互不影响。
    let text = "module rows : sim
struct Item { n:i32, run:sim fn(i32,i32)->i32 }
registry Items:Item
form item for Items { count:n, body:run }
item first(x:i32,y:i32)->i32 count 3 { x*10+y }
fn read()->i32 { var t = 0; for (_, i) in Items { let g = i.run; t += i.n*100 + g(1,2) }; t }
";
    let files = [file("rows", text, false)];
    let base = compile(&files);
    let renamed = replaced(
        &files,
        0,
        &[(
            "first(x:i32,y:i32)->i32 count 3 { x*10+y }",
            "first(a:i32,b:i32)->i32 count 3 { a*10+b }",
        )],
    );
    let counted = replaced(&files, 0, &[("count 3", "count 6")]);
    for (left, right) in [(&renamed, &counted), (&counted, &renamed)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "rows::read", &[]), 612);
    }
}

#[test]
fn a_confirmation_names_the_method_and_does_not_replace_a_retarget() {
    let text = "module pick : sim
interface Score {
 fn first(self, n:i32)->i32
 fn second(self, n:i32)->i32
}
struct R { k:i32 }
impl Score for R {
 fn first(self, n:i32)->i32 { 1 }
 fn second(self, n:i32)->i32 { 2 }
}
fn read<T: Score>(x:T)->i32 { x.first(1) + x.second(2) }
fn run()->i32 { read(R{k:1}) }
";
    let base = compile(&[file("pick", text, false)]);
    let draft = [file("pick", &text.replace("n:i32)", "n:i64)"), false)];
    let confirm = |method: &str| json!({"confirm":format!("pick::Score.#interface.{method}"),"callers":["pick::read"]});
    let (first, second) = (confirm("first"), confirm("second"));
    for (extra, missing) in [
        (json!([first]), Some("second")),
        (json!([second]), Some("first")),
        (json!([first, second]), None),
    ] {
        let result = derive(&base, &draft, extra);
        match missing {
            Some(name) => assert!(result.err().unwrap().contains(&format!("Score.{name} "))),
            None => assert_eq!(call(&reopened(&result.unwrap()), "pick::run", &[]), 3),
        }
    }

    // 选中同一处调用的补丁另外确认，缺一不可。候选已经带上调用的确认。
    let host =
        "module host : sim\nfn f(a:i32, b:i32)->i32 { a*10+b }\nfn read()->i32 { #one f(1,2) }\n";
    let tip = "module tip : sim\npatch up on host.read at #one { map(v) { v + 100 } }\n";
    let files = [file("host", host, false), file("tip", tip, true)];
    let base = compile(&files);
    let draft = replaced(&files, 0, &[("a:i32, b:i32", "b:i32, a:i32")]);
    let confirm = json!({"confirm":"host::f","callers":["host::read"]});
    let retarget = json!({"retarget":"tip::up","target":"host::read","key":"one"});
    let report = failure(&base, &draft);
    assert_eq!(report["signatures"]["valid"], false, "{report}");
    assert_eq!(report["signatures"]["operations"], json!([confirm]));
    let candidate = &report["selectors"][0]["candidates"][0];
    assert_eq!(candidate["valid"], true, "{report}");
    assert_eq!(candidate["operation"], retarget);
    for (extra, part) in [
        (json!([confirm]), Some("tip::up")),
        (json!([retarget]), Some("host::read")),
        (json!([retarget, confirm]), None),
    ] {
        let result = derive(&base, &draft, extra);
        match part {
            Some(part) => assert!(result.err().unwrap().contains(part)),
            None => assert_eq!(call(&reopened(&result.unwrap()), "host::read", &[]), 121),
        }
    }

    // 一份变更的确认不能用在另一份变更写下的引用上。
    let base = Release::compile(&files[..1]).unwrap();
    let resign = base
        .change(&json!([{"signature":"host::f","declaration":"fn f(b:i32, a:i32)->i32"}, confirm]))
        .unwrap();
    for (edit, allowed) in [
        (
            json!([{"revise":"host::read","body":"{ f(1,2) + 1 }"}]),
            false,
        ),
        (
            json!([{"add":"module more : sim\nfn g()->i32 { host.f(1,2) }"}]),
            false,
        ),
        (
            json!([{"add":"module more : sim\nfn g()->i32 { host.read() }"}]),
            true,
        ),
    ] {
        let other = base.change(&edit).unwrap();
        for order in [[&resign, &other], [&other, &resign]] {
            let result = base.derive_batch(&order.map(Clone::clone));
            assert_eq!(result.is_ok(), allowed, "{edit}: {:?}", result.err());
        }
    }
    // 新写的默认值同样引用旧签名，不能借用另一份变更的确认。
    for (read, confirmed) in [("f(1,2)", true), ("0", false)] {
        let text = host.replace("#one f(1,2)", read);
        let base = Release::compile(&[file("host", &text, false)]).unwrap();
        let mut edits = json!([{"signature":"host::f","declaration":"fn f(b:i32, a:i32)->i32"}]);
        if confirmed {
            edits.as_array_mut().unwrap().push(confirm.clone());
        }
        let resign = base.change(&edits).unwrap();
        for (default, allowed) in [("f(3,4)", false), ("7", true)] {
            let head = format!("fn read(z:i32 = {default})->i32");
            let grow = json!([{"signature":"host::read","declaration":head}]);
            let grow = base.change(&grow).unwrap();
            for order in [[&resign, &grow], [&grow, &resign]] {
                let result = base.derive_batch(&order.map(Clone::clone));
                assert_eq!(result.is_ok(), allowed, "{head}: {:?}", result.err());
            }
        }
    }
    // 保存下来的变更带着确认，可以重放。
    let saved: faux_pipeline::release::Change =
        serde_json::from_str(&serde_json::to_string(&resign).unwrap()).unwrap();
    assert_eq!(call(&base.derive(&saved).unwrap(), "host::read", &[]), 21);
}

#[test]
fn changed_signature_records_are_rejected_when_reopened() {
    let base = compile(&shop());
    let edits = [
        ("(item:i32, count:i32)", "(item:i32, count:i32, extra:i32)"),
        ("price(item, 2)", "price(item, 2, 0)"),
        ("price(self.n, 1)", "price(self.n, 1, 0)"),
    ];
    let next = apply(&base, &replaced(&shop(), 0, &edits));
    let grown = apply(
        &base,
        &replaced(&shop(), 0, &[("count:i32)", "count:i32, extra:i32 = 1)")]),
    );
    // 换序的声明只含原有的节点，合并后的节点上限看不出这份记录有误。
    let edits = [
        ("(item:i32, count:i32)", "(count:i32, item:i32)"),
        ("price(item, 2)", "price(item: item, count: 2)"),
        ("price(self.n, 1)", "price(item: self.n, count: 1)"),
    ];
    let swapped = apply(&base, &replaced(&shop(), 0, &edits));
    type Tamper = fn(&mut Value);
    let changes: [(&str, &Release, Tamper); 8] = [
        ("缺少记录", &next, |intro| {
            intro.as_object_mut().unwrap().remove("signatures");
        }),
        ("批次无效", &next, |intro| {
            intro["signatures"]["shop::price"] = json!(null)
        }),
        ("节点上限不符", &swapped, |intro| {
            intro["signatures"]["price"]["nodes"] = json!(0)
        }),
        ("批次为空", &next, |intro| {
            intro["signatures"]["price"]["batch"] = json!("0")
        }),
        ("多出目标", &next, |intro| {
            intro["signatures"]["price"]["owner"] = json!("shop::read")
        }),
        ("换到别的函数", &next, |intro| {
            let entry = intro["signatures"]["price"].take();
            intro["signatures"] = json!({"sell":entry});
        }),
        ("原签名不兼容", &grown, |intro| {
            let params = &mut intro["file"]["decls"][5]["kind"]["Routine"]["params"];
            assert_eq!(params[1]["binder"]["name"], "count");
            params[1]["binder"]["name"] = json!("amount");
        }),
        ("原签名更长", &grown, |intro| {
            let params = &mut intro["file"]["decls"][5]["kind"]["Routine"]["params"];
            params.as_array_mut().unwrap().remove(0);
        }),
    ];
    for (what, release, tamper) in changes {
        let mut archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
        tamper(&mut archive["introductions"]["shop"]);
        archive.as_object_mut().unwrap().remove("project");
        assert!(Release::decode(&archive.to_string()).is_err(), "{what}");
    }
}

fn merged(base: &Release, current: &Release, draft: &[SourceFile]) -> Result<Release, String> {
    let files = current.merge_project(base, draft)?;
    let next = derive(current, &files, json!([]))?;
    assert_eq!(next.project_files().unwrap(), files);
    Ok(reopened(&next))
}

#[test]
fn merging_keeps_compatible_signatures_and_confirms_the_others() {
    let files = shop();
    let base = compile(&files);
    let edit = |pairs: &[(&str, &str)]| replaced(&files, 0, pairs);
    let grown = edit(&[(
        "count:i32)->i32 { item * count }",
        "count:i32, extra:i32 = 5)->i32 { item * count + extra }",
    )]);
    let caller = edit(&[(
        "fn read()->i32 { total }",
        "fn read()->i32 { total + price(1, 1) }",
    )]);
    let resigned = edit(&[
        (
            "count:i32)->i32 { item * count }",
            "count:i32, extra:i32)->i32 { item * count + extra }",
        ),
        ("price(item, 2)", "price(item, 2, 0)"),
        ("price(self.n, 1)", "price(self.n, 1, 0)"),
    ]);
    let unrelated = edit(&[("x + 1", "x + 2")]);
    for (left, right, expected) in [
        (&grown, &caller, Some(6)),
        (&grown, &unrelated, Some(0)),
        (&resigned, &unrelated, Some(0)),
        // 对方没有见过新签名，写下的调用和函数体都要重新确认。
        (&resigned, &caller, None),
        (
            &resigned,
            &edit(&[("{ item * count }", "{ count * item }")]),
            None,
        ),
        // 两侧各改一处形参，合出的签名没有一方见过。
        (
            &grown,
            &edit(&[
                ("price(item:i32,", "price(item:i32 = 1,"),
                ("count:i32)", "count:i32 = 1)"),
            ]),
            None,
        ),
        // 新形参遮住了对方在体内写下的名字。
        (
            &edit(&[("count:i32)", "count:i32, rate:i32 = 5)")]),
            &edit(&[("{ item * count }", "{ item * count + rate }")]),
            None,
        ),
    ] {
        for (first, second) in [(left, right), (right, left)] {
            let current = apply(&base, first);
            match (merged(&base, &current, second), expected) {
                (Ok(next), Some(read)) => {
                    assert_eq!(call(&next, "shop::read", &[]), read);
                    for name in ["shop::total", "shop::rate", "shop::sell"] {
                        assert_eq!(origin(&base, name), origin(&next, name));
                    }
                }
                // 只有一个文件双方都改过时，合并先交出原文，由随后的派生报告遮蔽。
                (Err(error), None) => assert!(
                    error.contains("合并冲突") || error.contains("改签名后"),
                    "{error}"
                ),
                (result, _) => panic!("{:?}\n{}\n{}", result.err(), first[0].text, second[0].text),
            }
        }
    }
    // 相同的兼容修改不算冲突。
    let mut same = grown.clone();
    same[0].text += "fn mine()->i32 { price(2, 2) }\n";
    let mut other = grown.clone();
    other[0].text = other[0].text.replace("x + 1", "x + 2");
    let next = merged(&base, &apply(&base, &other), &same).unwrap();
    assert_eq!(call(&next, "shop::mine", &[]), 9);
}

#[test]
fn a_caller_that_only_gained_a_default_does_not_conflict_with_another_signature() {
    let text = "module pair : sim
var total:i32 = 0
private fn first(n:i32)->i32 { n + 1 }
fn second(n:i32)->i32 { n + 2 }
fn both(n:i32)->i32 { total += first(n) * second(n); total }
";
    let files = [file("pair", text, false)];
    let base = compile(&files);
    // 草稿没有改写 both，只是它省略的实参多了一个。
    let grown = replaced(
        &files,
        0,
        &[(
            "private fn first(n:i32)->i32 { n + 1 }",
            "fn first(n:i32, by:i32 = 3)->i32 { n + by }",
        )],
    );
    retained(&base, &apply(&base, &grown), &[]);
    let resigned = replaced(
        &files,
        0,
        &[
            (
                "second(n:i32)->i32 { n + 2 }",
                "second(n:i32, k:i32)->i32 { n + k }",
            ),
            ("second(n);", "second(n, 5);"),
        ],
    );
    for (left, right) in [(&grown, &resigned), (&resigned, &grown)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "pair::both", &[json!(1)]), 24);
        assert_eq!(origin(&base, "pair::total"), origin(&next, "pair::total"));
        assert_eq!(origin(&base, "pair::first"), origin(&next, "pair::first"));
    }
    // 两份独立编制的变更也一样，对方确实改写了 both 时才需要一起提交。
    let base = base.without_project();
    let grow = base
        .change(&json!([
            {"signature":"pair::first","declaration":"fn first(n:i32, by:i32 = 3)->i32"},
            {"revise":"pair::first","body":"{ n + by }"}
        ]))
        .unwrap();
    let resign = base
        .change(&json!([
            {"signature":"pair::second","declaration":"fn second(n:i32, k:i32)->i32"},
            {"revise":"pair::second","body":"{ n + k }"},
            {"revise":"pair::both","body":"{ total += first(n) * second(n, 5); total }"}
        ]))
        .unwrap();
    for order in [[&grow, &resign], [&resign, &grow]] {
        let next = base.derive_batch(&order.map(Clone::clone)).unwrap();
        assert_eq!(call(&next, "pair::both", &[json!(1)]), 24);
    }
    // 对方新写的调用在新签名下仍能通过类型检查，含义却没有人核对过。
    let retype = base
        .change(&json!([
            {"signature":"pair::second","declaration":"fn second(n:i64)->i32"},
            {"revise":"pair::second","body":"{ 7 }"},
            {"revise":"pair::both","body":"{ total += first(n) * second(n: 1); total }"}
        ]))
        .unwrap();
    let edit = base
        .change(&json!([{"revise":"pair::first","body":"{ second(4) }"}]))
        .unwrap();
    for order in [[&edit, &retype], [&retype, &edit]] {
        let error = base.derive_batch(&order.map(Clone::clone)).err().unwrap();
        assert!(
            error.contains("pair::first") && error.contains("pair::second 的旧签名"),
            "{error}"
        );
    }
}

#[test]
fn independent_changes_do_not_reuse_a_signature_they_have_not_seen() {
    let base = compile(&layered()).without_project();
    let change = |edits: Value| base.change(&edits).unwrap();
    let grown = change(json!([
        {"signature":"rule::weight","declaration":"fn weight(value: i32, by: i32 = 2) -> i32"},
        {"revise":"rule::weight","body":"{ value * by }"},
        {"signature":"correction::premium","declaration":"around(value, by)"},
        {"revise":"correction::premium","body":"{ next(value, by) + 3 }"}
    ]));
    let user = change(json!([{"add":"module tip : sim\nfn read()->i32 { rule.weight(4) }"}]));
    let next = base.derive_batch(&[grown.clone(), user.clone()]).unwrap();
    assert_eq!(call(&next, "tip::read", &[]), 8);
    assert_eq!(call(&next, RECEIVE, &[json!("two")]), 5);

    let resigned = change(json!([
        {"signature":"service::decode","declaration":"fn decode(message: Text, n: i64) -> i32"},
        {"revise":"service::receive","body":"{ connection.total += decode(message, 1); connection.total }"},
        {"signature":"rule::double","declaration":"around(message, n)"},
        {"revise":"rule::double","body":"{ next(message, n) }"},
        {"retarget":"rule::double","target":"service::decode","key":"$entry"},
        {"retarget":"correction::premium","target":"rule::weight","key":"$entry"}
    ]));
    let body = change(json!([{"revise":"service::decode","body":"{ 9 }"}]));
    for order in [[&resigned, &body], [&body, &resigned]] {
        let error = base.derive_batch(&order.map(Clone::clone)).err().unwrap();
        assert!(error.contains("service::decode"), "{error}");
    }
    let captured = change(
        json!([{"revise":"rule::weight","body":"{ value * by.rate }"}, {"add":"module by : sim\nconst rate:i32 = 3"}]),
    );
    let error = base.derive_batch(&[captured, grown]).err().unwrap();
    assert!(error.contains("rule::weight"), "{error}");
}

#[test]
fn defaults_with_typed_state_and_repeated_values_are_recorded_exactly() {
    let text = "module counts : sim
var seen<T>:i32 = 4
var kept:i32 = 0
fn take(n:i32, by:i32 = seen<i32>)->i32 { kept += n * by; kept }
fn run()->i32 { take(2) }
";
    let base = compile(&[file("counts", text, false)]);
    // 只改默认值，或同时在后面新增形参，引用的状态根都要随声明保存。
    let edits = [
        ("seen<i32>)", "seen<bool>)"),
        ("seen<i32>)", "seen<i32>, more:i32 = seen<u8>)"),
        ("seen<i32>)", "seen<u8> + 1, more:i32 = seen<bool>)"),
    ];
    for (from, to) in edits {
        let next = apply(&base, &[file("counts", &text.replace(from, to), false)]);
        retained(&base, &next, &[]);
        // 删去读取状态的默认值与删去字面常量不同，旧调用须写明实参名确认。
        let resigned = to.contains("more");
        let undo = text.replace("take(2)", if resigned { "take(n: 2)" } else { "take(2)" });
        assert_eq!(
            derive(&next, &[file("counts", text, false)], json!([])).is_err(),
            resigned
        );
        let last = apply(&next, &[file("counts", &undo, false)]);
        let changed: &[&str] = if resigned { &["counts::take"] } else { &[] };
        retained(&next, &last, changed);
        assert_eq!(call(&last, "counts::run", &[]), 8);
    }
    // 同一个默认值不能在两处给出不同的写法。
    let edit = |defaults: Value| {
        json!([
            {"signature":"counts::take","declaration":"fn take(n:i32, by:i32 = 5, more:i32 = 1)->i32","defaults":defaults},
            {"revise":"counts::take","parameter":"by","body":"{ 7 }"}
        ])
    };
    let error = base.edit(&edit(json!([]))).err().unwrap();
    assert!(error.contains("by"), "{error}");
    let next = reopened(&base.edit(&edit(json!(["by"]))).unwrap());
    assert_eq!(call(&next, "counts::run", &[]), 14);
}

#[test]
fn a_wrapped_call_is_confirmed_when_its_positions_name_other_parameters() {
    let host = "module host : sim
fn pick(a:i32, b:i32 = 1, c:i32 = 2)->i32 { a * 100 + b * 10 + c }
fn run()->i32 { #one pick(3) }
";
    let wrap = "module wrap : sim\npatch up on host.run at #one { around(x, y, z) { next(x, y + 4, z) } }\n";
    let files = [file("host", host, false), file("wrap", wrap, true)];
    let base = compile(&files);
    assert_eq!(call(&base, "host::run", &[]), 352);
    // 旧调用本身不受影响，通知按位置收到的却是另外两个形参。
    let draft = replaced(
        &files,
        0,
        &[(
            "b:i32 = 1, c:i32 = 2)->i32 { a * 100 + b * 10 + c }",
            "c:i32 = 2, d:i32 = 5)->i32 { a * 100 + c * 10 + d }",
        )],
    );
    let report = failure(&base, &draft);
    assert!(message(&report).contains("wrap::up"), "{report}");
    let operation = report["selectors"][0]["candidates"][0]["operation"].clone();
    let next = reopened(&derive(&base, &draft, json!([operation])).unwrap());
    assert_eq!(call(&next, "host::run", &[]), 365);
    // 不接收实参的通知不需要确认。
    let files = [
        files[0].clone(),
        file(
            "wrap",
            "module wrap : sim\npatch up on host.run at #one { map(v) { v + 1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let next = apply(&base, &[draft[0].clone(), files[1].clone()]);
    assert_eq!(call(&next, "host::run", &[]), 326);
}

#[test]
fn unchanged_bounds_are_still_compared_after_a_signature_edit() {
    let score = "interface Score { fn score(self)->i32 }\n";
    let lib =
        |name: &str, more: &str| format!("module {name} : sim\n{more}fn {name}_n()->i32 {{ 1 }}\n");
    // 约束是 user 中唯一用到这个接口的地方。
    let user = "module user : sim
use first.*
use second.*
fn total<T: Score>(row:T)->i32 { 1 }
fn run()->i32 { 2 }
";
    let files = [
        file("first", &lib("first", ""), false),
        file("second", &lib("second", score), false),
        file("user", user, false),
    ];
    let base = compile(&files);
    let grown = replaced(&files, 2, &[("(row:T)", "(row:T, by:i32 = 1)")]);
    retained(&base, &apply(&base, &grown), &[]);
    // 同批在先引入的模块里加了同名接口。约束的文字没有变，仍须报告改绑。
    let claimed = replaced(&files, 2, &[("(row:T)->i32", "(row:T)->i32 nosuspend")]);
    for draft in [&files[..], &grown[..], &claimed[..]] {
        let mut draft = draft.to_vec();
        draft[0].text = lib("first", score);
        let report = failure(&base, &draft);
        assert!(
            message(&report).contains("second::Score") && message(&report).contains("first::Score"),
            "{report}"
        );
    }
    // 作者改写了约束，就按新的写法解析。
    let named = replaced(&grown, 2, &[("T: Score", "T: second.Score")]);
    let next = apply(&base, &named);
    retained(&base, &next, &["user::total"]);
}

#[test]
fn a_function_value_keeps_the_order_of_its_parameters() {
    let text = "module values : sim
fn price(a:i32, b:i32)->i32 { a * 10 + b }
fn read()->i32 { let f = price; f(1, 2) }
";
    let base = compile(&[file("values", text, false)]);
    let swapped = text.replace("price(a:i32, b:i32)", "price(b:i32, a:i32)");
    let draft = [file("values", &swapped, false)];
    // 函数类型没有变，按位置调用的结果却不同。
    assert_eq!(call(&base, "values::read", &[]), 12);
    assert_eq!(
        call(
            &Release::compile_project(&draft).unwrap(),
            "values::read",
            &[]
        ),
        21
    );
    let report = failure(&base, &draft);
    assert!(message(&report).contains("values.fox:3:"), "{report}");
    let written = swapped.replace(
        "let f = price",
        "let f = fn(x:i32, y:i32) { price(a: x, b: y) }",
    );
    let next = apply(&base, &[file("values", &written, false)]);
    assert_eq!(call(&next, "values::read", &[]), 12);
}

#[test]
fn publishing_a_private_function_is_compared_with_new_references_in_a_merge() {
    let files = [
        file(
            "first",
            "module first : sim\nprivate fn price()->i32 { 1 }\n",
            false,
        ),
        file(
            "second",
            "module second : sim\nfn price()->i32 { 2 }\n",
            false,
        ),
        file(
            "user",
            "module user : sim\nuse first.*\nuse second.*\nfn read()->i32 { 0 }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let public = replaced(&files, 0, &[("private fn", "fn")]);
    retained(&base, &apply(&base, &public), &[]);
    let called = replaced(&files, 2, &[("{ 0 }", "{ price() }")]);
    for (left, right) in [(&public, &called), (&called, &public)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("first::price") && error.contains("second::price"),
            "{error}"
        );
    }
}

#[test]
fn names_written_by_one_change_are_resolved_beside_the_other_header() {
    let host = "module host : sim\nconst rate:i32 = 7\nfn read()->i32 { 3 }\nfn f(a:i32 = 1)->i32 { a }\nfn run()->i32 { f() }\n";
    let layer = "module layer : sim\nconst k:i32 = 7\npatch p on host.read { map(v) { 0 }, map(v) { v } }\n";
    let base = Release::compile(&[file("host", host, false), file("layer", layer, true)]).unwrap();
    let change = |edits: Value| base.change(&edits).unwrap();
    let both = |a: &faux_pipeline::release::Change, b: &faux_pipeline::release::Change| {
        [[a, b], [b, a]].map(|order| base.derive_batch(&order.map(Clone::clone)))
    };
    let renamed = change(json!([{"signature":"layer::p","declaration":"map(k)"}]));
    let body = change(json!([{"revise":"layer::p","body":"{ k }"}]));
    assert_eq!(call(&base.derive(&body).unwrap(), "host::read", &[]), 7);
    for result in both(&renamed, &body) {
        assert!(result.err().unwrap().contains("layer::p"));
    }
    // 前面形参的默认值看不到后面新增的同名形参，仍引用常量。
    let grown = change(
        json!([{"signature":"host::f","declaration":"fn f(a:i32 = 1, rate:i32 = 2)->i32","defaults":["a"]}]),
    );
    let default = change(json!([{"revise":"host::f","parameter":"a","body":"{ rate }"}]));
    for result in both(&grown, &default) {
        assert_eq!(call(&result.unwrap(), "host::run", &[]), 7);
    }
    let body = change(json!([{"revise":"host::f","body":"{ a + rate }"}]));
    for result in both(&grown, &body) {
        assert!(result.err().unwrap().contains("host::f"));
    }
}

#[test]
fn a_header_does_not_silently_replace_a_revised_function_in_a_default() {
    let text = "module bills : sim
fn bill(n:i32, f:fn(i32)->i32 = fn(x:i32) { x + n })->i32 { f(4) }
fn run()->i32 { bill(3) }
";
    let base = compile(&[file("bills", text, false)]);
    let lambda = base.inspect("bills::bill").unwrap()["anonymous"][0].clone();
    let edit = |defaults: Value| {
        json!([
            {"revise":lambda,"body":"{ x * n }"},
            {"signature":"bills::bill","defaults":defaults,
                "declaration":"fn bill(n:i32, f:fn(i32)->i32 = fn(x:i32) { x + n }, extra:i32 = 0)->i32"}
        ])
    };
    let error = base.edit(&edit(json!([]))).err().unwrap();
    assert!(error.contains("形参 f"), "{error}");
    let next = reopened(&base.edit(&edit(json!(["f"]))).unwrap());
    assert_eq!(call(&next, "bills::run", &[]), 12);
}

#[test]
fn an_entry_from_another_branch_compares_how_each_argument_is_passed() {
    let text = |params: &str| format!("module own : sim\nfn f({params})->i32 {{ 0 }}\n");
    let base = compile(&[file("own", &text(""), false)]);
    let [value, owned, same] = [
        "n:i32 = 0",
        "n:own i32 = 0, k:i32 = 1",
        "n:i32 = 0, k:i32 = 1",
    ]
    .map(|params| apply(&base, &[file("own", &text(params), false)]));
    for (next, expected) in [(&owned, Err(Error::Stale)), (&same, Ok(json!(0)))] {
        let mut live = value.instantiate().unwrap();
        let entry = live.register_entry("own::f").unwrap();
        let plan = live.prepare_release(next, Default::default()).unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.deliver(&entry, &[json!(4)]), expected);
    }
}

#[test]
fn a_new_patch_on_a_call_accepts_a_compatible_signature_from_the_other_side() {
    let host = "module host : sim\nfn f(n:i32)->i32 { n }\nfn run()->i32 { #one f(2) }\n";
    let files = [file("host", host, false)];
    let base = compile(&files);
    let grown = replaced(
        &files,
        0,
        &[("(n:i32)->i32 { n }", "(n:i32, by:i32 = 5)->i32 { n + by }")],
    );
    let patched = |clause: &str| {
        let text = format!("module layer : sim\npatch p on host.run at #one {{ {clause} }}\n");
        vec![files[0].clone(), file("layer", &text, true)]
    };
    for (clause, expected) in [
        ("map(v) { v + 1 }", Some(8)),
        ("around(n) { next(n) + 1 }", None),
    ] {
        for (left, right) in [
            (grown.clone(), patched(clause)),
            (patched(clause), grown.clone()),
        ] {
            let result = merged(&base, &apply(&base, &left), &right);
            assert_eq!(
                result.ok().map(|next| call(&next, "host::run", &[])),
                expected.map(Value::from)
            );
        }
    }
}

#[test]
fn later_modules_record_which_signature_they_were_written_for() {
    // 两支最后的原文相同，改签名的那一次不同。没有工程历史可以区分，只能依靠引入记录。
    let origins = |base: &str, edits: [Value; 2], user: &str, names: [&str; 3]| {
        let base = Release::compile(&[file("lib", base, false)]).unwrap();
        let open = |release: Release| Release::decode(&release.encode().unwrap()).unwrap();
        let [left, right] = edits.map(|edits| {
            let steps = edits.as_array().unwrap();
            let last = steps
                .iter()
                .fold(base.clone(), |last, step| open(last.edit(step).unwrap()));
            let user = json!([{"path":"user.fox","add":format!("module user : sim\n{user}")}]);
            open(last.edit(&user).unwrap())
        });
        let [changed, user, kept] = names;
        assert_eq!(
            left.syntax()[0].1.decls.len(),
            right.syntax()[0].1.decls.len()
        );
        assert_ne!(origin(&left, changed), origin(&right, changed));
        assert_ne!(origin(&left, user), origin(&right, user));
        assert_eq!(origin(&left, kept), origin(&right, kept));
    };
    let sign = json!({"signature":"lib::f","declaration":"fn f(x:i32)->i32"});
    let body = |text: &str| json!({"revise":"lib::f","body":text});
    origins(
        "module lib : sim\nfn f(n:i32)->i32 { n }\nvar kept:i32 = 0\n",
        [
            json!([[sign, body("{ x }")]]),
            json!([[sign, body("{ x + 0 }")], [body("{ x }")]]),
        ],
        "fn down()->i32 { lib.f(1) }",
        ["lib::f", "user::down", "lib::kept"],
    );
    let head = |result: &str| json!([{"signature":"lib::S","declaration":format!("interface S {{ fn p(self)->{result} }}")}]);
    origins(
        "module lib : sim\ninterface S { fn p(self)->i32 }\nvar kept:i32 = 0\n",
        [json!([head("i64")]), json!([head("u8"), head("i64")])],
        "fn down<T: lib.S>(row:T)->i32 { 1 }",
        ["lib::S", "user::down", "lib::kept"],
    );
}

#[test]
fn a_resigned_method_still_records_the_type_it_is_written_on() {
    let base = compile(&layered());
    let archives = ["7", "8"].map(|floor| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = {floor} }}\n");
        let next = apply(&base, &files).without_project();
        let next = next
            .edit(&json!([{"path":"h.fox","add":"module h : sim\nfn service.Band.lift()->i32 { 1 }"}]))
            .unwrap();
        let next = next
            .edit(&json!([{"signature":"h::service.Band.lift","declaration":"fn service.Band.lift(n:i32)->i32"}]))
            .unwrap();
        serde_json::from_str::<Value>(&next.encode().unwrap()).unwrap()
    });
    let open = |archive: &Value| Release::decode(&archive.to_string());
    open(&archives[0]).unwrap();
    let other = archives[1]["introductions"]["h"]["group"][0]["additions"].clone();
    assert!(other["service::Band"].is_string());
    for additions in [json!({}), other] {
        let mut archive = archives[0].clone();
        archive["introductions"]["h"]["group"][0]["additions"] = additions;
        assert!(open(&archive).is_err());
    }
}

#[test]
fn only_the_parts_a_draft_rewrote_must_agree_with_the_other_side() {
    // 一侧让字段换了来源，原文又写回原样。
    let text = "module parts : sim
struct Row { n:i32 = 1, tax:i32 = 3 }
fn f(n:i32 = Row{}.tax)->i32 { n }
fn g()->i32 { 0 }
fn read()->i32 { f() }
";
    let one = |text: &str| vec![file("parts", text, false)];
    let base = compile(&one(text));
    let gone = text.replace(", tax:i32 = 3", "").replace("Row{}.tax", "3");
    let current = apply(&apply(&base, &one(&gone)), &one(text));
    assert_ne!(
        origin(&base, "parts::Row.tax"),
        origin(&current, "parts::Row.tax")
    );
    for (from, to, allowed) in [
        ("Row{}.tax)", "Row{}.tax, more:i32 = 0)", true),
        ("{ n }", "{ n + 0 }", true),
        ("Row{}.tax)", "Row{}.tax, more:i32 = Row{}.tax)", false),
        ("g()->i32 { 0 }", "g()->i32 { Row{}.tax }", false),
    ] {
        let result = merged(&base, &current, &one(&text.replace(from, to)));
        match (result, allowed) {
            (Ok(next), true) => assert_eq!(call(&next, "parts::read", &[]), 3),
            (Err(error), false) => assert!(error.contains("parts::Row.tax"), "{error}"),
            (result, _) => panic!("{to}: {:?}", result.err()),
        }
    }

    // 被调函数多了可选形参，字段和函数体都没有改写。旁边新增的字段和形参也不算改写它们。
    let text = "module near : sim
fn first(n:i32)->i32 { n }
fn second(n:i32)->i32 { n }
struct Row { n:i32 = first(1) + second(1) }
fn both(n:i32)->i32 { first(n) * second(n) }
fn read()->i32 { Row{}.n * 10 + both(1) }
";
    let files = vec![file("near", text, false)];
    let base = compile(&files);
    let grown = replaced(
        &files,
        0,
        &[
            (
                "first(n:i32)->i32 { n }",
                "first(n:i32, k:i32 = 4)->i32 { n + k }",
            ),
            ("second(1) }", "second(1), more:i32 = 0 }"),
            ("both(n:i32)", "both(n:i32, z:i32 = 0)"),
        ],
    );
    let quiet = ("second(n:i32)->i32", "second(n:i32)->i32 nosuspend");
    let resigned = replaced(&files, 0, &[quiet]);
    for (left, right) in [(&grown, &resigned), (&resigned, &grown)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "near::read", &[]), 65);
    }
}

#[test]
fn a_literal_default_may_move_unless_a_patch_runs_in_it() {
    let text = "module order : sim
var marks:i32 = 0
fn mark(n:i32)->i32 { marks = marks*10 + n; n }
fn f(a:i32, b:i32 = #k 1, c:i32 = mark(2))->i32 { a + b + c }
fn read()->i32 { marks = 0; let x = f(a:3); marks }
";
    let tip = "module tip : sim\npatch watch on order.f at #k { map(v) { order.mark(v) } }\n";
    let files = [file("order", text, false), file("tip", tip, true)];
    let moved = (
        "b:i32 = #k 1, c:i32 = mark(2)",
        "c:i32 = mark(2), b:i32 = #k 1",
    );
    let draft = replaced(&files, 0, &[moved]);
    // 字面常量换到后面，求值没有先后可言。
    let plain = compile(&files[..1]);
    let next = apply(&plain, &draft[..1]);
    retained(&plain, &next, &["order::f"]);
    assert_eq!(call(&next, "order::read", &[]), 2);
    // 装在字面量上的补丁会执行别的代码，先后不能改变。
    let base = compile(&files);
    assert_eq!(call(&base, "order::read", &[]), 12);
    let retarget = json!({"retarget":"tip::watch","target":"order::f","key":"k"});
    let error = derive(&base, &draft, json!([retarget])).err().unwrap();
    assert!(error.contains("order::read"), "{error}");
}

#[test]
fn an_untouched_function_value_keeps_its_source_when_its_callee_changes() {
    let lib = "module lib : sim
struct Row { n:i32 }
fn Row.cost(self:Row, k:i32, z:i32 = 0)->i32 { self.n * k }
fn unit(n:i32, z:i32 = 0)->i32 { n }
";
    let user = "module user : sim
fn run()->i32 { let f = fn(x:i32) { lib.Row{n:x}.cost(2) + lib.unit(x) }; f(3) }
";
    let files = [file("lib", lib, false), file("user", user, true)];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[0].text = lib.replace(", z:i32 = 0", "");
    let next = apply(&base, &draft);
    retained(&base, &next, &["lib::Row.cost", "lib::unit"]);
    assert_eq!(call(&next, "user::run", &[]), 9);
}

#[test]
fn signatures_types_fields_and_methods_change_in_the_same_drafts() {
    let text = "module mixed : sim
struct Row { n:i32 = 1 }
var kept:Row = default
impl Show for Row { fn show(self)->i32 { self.n } }
interface Show { fn show(self)->i32 }
fn f(n:i32)->i32 { n }
fn read()->i32 { f(1) + kept.n + kept.show() }
";
    let one = |text: &str| [file("mixed", text, false)];
    let base = compile(&one(text));
    let first = "module mixed : sim
struct Band { floor:i32 = 2 }
struct Row { n:i32 = 1, band:Band = Band{} }
var kept:Row = default
impl Show for Row { fn show(self, k:i32)->i32 { self.n * k } }
interface Show { fn show(self, k:i32)->i32 }
fn f(n:i32, p:Band = Band{})->i32 { n + p.floor }
fn read()->i32 { f(1) + kept.n + kept.show(k:5) }
";
    let next = apply(&base, &one(first));
    retained(&base, &next, &["mixed::$impl.2.show", "mixed::Show"]);
    let second = first
        .replace("f(n:i32, p:Band = Band{})", "f(p:Band, n:i32)")
        .replace("f(1)", "f(p:Band{}, n:1)");
    let third = apply(&next, &one(&second));
    retained(&next, &third, &["mixed::f"]);
    let last = second.replace("band:Band = Band{} }", "band:Band = Band{}, last:i32 = 4 }")
        + "fn Row.band(self:Row)->i32 { 9 }\n";
    let last = apply(&third, &one(&last));
    for name in [
        "mixed::f",
        "mixed::Show",
        "mixed::Band",
        "mixed::kept",
        "mixed::Row.n",
    ] {
        assert_eq!(origin(&third, name), origin(&last, name), "{name}");
    }
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke("mixed::read", &[]).unwrap(), 3);
    let plan = live.prepare_release(&last, Default::default()).unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("mixed::read", &[]).unwrap(), 9);
}

#[test]
fn a_moved_constraint_is_still_paired_with_its_path() {
    let lib =
        |name: &str, more: &str| format!("module {name} : sim\n{more}fn {name}_n()->i32 {{ 1 }}\n");
    let score = "interface Score { fn score(self)->i32 }\n";
    let other = "interface Other { fn other(self)->i32 }\nvar left:i32 = 0\n";
    let state = "var kept:i32 = 0\n";
    let user = "module user : sim
use first.*
use second.*
fn total<T: Score>(row:T)->i32 { 1 }
fn quiet()->i32 touches kept { 1 }
";
    let files = [
        file("first", &lib("first", ""), false),
        file(
            "second",
            &lib("second", &format!("{score}{other}{state}")),
            false,
        ),
        file("user", user, false),
    ];
    let base = compile(&files);
    for (pair, item, path) in [
        (("<T: Score>", "<T: Other + Score>"), score, "Score"),
        (("touches kept", "touches left, kept"), state, "kept"),
    ] {
        let edited = replaced(&files, 2, &[pair]);
        apply(&base, &edited);
        // 约束前面插入了一项，原来那项的写法没有变，提供者却换了。
        let mut draft = edited.clone();
        draft[0].text = lib("first", item);
        let report = failure(&base, &draft);
        for module in ["first", "second"] {
            assert!(
                message(&report).contains(&format!("{module}::{path}")),
                "{report}"
            );
        }
    }
}

#[test]
fn members_that_call_a_changed_function_follow_their_own_declaration() {
    let text = "module cart : sim
fn first(n:i32)->i32 { n }
fn second(n:i32)->i32 { n }
enum Kind { Value(i32) }
extend Kind { Extra(n:i32) else Kind.Value(first(n) + second(n)) }
struct Row { n:i32 = first(1) + second(1) }
var kept:i32 = 0
fn read()->i32 { match Kind.Extra(3) { Kind.Value(n) => n, Kind.Extra(n) => n } + Row{}.n }
";
    let files = [file("cart", text, false)];
    let base = compile(&files);
    let quiet = ("second(n:i32)->i32", "second(n:i32)->i32 nosuspend");
    // 同批追加的同名方法占用变体原来的地址，回退中的调用仍是原来那一处。
    let mut named = replaced(&files, 0, &[quiet]);
    named[0].text += "fn Kind.Extra(self:Kind)->i32 { 0 }\nfn Row.n(self:Row)->i32 { 0 }\n";
    let next = apply(&base, &named);
    assert_eq!(origin(&base, "cart::kept"), origin(&next, "cart::kept"));

    // 另一侧只给被调函数加了可选形参，成员的源码都没有动。
    let grown = replaced(
        &files,
        0,
        &[(
            "first(n:i32)->i32 { n }",
            "first(n:i32, k:i32 = 4)->i32 { n + k }",
        )],
    );
    let resigned = replaced(&files, 0, &[quiet]);
    // 其中一份还追加了与成员同名的方法，成员的地址变了，来源仍相同。
    let mut taken = grown.clone();
    taken[0].text += "fn Kind.Extra(self:Kind)->i32 { 0 }\nfn Row.n(self:Row)->i32 { 0 }\n";
    for grown in [&grown, &taken] {
        for (left, right) in [(grown, &resigned), (&resigned, grown)] {
            let next = merged(&base, &apply(&base, left), right).unwrap();
            assert_eq!(call(&next, "cart::read", &[]), 9);
        }
    }
    // 成员的写法确实改过时仍要确认。
    let written = replaced(
        &grown,
        0,
        &[(
            "{ n:i32 = first(1) + second(1) }",
            "{ n:i32 = first(1) - second(1) }",
        )],
    );
    for (left, right) in [(&written, &resigned), (&resigned, &written)] {
        assert!(merged(&base, &apply(&base, left), right).is_err());
    }
}

#[test]
fn a_wrapped_expression_receives_no_arguments_to_confirm() {
    let host =
        "module host : sim\nfn f(a:i32, b:i32 = 1)->i32 { a }\nfn run()->i32 { #one f(3) }\n";
    let wrap = |site: &str, clause: &str| {
        format!("module wrap : sim\npatch p on host.run at {site} {{ {clause} }}\n")
    };
    let shorter = host.replace("a:i32, b:i32 = 1", "a:i32");
    for (site, clause, free) in [
        ("expr #one", "around { next() + 1 }", true),
        ("#one", "around(a, b) { next(a, b) + 1 }", false),
    ] {
        let files = [
            file("host", host, false),
            file("wrap", &wrap(site, clause), true),
        ];
        let base = compile(&files);
        let draft = [file("host", &shorter, false), files[1].clone()];
        match free {
            true => assert_eq!(call(&apply(&base, &draft), "host::run", &[]), 4),
            false => assert!(derive(&base, &draft, json!([])).is_err()),
        }
    }
}
