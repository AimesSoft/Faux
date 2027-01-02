//! 从已有模块单独删除普通函数和方法，不改变其余声明的引入身份、绑定和活动状态。
//! 仍被使用的声明不能删，同名重写得到新的来源。每次派生后都从归档重开。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const SERVICE: &str = include_str!("../../examples/evolving/service.fox");
const RULE: &str = include_str!("../../examples/evolving/rule.fox");
const CORRECTION: &str = include_str!("../../examples/evolving/correction.fox");
const RECEIVE: &str = "service::receive";

fn file(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    }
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
        let files = fresh.project_files().unwrap();
        assert_eq!(files, release.project_files().unwrap());
        assert_eq!(origins(fresh), origins(release));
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

fn merged(base: &Release, current: &Release, draft: &[SourceFile]) -> Result<Release, String> {
    let files = current.merge_project(base, draft)?;
    let next = derive(current, &files, json!([]))?;
    assert_eq!(next.project_files().unwrap(), files);
    Ok(reopened(&next))
}

fn origin(release: &Release, name: &str) -> Value {
    let origin = release.inspect(name).unwrap()["origin"].clone();
    assert!(!origin.is_null(), "{name}");
    origin
}

/// 全部定义和成员的来源，取自工程索引。
fn origins(release: &Release) -> BTreeMap<String, Value> {
    let info = release.project_info().unwrap();
    let files = info["files"].as_array().unwrap().iter();
    files
        .flat_map(|file| file["definitions"].as_object().unwrap())
        .map(|(name, item)| (name.clone(), item["origin"].clone()))
        .collect()
}

fn names(release: &Release) -> BTreeSet<String> {
    origins(release).into_keys().collect()
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

/// 除 gone 以外的定义都还在，名字、来源和补丁目标逐项不变。
fn retained(base: &Release, next: &Release, gone: &[&str]) {
    let gone = gone.iter().map(|name| name.to_string());
    let gone = gone.collect::<BTreeSet<_>>();
    let now = origins(next);
    for (name, origin) in origins(base) {
        if gone.contains(&name) {
            // 与字段同名的方法删去以后，这个地址指字段。
            let field = now
                .get(&name)
                .is_none_or(|now| now != &origin && now.get("extension").is_some());
            assert!(field, "{name}");
            continue;
        }
        assert_eq!(now.get(&name), Some(&origin), "{name}");
        if release_patches(base).contains(&name) {
            let (old, new) = (base.inspect(&name).unwrap(), next.inspect(&name).unwrap());
            for field in ["editableTarget", "introducedTarget", "editableTargetOrigin"] {
                assert_eq!(old[field], new[field], "{name} {field}");
            }
        }
    }
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    assert_eq!(impact["removed"], json!(gone), "{impact}");
}

fn release_patches(release: &Release) -> BTreeSet<String> {
    let modules = release.modules().iter();
    let patches = modules.flat_map(|module| &module.patches);
    patches
        .map(|patch| format!("{}::{}", patch.id.pkg, patch.id.name))
        .collect()
}

/// 在每两行之间放入一段文字，跳过模块头。只取能解析的位置。
fn insertions(text: &str, item: &str) -> Vec<String> {
    let lines = text.lines().collect::<Vec<_>>();
    let result = (1..=lines.len())
        .map(|at| {
            let mut lines = lines.clone();
            lines.insert(at, item);
            lines.join("\n") + "\n"
        })
        .filter(|text| faux::parse_with_ranges(text).is_ok())
        .collect::<Vec<_>>();
    assert!(result.len() > 2);
    result
}

const SHAPES: &str = r#"module shapes : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=1 }
registry Rows:Row
form entry for Rows { count:n }
impl Score for Row { fn score(self)->i32 { self.n + 10 } }
extend Row { margin:i32=({ let f = fn(x:i32) { x + 2 }; f(3) }) }
entry first count 3
define Rows.second = Row { n:4 }
define Rows["third"] = Row { n:5 }
enum Grade { Low, High(i32) }
extend Grade { Top(x:i32) else Grade.High(x+1) }
var kept:i32 = 7
var tally<T: Score>:i32 = 0
const rate:i32 = 9
fn total<T: Score>(row:T)->i32 { row.score() }
fn read()->i32 { total(Row{}) + Row{}.margin + kept + rate }
fn rows()->i32 { Rows[Rows.first].n * 10 + Rows[Rows.second].n }
fn grade(g:Grade)->i32 { match g { Grade.Low => 1, Grade.High(n) => n, Grade.Top(n) => n * 100 } }
fn top()->i32 { grade(Grade.Top(2)) }
fn slot()->i32 { tally<Row> += 1; kept += 1; tally<Row> }
"#;

fn shapes(text: &str) -> Vec<SourceFile> {
    vec![
        file("shapes", text, false),
        file(
            "layer",
            "module layer : sim\npatch margin on shapes.Row.margin { map(v) { v + 100 } }\n\
             patch tuned on shapes.total { map(v) { v + 1000 } }",
            true,
        ),
    ]
}

#[test]
fn removing_a_function_at_any_position_keeps_every_other_identity() {
    const FUNCTION: &str = "fn gone<T: Score>(row:T,by:i32=2)->i32 { let f = fn(x:i32) { x + by }; f(row.score()) + tally<Row> }";
    const METHOD: &str = "private fn Row.gone(self:Row)->i32 { self.n + tally<Row> }";
    let probes = ["read", "rows", "top", "slot"].map(|name| format!("shapes::{name}"));
    for (item, name) in [(FUNCTION, "shapes::gone"), (METHOD, "shapes::Row.gone")] {
        for text in insertions(SHAPES, item) {
            let base = compile(&shapes(&text));
            // 夹具确实含有按下标取名的定义，否则此测试不检查任何东西。
            for part in ["$impl.", "$extend.", "$default.", "$entry"] {
                assert!(
                    names(&base).iter().any(|name| name.contains(part)),
                    "{part}"
                );
            }
            let local = name.split_once("::").unwrap().1;
            let owner = format!("\"name\":\"{local}\"");
            let closures = names(&base)
                .into_iter()
                .filter(|other| other.contains(&owner));
            let gone = closures.chain([name.to_owned()]).collect::<Vec<_>>();
            let gone = gone.iter().map(String::as_str).collect::<Vec<_>>();
            let mut live = base.instantiate().unwrap();
            assert_eq!(live.invoke("shapes::slot", &[]).unwrap(), 1);
            let next = apply(&base, &shapes(SHAPES));
            retained(&base, &next, &gone);
            for probe in &probes {
                assert_eq!(
                    call(&next, probe, &[]),
                    call(&base, probe, &[]),
                    "{probe}\n{text}"
                );
            }
            let plan = live
                .prepare_project(&base, &next, Default::default())
                .unwrap();
            live.adopt(&plan).unwrap();
            assert_eq!(live.invoke("shapes::slot", &[]).unwrap(), 2);
            // 结构化删除得到同一份程序，只从原文去掉这一行。
            let edited = base.edit(&json!([{"remove":name}])).unwrap();
            assert_eq!(reopened(&edited).version(), next.version());
            assert_eq!(edited.project_files().unwrap()[0].text, SHAPES);
            // 逐字写回原来的函数，是一次新的追加，其余声明仍不变。
            let again = apply(&next, &shapes(&text));
            retained(&next, &again, &[]);
            assert_ne!(origin(&again, name), origin(&base, name));
            assert!(origin(&again, name)["addition"].is_string());
            assert_ne!(again.version(), base.version());
        }
    }
}

#[test]
fn a_function_still_in_use_cannot_be_removed() {
    const HOST: &str = "module host : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32 }
struct Rule { apply:fn(i32)->i32 }
registry Rules:Rule
impl Score for Row { fn score(self)->i32 { 1 } }
fn unit(n:i32)->i32 { n }
fn Row.weigh(self:Row)->i32 { self.n }
fn total()->i32 { 5 }
";
    // 使用方，以及它在错误信息里的名字。
    let unit = [
        ("fn call()->i32 { unit(1) }", "host::call"),
        (
            "fn inner()->i32 { let f = fn(x:i32) { unit(x) }; f(1) }",
            "host::inner",
        ),
        ("fn preset(n:i32=unit(1))->i32 { n }", "host::preset"),
        (
            "fn value()->i32 { let f:fn(i32)->i32 = unit; f(1) }",
            "host::value",
        ),
        ("var saved:i32 = unit(3)", "host::saved"),
        ("struct Fee { n:i32=unit(4) }", "host::Fee.n"),
        (
            "define Rules.plain = Rule { apply:unit }",
            "host::$Rules.plain",
        ),
        (
            "define Rules[\"named\"] = Rule { apply:unit }",
            "host::$entry",
        ),
        (
            "patch more on total { map(v) { v + unit(2) } }",
            "host::more",
        ),
        (
            "patch some when unit(1) == 1 on total { map(v) { v } }",
            "host::some",
        ),
        ("patch outer on unit { map(v) { v } }", "补丁 host::outer"),
        (
            "patch inside on unit at name n { map(v) { v } }",
            "补丁 host::inside",
        ),
    ];
    let unit = unit.map(|(text, user)| ("fn unit(n:i32)->i32 { n }\n", "host::unit", text, user));
    let weigh = [
        ("fn method()->i32 { Row{n:2}.weigh() }", "host::method"),
        ("fn direct()->i32 { Row.weigh(Row{n:2}) }", "host::direct"),
    ];
    let method = "fn Row.weigh(self:Row)->i32 { self.n }\n";
    let weigh = weigh.map(|(text, user)| (method, "host::Row.weigh", text, user));
    for (declaration, name, text, user) in unit.into_iter().chain(weigh) {
        // 使用方在同一模块或另一个模块都一样。
        let same = vec![file("host", &format!("{HOST}{text}\n"), false)];
        let base = Release::compile_project(&same).unwrap_or_else(|why| panic!("{text}: {why}"));
        let mut draft = same.clone();
        draft[0].text = draft[0].text.replace(declaration, "");
        // 草稿本身不能编译时，说明指出原文中失效的那一处。
        let error = derive(&base, &draft, json!([])).err().unwrap();
        let short = name.rsplit(['.', ':']).next().unwrap();
        assert!(error.contains(short), "{text}: {error}");
        let error = base.edit(&json!([{"remove":name}])).err().unwrap();
        assert!(
            error.contains(name) && error.contains(user),
            "{text}: {error}"
        );
        // 实例仍可从同一份基础继续编辑。
        assert!(
            base.edit(&json!([{"revise":"host::total","body":"{6}"}]))
                .is_ok()
        );
    }
    // 改写使用方以后可以在同一次修改里删除，自身递归和一起删除的使用方不算。
    let text = format!(
        "{HOST}fn call()->i32 {{ unit(1) }}\nfn loop_a(n:i32)->i32 {{ loop_b(n) }}\nfn loop_b(n:i32)->i32 {{ if n == 0 {{ 0 }} else {{ loop_a(n-1) }} }}\n"
    );
    let base = compile(&[file("host", &text, false)]);
    let mut draft = text
        .replace("{ unit(1) }", "{ 7 }")
        .replace("fn unit(n:i32)->i32 { n }\n", "");
    let at = draft.find("fn loop_a").unwrap();
    draft.truncate(at);
    let next = apply(&base, &[file("host", &draft, false)]);
    retained(
        &base,
        &next,
        &["host::unit", "host::loop_a", "host::loop_b"],
    );
    assert_eq!(call(&next, "host::call", &[]), 7);
    let edits = json!([
        {"remove":"host::loop_a"}, {"remove":"host::loop_b"}, {"remove":"host::unit"},
        {"revise":"host::call","body":"{ 7 }"}
    ]);
    let (change, preview) = base.preview(&edits).unwrap();
    retained(
        &base,
        &preview,
        &["host::unit", "host::loop_a", "host::loop_b"],
    );
    assert_eq!(
        preview.project_files().unwrap(),
        next.project_files().unwrap()
    );
    assert_eq!(base.derive(&change).unwrap().version(), preview.version());
    // 只写对了一部分、目标不存在或不能单独删除时都有明确的说明。
    for (edits, part) in [
        (json!([{"remove":"host::none"}]), "不存在"),
        (json!([{"remove":"nowhere::unit"}]), "不存在"),
        (json!([{"remove":"host::Row"}]), "不能单独删除"),
        (json!([{"remove":"host::$impl.4.score"}]), "不能单独删除"),
        (json!([{"remove":"host::loop_a"}]), "host::loop_b"),
        (
            json!([{"remove":"host::unit"},{"remove":"host::unit"}]),
            "重复",
        ),
        (
            json!([{"remove":"host::loop_a"},{"remove":"host::loop_b"},
            {"revise":"host::loop_b","body":"{1}"}]),
            "既修订又删除",
        ),
    ] {
        let error = base.edit(&edits).err().unwrap();
        assert!(error.contains(part), "{edits}: {error}");
    }
}

#[test]
fn a_removed_name_is_not_taken_over_by_another_declaration() {
    let files = [
        file(
            "a",
            "module a : sim\nfn rate()->i32 { 1 }\nfn other()->i32 { 5 }\n",
            false,
        ),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
        file(
            "bill",
            "module bill : sim\nuse a.*\nuse b.{rate as_b}\nfn total()->i32 { rate() }\n",
            false,
        ),
    ];
    let mut files = files.to_vec();
    files[2].text = "module bill : sim\nuse b.*\nuse a.*\nfn total()->i32 { rate() }\n".into();
    // 两个通配引入都给出 rate 时，确认当前实际选中的那一个。
    let base = compile(&files);
    let chosen = call(&base, "bill::total", &[]);
    let (at, name, left) = if chosen == 1 {
        (0, "a::rate", 2)
    } else {
        (1, "b::rate", 1)
    };
    let line = format!("fn rate()->i32 {{ {chosen} }}\n");
    let mut draft = files.clone();
    draft[at].text = draft[at].text.replace(&line, "");
    if at == 1 {
        draft[1].text.push_str("fn kept()->i32 { 0 }\n");
    }
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(
        error.contains(name) && error.contains("bill::total"),
        "{error}"
    );
    // 改写了函数体，却留着同样的写法，仍不能悄悄换成另一个声明。
    draft[2].text = draft[2].text.replace("{ rate() }", "{ rate() + 10 }");
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(error.contains(name) && error.contains("写明"), "{error}");
    let other = if at == 0 { "b.rate()" } else { "a.rate()" };
    draft[2].text = draft[2]
        .text
        .replace("rate() + 10", &format!("{other} + 10"));
    let next = apply(&base, &draft);
    retained(&base, &next, &[name]);
    assert_eq!(call(&next, "bill::total", &[]), left + 10);

    // 删去方法后，同样的调用会落到接口实现。
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32 }
impl Score for Row { fn score(self)->i32 { 100 } }
fn Row.score(self:Row)->i32 { self.n }
fn read()->i32 { Row{n:3}.score() }
";
    let base = compile(&[file("m", text, false)]);
    assert_eq!(call(&base, "m::read", &[]), 3);
    let removed = text.replace("fn Row.score(self:Row)->i32 { self.n }\n", "");
    for body in ["{ Row{n:3}.score() }", "{ Row{n:4}.score() + 1 }"] {
        let draft = removed.replace("{ Row{n:3}.score() }", body);
        let error = derive(&base, &[file("m", &draft, false)], json!([]))
            .err()
            .unwrap();
        assert!(
            error.contains("m::Row.score") && error.contains("m::read"),
            "{error}"
        );
    }
}

fn layered(rule: &str) -> Vec<SourceFile> {
    vec![
        file("service", SERVICE, false),
        file("rule", rule, true),
        file("correction", CORRECTION, true),
    ]
}

#[test]
fn additions_and_removals_can_alternate_over_many_generations() {
    let first = format!("{RULE}\nfn a() -> i32 {{ 1 }}\nfn b() -> i32 {{ 2 }}\n");
    let base = compile(&layered(&first));
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    let mut total = 5;
    let mut release = base.clone();
    let mut step = |text: &str, gone: &[&str]| {
        let next = apply(&release, &layered(text));
        retained(&release, &next, gone);
        let plan = live
            .prepare_project(&release, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        total += 5;
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), total);
        release = next.clone();
        next
    };
    let added = step(
        &format!("{first}fn c() -> i32 {{ a() + 3 }}\nfn d() -> i32 {{ 4 }}\n"),
        &[],
    );
    // 原有的、后来追加的和两者的使用方分别删除。
    let less = format!(
        "{RULE}\nfn a() -> i32 {{ 1 }}\nfn c() -> i32 {{ a() + 3 }}\nfn d() -> i32 {{ 4 }}\n"
    );
    let one = step(&less, &["rule::b"]);
    let two = step(
        &less.replace("fn c() -> i32 { a() + 3 }\n", ""),
        &["rule::c"],
    );
    assert_eq!(origin(&two, "rule::d"), origin(&added, "rule::d"));
    // 同名重写各自是新的一次追加，删掉再写一遍也不会得到上一次的来源。
    let again = step(&less, &[]);
    let both = less.clone() + "fn b() -> i32 { 2 }\n";
    let full = step(&both, &[]);
    let without = step(&less, &["rule::b"]);
    let last = step(&both, &[]);
    assert_eq!(origin(&one, "rule::c"), origin(&added, "rule::c"));
    assert_ne!(origin(&again, "rule::c"), origin(&added, "rule::c"));
    let b = [&base, &full, &last].map(|release| origin(release, "rule::b"));
    assert!(b[0] != b[1] && b[1] != b[2] && b[0] != b[2]);
    assert_eq!(origin(&without, "rule::a"), origin(&base, "rule::a"));
    // 其余声明还能照常修订、追加子句，写回时只改对应的原文。
    let edited = last
        .edit(&json!([
            {"revise":"rule::b","body":"{ 20 }"},
            {"patch":"rule::raise","target":"rule::b","op":"add","value":1}
        ]))
        .unwrap();
    let edited = reopened(&edited);
    retained(&last, &edited, &[]);
    assert_eq!(call(&edited, "rule::b", &[]), 21);
    assert_eq!(origin(&edited, "rule::b"), b[2]);
    let error = edited.edit(&json!([{"remove":"rule::b"}])).err().unwrap();
    assert!(error.contains("rule::raise"), "{error}");
    let text = edited.project_files().unwrap()[1].text.clone();
    assert!(text.starts_with(&both.replace("{ 2 }", "{ 20 }")), "{text}");
    // 追加子句后面的声明继续增删，子句仍是原来那一条。
    let more = apply(
        &edited,
        &layered(&text.replace("fn d() -> i32 { 4 }", "fn e() -> i32 { 5 }")),
    );
    retained(&edited, &more, &["rule::d"]);
    assert_eq!(call(&more, "rule::e", &[]), 5);
    // 脱离源码工程的归档也能继续删除。
    let bare = Release::decode(&more.without_project().encode().unwrap()).unwrap();
    let bare = bare.edit(&json!([{"remove":"rule::e"}])).unwrap();
    let bare = Release::decode(&bare.encode().unwrap()).unwrap();
    assert_eq!(call(&bare, RECEIVE, &[json!("two")]), 5);
    assert!(bare.inspect("rule::e").is_err());
}

#[test]
fn removed_text_takes_its_documentation_and_leaves_the_rest() {
    let cases = [
        (
            "fn a()->i32 { 1 }\n\n/// 说明一\n/// 说明二\nfn gone()->i32 {\n    2\n}\n\nfn b()->i32 { 3 }\n",
            "fn a()->i32 { 1 }\n\nfn b()->i32 { 3 }\n",
        ),
        (
            "fn a()->i32 { 1 }\r\n/// 说明\r\nfn gone()->i32 { 2 }\r\n// 留下\r\nfn b()->i32 { 3 }\r\n",
            "fn a()->i32 { 1 }\r\n// 留下\r\nfn b()->i32 { 3 }\r\n",
        ),
        (
            "// 其他说明\nprivate fn gone()->i32 { 2 } // 行尾\nfn b()->i32 { 3 }\n",
            "// 其他说明\n // 行尾\nfn b()->i32 { 3 }\n",
        ),
        (
            "fn b()->i32 { 3 }\nfn gone()->i32 { 2 }",
            "fn b()->i32 { 3 }\n",
        ),
    ];
    for (before, after) in cases {
        let base = compile(&[file("m", &format!("module m : sim\n{before}"), false)]);
        let next = base.edit(&json!([{"remove":"m::gone"}])).unwrap();
        let text = reopened(&next).project_files().unwrap()[0].text.clone();
        assert_eq!(text, format!("module m : sim\n{after}"));
        assert_eq!(call(&next, "m::b", &[]), 3);
    }
    // 草稿仍写着这条声明时，不能同时要求删除它。
    let files = [file(
        "m",
        "module m : sim\nfn gone()->i32 { 2 }\nfn b()->i32 { 3 }\n",
        false,
    )];
    let base = compile(&files);
    let removal = json!([{"remove":"m::gone"}]);
    let error = derive(&base, &files, removal.clone()).err().unwrap();
    assert!(
        error.contains("m::gone") && error.contains("草稿"),
        "{error}"
    );
    let mut draft = files.to_vec();
    draft[0].text = draft[0].text.replace("fn gone()->i32 { 2 }\n", "");
    let confirmed = derive(&base, &draft, removal).unwrap();
    assert_eq!(confirmed.version(), apply(&base, &draft).version());
}

#[test]
fn live_tasks_and_registered_entries_do_not_move_to_another_declaration() {
    let text = "module jobs : sim
var total:i32 = 0
fn spare()->i32 { 1 }
task work() { total += 2; yield; total += 10 }
fn read()->i32 { total }
";
    let base = compile(&[file("jobs", text, false)]);
    let less = text
        .replace("fn spare()->i32 { 1 }\n", "")
        .replace("task work() { total += 2; yield; total += 10 }\n", "");
    let next = apply(&base, &[file("jobs", &less, false)]);
    retained(&base, &next, &["jobs::spare", "jobs::work"]);
    let again = apply(&next, &[file("jobs", text, false)]);
    let mut live = base.instantiate().unwrap();
    let entry = live.register_entry("jobs::spare").unwrap();
    let kept = live.register_entry("jobs::read").unwrap();
    assert_eq!(live.deliver(&entry, &[]).unwrap(), 1);
    live.work("jobs::work", &[]).unwrap();
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    // 在途任务仍按旧版完成，之后才能换到没有它的版本。
    let error = live.adopt(&plan).unwrap_err().to_string();
    assert!(error.contains("jobs::work"), "{error}");
    assert_eq!(live.current_release().unwrap().version(), base.version());
    live.drain_once().unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("jobs::read", &[]).unwrap(), 12);
    assert!(live.deliver(&entry, &[]).is_err());
    assert_eq!(live.deliver(&kept, &[]).unwrap(), 12);
    // 同名函数重新写回来，旧的登记不会接到它上面。
    let plan = live
        .prepare_project(&next, &again, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert!(live.deliver(&entry, &[]).is_err());
    assert_eq!(live.invoke("jobs::spare", &[]).unwrap(), 1);
    let fresh = live.register_entry("jobs::spare").unwrap();
    assert_eq!(live.deliver(&fresh, &[]).unwrap(), 1);
}

#[test]
fn changed_removal_records_are_rejected_when_reopened() {
    let text = format!("{RULE}\nfn a() -> i32 {{ 1 }}\nfn b() -> i32 {{ 2 }}\n");
    let base = compile(&layered(&text));
    let added = apply(
        &base,
        &layered(&format!(
            "{text}fn c() -> i32 {{ 3 }}\nfn d() -> i32 {{ 4 }}\n"
        )),
    );
    let left = format!("{RULE}\nfn b() -> i32 {{ 2 }}\nfn d() -> i32 {{ 4 }}\n");
    let next = apply(&added, &layered(&left));
    retained(&added, &next, &["rule::a", "rule::c"]);
    let full: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    let source: Value = serde_json::from_str(&next.encode_project().unwrap()).unwrap();
    let at = full["introductions"]["rule"]["removed"][0]
        .as_u64()
        .unwrap();
    assert_eq!(full["introductions"]["rule"]["removed"], json!([at]));
    assert_eq!(
        full["introductions"]["rule"]["additions"][0]["decl"]["kind"],
        "Removed"
    );
    type Tamper = Box<dyn Fn(&mut Value)>;
    let changes: Vec<(&str, Tamper)> = vec![
        ("缺少记录", Box::new(|intro| intro["removed"] = json!([]))),
        (
            "别的函数",
            Box::new(move |intro| intro["removed"] = json!([at + 1])),
        ),
        ("别种声明", Box::new(|intro| intro["removed"] = json!([0]))),
        ("越界", Box::new(|intro| intro["removed"] = json!([999]))),
        (
            "多出一条",
            Box::new(move |intro| intro["removed"] = json!([at, at + 1])),
        ),
        (
            "追加的空位",
            Box::new(|intro| {
                intro["additions"].as_array_mut().unwrap().remove(0);
            }),
        ),
        (
            "空位的批次",
            Box::new(|intro| intro["additions"][0]["batch"] = json!("0")),
        ),
        (
            "空位的内容",
            Box::new(|intro| intro["additions"][0]["decl"]["private"] = json!(true)),
        ),
        (
            "引入时已有空位",
            Box::new(move |intro| {
                let empty = intro["additions"][0]["decl"].clone();
                intro["file"]["decls"][at as usize] = empty;
            }),
        ),
    ];
    for (what, tamper) in changes {
        let mut archive = source.clone();
        tamper(&mut archive["introductions"]["rule"]);
        assert!(
            Release::decode_project(&archive.to_string()).is_err(),
            "{what}"
        );
        let mut archive = full.clone();
        tamper(&mut archive["introductions"]["rule"]);
        archive.as_object_mut().unwrap().remove("project");
        assert!(Release::decode(&archive.to_string()).is_err(), "{what}");
    }
    // 没有引入记录的模块不能带空位。
    let mut archive: Value =
        serde_json::from_str(&base.without_project().encode().unwrap()).unwrap();
    archive["files"][1][1]["decls"][at as usize] =
        full["introductions"]["rule"]["additions"][0]["decl"].clone();
    let error = Release::decode(&archive.to_string()).err().unwrap();
    assert!(error.contains("空位"), "{error}");
}

#[test]
fn a_module_with_removed_functions_can_be_copied_and_reissued() {
    let text = SHAPES.replace("registry Rows", "fn gone()->i32 { 1 }\nregistry Rows");
    let base = compile(&shapes(&text));
    let next = apply(&base, &shapes(SHAPES));
    // 复制模块时不带空位，也不带来源，按文件重新解析的结果相同。
    let copy = next.inspect("shapes::*").unwrap()["moduleEdits"].clone();
    let program = Release::compile(&[file(
        "root",
        "module root : sim\nfn unit()->i32 { 1 }",
        false,
    )]);
    let program = program.unwrap().edit(&copy).unwrap();
    let program = Release::decode(&program.encode().unwrap()).unwrap();
    assert_eq!(call(&program, "shapes::rows", &[]), 34);
    assert_eq!(call(&program, "shapes::top", &[]), 200);
    // 整个模块撤下重交后不再有删除记录。
    let key = next.inspect("layer::margin").unwrap()["editableTarget"].clone();
    let retarget = |clause: &str, target: &str, key: &Value| json!({"retarget":clause,"target":target,"key":key});
    let extra = json!([{"remove":"shapes"},
        retarget("layer::margin", "shapes::Row.margin", &key["key"]),
        retarget("layer::tuned", "shapes::total", &json!("$entry"))]);
    let reissued = reopened(&derive(&next, &shapes(SHAPES), extra).unwrap());
    assert_ne!(
        origin(&reissued, "shapes::read"),
        origin(&next, "shapes::read")
    );
    let archive: Value = serde_json::from_str(&reissued.encode().unwrap()).unwrap();
    assert!(
        archive["introductions"]
            .get("shapes")
            .is_none_or(|intro| intro.get("removed").is_none())
    );
    assert!(!archive["files"].to_string().contains("\"Removed\""));
    assert_eq!(call(&reissued, "shapes::read", &[]), 1132);
}

#[test]
fn independent_changes_agree_on_a_removed_function() {
    let text =
        "module m : sim\nfn unit()->i32 { 1 }\nfn other()->i32 { 2 }\nfn read()->i32 { 3 }\n";
    let base = compile(&[file("m", text, false)]);
    let change = |edits: Value| base.change(&edits).unwrap();
    let removal = change(json!([{"remove":"m::unit"}]));
    let independent = change(json!([{"revise":"m::read","body":"{ other() }"}]));
    for batch in [
        [removal.clone(), independent.clone()],
        [independent, removal.clone()],
    ] {
        let next = base.derive_batch(&batch).unwrap();
        retained(&base, &next, &["m::unit"]);
        assert_eq!(call(&next, "m::read", &[]), 2);
    }
    let user = file(
        "user",
        "module user : sim\nfn go()->i32 { m.unit() }\n",
        true,
    );
    for other in [
        json!([{"revise":"m::unit","body":"{ 5 }"}]),
        json!([{"revise":"m::read","body":"{ unit() }"}]),
        json!([{"add":user.text,"path":user.path}]),
        json!([{"patch":"extra::more","target":"m::unit","op":"add","value":1}]),
        json!([{"remove":"m::unit"}]),
    ] {
        let other = change(other);
        for batch in [
            [removal.clone(), other.clone()],
            [other.clone(), removal.clone()],
        ] {
            assert!(base.derive_batch(&batch).is_err(), "{:?}", other.edits());
        }
    }
}

#[test]
fn a_removal_and_unrelated_edits_are_combined_in_both_directions() {
    let text = format!("{RULE}\nfn spare() -> i32 {{ 1 }}\n\nfn last() -> i32 {{ 2 }}\n");
    let files = layered(&text);
    let base = compile(&files);
    let mut less = files.clone();
    less[1].text = text.replace("fn spare() -> i32 { 1 }\n\n", "");
    let mut edited = files.clone();
    edited[1].text = text
        .replace("value * 2", "value * 6")
        .replace("patch", "fn extra() -> i32 { 9 }\n\npatch");
    edited[2].text = CORRECTION.replace("+ 3", "+ 4");
    for (left, right) in [(&less, &edited), (&edited, &less)] {
        let current = apply(&base, left);
        let next = merged(&base, &current, right).unwrap();
        retained(&base, &next, &["rule::spare"]);
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 10);
        assert_eq!(call(&next, "rule::extra", &[]), 9);
        // 合并结果还能作为下一轮的共同基础，双方也可以删去同一个函数。
        let mut fewer = next.project_files().unwrap();
        fewer[1].text = fewer[1].text.replace("fn last() -> i32 { 2 }\n", "");
        let mut other = fewer.clone();
        other[0].text.push_str("// 说明\n");
        let after = merged(&next, &apply(&next, &fewer), &other).unwrap();
        retained(&next, &after, &["rule::last"]);
    }
}

#[test]
fn a_merge_does_not_reconnect_uses_of_a_removed_function() {
    let text = format!("{RULE}\nfn spare() -> i32 {{ 1 }}\n\nfn last() -> i32 {{ 2 }}\n");
    let files = layered(&text);
    let base = compile(&files);
    let mut less = files.clone();
    less[1].text = text.replace("fn spare() -> i32 { 1 }\n\n", "");
    let removed = apply(&base, &less);
    // 删掉又原样写回，原文、名字和签名都与基础版相同，声明已不是原来那个。
    let restored = apply(&removed, &files);
    assert_eq!(restored.project_files().unwrap(), files);
    assert_ne!(
        origin(&restored, "rule::spare"),
        origin(&base, "rule::spare")
    );
    let user = |body: &str| {
        let mut files = files.clone();
        let text = format!("module user : sim\nfn go() -> i32 {{ {body} }}\n");
        files.push(file("user", &text, true));
        files
    };
    let mut revised = files.clone();
    revised[1].text = text.replace("{ 1 }", "{ 7 }");
    let mut called = files.clone();
    called[1].text = text.replace("{ 2 }", "{ spare() + 1 }");
    let mut patched = files.clone();
    patched.push(file(
        "more",
        "module more : sim\npatch up on rule.spare { map(v) { v + 1 } }\n",
        true,
    ));
    let mut deleted = files.clone();
    deleted[1].text = less[1].text.clone();
    for draft in [user("rule.spare()"), revised, called, patched, deleted] {
        for (current, only_text) in [(&restored, true), (&removed, false)] {
            let result = merged(&base, current, &draft);
            // 双方都删去它时没有分歧。
            if draft == less && !only_text {
                assert_eq!(result.unwrap().version(), removed.version());
                continue;
            }
            let error = result.err().unwrap();
            assert!(error.contains("冲突"), "{error}");
            // 引用已经失效时，说明给出它在草稿里的位置。
            assert!(
                error.contains("spare") || error.contains(".fox:"),
                "{error}"
            );
        }
    }
    // 与它无关的草稿照常合并，沿用当前版中的来源。
    let next = merged(&base, &restored, &user("rule.last()")).unwrap();
    assert_eq!(
        origin(&next, "rule::spare"),
        origin(&restored, "rule::spare")
    );
    assert_eq!(call(&next, "user::go", &[]), 2);

    // 后来追加的函数可以挪动位置。一侧删除，另一侧只是挪动了它。
    // 多数写法在比较原文时已经冲突，文字能合到一起时仍要按声明核对。
    let first = compile(&layered(RULE));
    let mut reported = 0;
    for (item, tail) in [
        ("fn spare() -> i32 { 1 }\n", "fn last() -> i32 { 2 }\n"),
        ("fn spare() -> i32 { 1 }\n", ""),
        ("fn spare() -> i32 { 1 }", "\n"),
        (
            "fn spare() -> i32 { 1 }",
            "// 说明\nfn last() -> i32 { 2 }\n",
        ),
    ] {
        let base = apply(&first, &layered(&format!("{RULE}{item}{tail}")));
        let less = layered(&format!("{RULE}{tail}"));
        let removed = apply(&base, &less);
        let moved = less[1]
            .text
            .replace("sim\n", &format!("sim\n{}\n", item.trim()));
        let moved = layered(&moved);
        let current = apply(&base, &moved);
        assert_eq!(
            origin(&current, "rule::spare"),
            origin(&base, "rule::spare")
        );
        for (current, draft) in [(&removed, &moved), (&current, &less)] {
            let error = merged(&base, current, draft).err().unwrap();
            assert!(error.contains("冲突"), "{error}");
            reported += usize::from(error.contains("已被一侧删除"));
        }
    }
    assert!(reported > 0);
}

#[test]
fn a_merge_reports_a_draft_reference_that_would_reach_another_provider() {
    let files = [
        file(
            "a",
            "module a : sim\nfn rate()->i32 { 1 }\nfn other()->i32 { 5 }\n",
            false,
        ),
        file("b", "module b : sim\nfn more()->i32 { 2 }\n", false),
        file(
            "bill",
            "module bill : sim\nuse a.*\nuse b.*\nfn total()->i32 { 9 }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let mut upstream = files.to_vec();
    upstream[0].text = files[0].text.replace("fn rate()->i32 { 1 }\n", "");
    upstream[1].text.push_str("fn rate()->i32 { 2 }\n");
    let mut draft = files.to_vec();
    draft[2].text = files[2].text.replace("{ 9 }", "{ rate() }");
    for (left, right) in [(&upstream, &draft), (&draft, &upstream)] {
        let current = apply(&base, left);
        let error = merged(&base, &current, right).err().unwrap();
        assert!(error.contains("rate") && error.contains("冲突"), "{error}");
    }
}

#[test]
fn a_removed_method_returns_its_address_without_changing_the_field() {
    let method = "fn Row.fee(self:Row)->i32 { 1 }\n";
    let text = format!(
        "module m : sim
struct Row {{ n:i32=1, fee:i32=({{ let f = fn(x:i32) {{ x + 2 }}; f(3) }}) }}
{method}fn read()->i32 {{ let g = fn(r:Row) {{ r.fee * 10 }}; g(Row{{}}) }}
fn both()->i32 {{ Row{{}}.fee() + Row{{}}.fee }}
"
    );
    let layer = "module layer : sim
extend m.Row { margin:i32=({ let f = fn(x:i32) { x + 3 }; f(4) }) }
fn go()->i32 { let g = fn(r:m.Row) { r.fee + r.margin }; g(m.Row{}) }
";
    let first = Release::compile_project(&[file("m", &text, false), file("layer", layer, true)]);
    let field = "m::Row.#member.fee";
    let patch = json!([{"patch":"extra::fee","target":field,"op":"add","value":1000}]);
    let base = reopened(&first.unwrap().edit(&patch).unwrap());
    let mut files = base.project_files().unwrap();
    files[0].text = text
        .replace(method, "")
        .replace("Row{}.fee() + Row{}.fee", "Row{}.fee");
    let next = reopened(&derive(&base, &files, json!([])).unwrap());
    let (before, after) = (origins(&base), origins(&next));
    for (name, origin) in &before {
        let name = if name == field { "m::Row.fee" } else { name };
        if name != "m::Row.fee" || before.get(field) == Some(origin) {
            assert_eq!(after.get(name), Some(origin), "{name}");
        }
    }
    let impact = base.impact(&next);
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    assert_eq!(
        impact["members"],
        json!({"added":[],"removed":[],"changed":[]})
    );
    for release in [&base, &next] {
        assert_eq!(call(release, "m::read", &[]), 10050);
        assert_eq!(call(release, "layer::go", &[]), 1012);
    }
    let target = &next.inspect("extra::fee").unwrap()["introducedTarget"];
    assert_eq!(target["owner"], "m::Row.fee");
    // 重新加上同名方法，占用的仍只是地址，字段还是原来的字段。
    files[0].text = text.clone();
    let again = reopened(&derive(&next, &files, json!([])).unwrap());
    let now = origins(&again);
    assert_eq!(now[field], after["m::Row.fee"]);
    assert_ne!(now["m::Row.fee"], before["m::Row.fee"]);
    for (name, origin) in after.iter().filter(|(name, _)| *name != "m::Row.fee") {
        assert_eq!(now.get(name), Some(origin), "{name}");
    }
    assert_eq!(call(&again, "m::read", &[]), 10050);
    assert_eq!(call(&again, "m::both", &[]), 1006);
}

#[test]
fn a_removed_method_is_noticed_beside_other_calls_of_its_name() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32 }
struct Other { n:i32 }
impl Score for Row { fn score(self)->i32 { 100 } }
impl Score for Other { fn score(self)->i32 { self.n } }
fn Row.score(self:Row)->i32 { self.n }
fn read()->i32 { Row{n:3}.score() + Other{n:4}.score() }
";
    let base = compile(&[file("m", text, false)]);
    assert_eq!(call(&base, "m::read", &[]), 7);
    let removed = text.replace("fn Row.score(self:Row)->i32 { self.n }\n", "");
    let draft = |body: &str| {
        let text = removed.replace("Row{n:3}.score() + Other{n:4}.score()", body);
        derive(&base, &[file("m", &text, false)], json!([]))
    };
    let error = draft("Row{n:3}.score() + Other{n:4}.score() + 1")
        .err()
        .unwrap();
    assert!(
        error.contains("m::Row.score") && error.contains("m::read"),
        "{error}"
    );
    // 只留下另一个类型的调用，或者再多写一处，都与删去的方法无关。
    for (body, value) in [
        ("3 + Other{n:4}.score()", 7),
        ("Other{n:4}.score() + Other{n:5}.score()", 9),
    ] {
        let next = draft(body).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(call(&next, "m::read", &[]), value);
    }
}

#[test]
fn a_patch_moved_through_any_of_its_clauses_releases_the_old_target() {
    let base = compile(&[
        file(
            "m",
            "module m : sim\nfn a()->i32 { 1 }\nfn b()->i32 { 2 }\n",
            false,
        ),
        file(
            "pair",
            "module pair : sim\npatch fees on m.a { map(v) { v + 10 }, map(v) { v * 2 } }\n",
            true,
        ),
    ]);
    let expected = call(&base, "m::a", &[]).as_i64().unwrap();
    for clause in ["pair::fees", "pair::fees@2"] {
        let next = reopened(
            &base
                .edit(&json!([
                    {"remove":"m::a"},{"retarget":clause,"target":"m::b","key":"$entry"}
                ]))
                .unwrap_or_else(|why| panic!("{why}")),
        );
        assert!(call(&next, "m::b", &[]).as_i64().unwrap() > expected);
        assert!(next.inspect("m::a").is_err());
    }
}

#[test]
fn closures_written_in_implementations_keep_their_recorded_owner() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=1 }
impl Score for Row { fn score(self)->i32 { let g=fn(x:i32){x}; g(self.n) } }
fn gone()->i32 { 0 }
fn read()->i32 { Row{}.score() }
";
    let base = compile(&[file("m", text, false)]);
    let owners = |release: &Release| {
        let all = origins(release).into_values();
        all.filter_map(|origin| origin.get("owner").cloned())
            .collect::<Vec<_>>()
    };
    assert_eq!(owners(&base), [json!("m::$impl.2.score")]);
    let next = apply(
        &base,
        &[file(
            "m",
            &text.replace("fn gone()->i32 { 0 }\n", ""),
            false,
        )],
    );
    retained(&base, &next, &["m::gone"]);
    assert_eq!(owners(&next), owners(&base));
}

// 类型和同名方法在同一批追加时，字段从一开始就带 #member。方法以后改名或删除，字段的来源、
// 匿名函数和选中默认值的补丁都不变，重写同名方法也一样。
#[test]
fn a_method_added_with_its_type_can_be_withdrawn_without_changing_the_field() {
    let first = [file("m", "module m : sim\nfn keep()->i32 { 1 }\n", false)];
    let base = compile(&first);
    let text = "module m : sim
fn keep()->i32 { 1 }
struct Row { fee:i32=({ let g=fn(x:i32){x + 1}; g(4) }) }
fn Row.fee(self:Row)->i32 { self.fee * 2 }
fn read()->i32 { Row{}.fee }
";
    let added = apply(&base, &[file("m", text, false)]);
    let field = |release: &Release, name: &str| {
        let all = origins(release);
        let closure = all
            .iter()
            .find(|(name, _)| name.contains("#derived"))
            .unwrap()
            .1
            .clone();
        (origin(release, name), closure)
    };
    let before = field(&added, "m::Row.#member.fee");
    let gone = reopened(&added.edit(&json!([{"remove":"m::Row.fee"}])).unwrap());
    assert_eq!(field(&gone, "m::Row.fee"), before);
    let moved = reopened(
        &added
            .edit(&json!([{"rename":"m::Row.fee","to":"m::Row.cost"}]))
            .unwrap(),
    );
    assert_eq!(field(&moved, "m::Row.fee"), before);
    for release in [&gone, &moved] {
        let mut files = release.project_files().unwrap();
        files[0].text.push_str("fn Row.fee(self:Row)->i32 { 9 }\n");
        match derive(release, &files, json!([])) {
            Ok(next) => assert_eq!(field(&reopened(&next), "m::Row.#member.fee"), before),
            // 改过名的方法还在，它用过的名字不能再给别的方法。
            Err(why) => assert!(why.contains("用过的名字"), "{why}"),
        }
        assert_eq!(call(release, "m::read", &[]), 5);
    }
    // 补丁选中字段的默认值，方法撤下以后仍作用于它。
    let layer = "module layer : sim\npatch up on m.Row.#member.fee { map(v) { v + 10 } }\n";
    let patched = added.edit(&json!([{"add":layer,"path":"layer.fox"}]));
    let patched = reopened(&patched.unwrap_or_else(|why| panic!("{why}")));
    assert_eq!(call(&patched, "m::read", &[]), 15);
    let gone = reopened(&patched.edit(&json!([{"remove":"m::Row.fee"}])).unwrap());
    assert_eq!(call(&gone, "m::read", &[]), 15);
    assert_eq!(origin(&gone, "layer::up"), origin(&patched, "layer::up"));
}

// 类型、字段和签名单独演化以后再删除别的函数，它们的位置和引入记录都不受影响。
#[test]
fn removals_keep_the_records_of_added_types_fields_and_signatures() {
    let text = "module m : sim
fn gone()->i32 { 0 }
struct Row { n:i32=1 }
var row:Row=default
fn add(a:i32,b:i32)->i32 { a - b }
fn read()->i32 { row.n + add(a:3,b:1) }
";
    let base = compile(&[file("m", text, false)]);
    let step = |from: &Release, edits: &[(&str, &str)]| {
        let mut files = from.project_files().unwrap();
        for (old, new) in edits {
            assert!(files[0].text.contains(old), "{old}");
            files[0].text = files[0].text.replace(old, new);
        }
        apply(from, &files)
    };
    let typed = step(
        &base,
        &[(
            "fn read",
            "struct Extra { k:i32=2 }\nfn spare()->i32 { 1 }\nfn read",
        )],
    );
    let grown = step(
        &typed,
        &[
            ("n:i32=1 }", "n:i32=1, m:i32=5 }"),
            ("k:i32=2", "k:i32=2, j:i32=3"),
        ],
    );
    let signed = step(&grown, &[("fn add(a:i32,b:i32)", "fn add(b:i32,a:i32)")]);
    let less = step(
        &signed,
        &[
            ("fn gone()->i32 { 0 }\n", ""),
            ("fn spare()->i32 { 1 }\n", ""),
        ],
    );
    retained(&signed, &less, &["m::gone", "m::spare"]);
    let more = step(
        &less,
        &[
            ("{ k:i32=2, j:i32=3 }", "{ j:i32=3, k:i32=2, l:i32=4 }"),
            (
                "fn read",
                "struct Late { x:i32=6 }\nfn gone()->i32 { 7 }\nfn read",
            ),
        ],
    );
    for name in [
        "m::Row.n",
        "m::Row.m",
        "m::Extra.k",
        "m::Extra.j",
        "m::add",
        "m::row",
    ] {
        assert_eq!(origin(&more, name), origin(&signed, name), "{name}");
    }
    assert_ne!(origin(&more, "m::gone"), origin(&base, "m::gone"));
    assert_eq!(call(&more, "m::read", &[]), 3);
}
