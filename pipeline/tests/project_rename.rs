//! 作者写明 `was 旧名` 或用结构化编辑改名时，声明的来源、引用它的补丁和活动状态都沿用
//! 原来的。没有写明的只算删除和新增。每次派生后都从归档重开。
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

fn layered(rule: &str, correction: &str) -> Vec<SourceFile> {
    vec![
        file("service", SERVICE, false),
        file("rule", rule, true),
        file("correction", correction, true),
    ]
}

fn compile(files: &[SourceFile]) -> Release {
    reopened(&Release::compile_project(files).unwrap_or_else(|why| panic!("{why}")))
}

fn reopened(release: &Release) -> Release {
    let archive = release.encode().unwrap();
    let full = Release::decode(&archive).unwrap_or_else(|why| panic!("{why}"));
    let source = Release::decode_project(&release.encode_project().unwrap());
    let source = source.unwrap_or_else(|why| panic!("{why}"));
    for fresh in [&full, &source] {
        assert_eq!(fresh.version(), release.version());
        assert_eq!(fresh.encode().unwrap(), archive);
        assert_eq!(
            fresh.project_files().unwrap(),
            release.project_files().unwrap()
        );
        assert_eq!(origins(fresh), origins(release));
    }
    source
}

fn derive(base: &Release, files: &[SourceFile], extra: Value) -> Result<Release, String> {
    base.with_project_files(files, &Default::default(), &extra)
}

fn apply(base: &Release, files: &[SourceFile]) -> Release {
    let next = derive(base, files, json!([])).unwrap_or_else(|why| panic!("{why}"));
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

fn origins(release: &Release) -> BTreeMap<String, Value> {
    let info = release.project_info().unwrap();
    let files = info["files"].as_array().unwrap().iter();
    files
        .flat_map(|file| file["definitions"].as_object().unwrap())
        .map(|(name, item)| (name.clone(), item["origin"].clone()))
        .collect()
}

fn origin(release: &Release, name: &str) -> Value {
    origins(release)
        .remove(name)
        .unwrap_or_else(|| panic!("{name}"))
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

/// 每个定义都还在，来源逐字相同，只有列出的声明和其中的匿名函数换了地址。
fn renamed(base: &Release, next: &Release, names: &[(&str, &str)]) {
    let address = |name: &str| {
        for (old, new) in names {
            if name == *old {
                return new.to_string();
            }
            let part = |name: &str| format!("\"name\":\"{}\"", name.split_once("::").unwrap().1);
            if name.contains("#derived") && name.contains(&part(old)) {
                return name.replace(&part(old), &part(new));
            }
        }
        name.to_owned()
    };
    let expected = origins(base).into_iter();
    let expected = expected.map(|(name, origin)| (address(&name), origin));
    assert_eq!(origins(next), expected.collect::<BTreeMap<_, _>>());
    let impact = base.impact(next);
    for field in ["reintroduced", "added", "removed"] {
        assert_eq!(impact[field], json!([]), "{field}: {impact}");
    }
    let names = names
        .iter()
        .map(|(old, new)| (old.to_string(), new.to_string()));
    let names = names.collect::<BTreeMap<_, _>>();
    assert_eq!(
        impact.get("renamed").cloned().unwrap_or(json!({})),
        json!(names)
    );
}

const HOST: &str = "module host : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=1 }
struct Rule { apply:fn(i32)->i32 }
registry Rules:Rule
form rule for Rules { body:apply }
impl Score for Row { fn score(self)->i32 { weight(self.n) } }
extend Row { margin:i32=weight(2) }
fn weight(n:i32,by:i32=({ let f=fn(x:i32){x+1}; f(1) }))->i32 { let f=fn(x:i32){x*by}; f(n) }
fn Row.old(self:Row,n:i32)->i32 { self.n + n }
var kept:i32 = weight(3)
rule named(n:i32)->i32 { weight(n) + 1 }
define Rules.plain = Rule { apply:fn(x:i32){weight(x)} }
fn preset(n:i32=weight(4))->i32 { n }
fn inner()->i32 { let f=fn(x:i32) { weight(x) + Row{}.old(x) }; f(1) + host.weight(1) }
fn both()->i32 { Row.old(Row{},1) + Row{}.old(2) + Row{}.score() }
fn nested(on:bool)->i32 { if on { weight(7) } else { 0 } }
fn slot()->i32 { kept += 1; kept + Row{}.margin + preset() + nested(true) }
";

const USER: &str = "module user : sim
use host.{weight, Row}
fn go()->i32 { weight(5) + Row{}.old(1) }
patch whole on host.weight { map(v) { v + 1000 } }
patch choose on host.both at call Row.old[1] { map(v) { v + 100 } }
patch step on host.nested at if > then > call weight > arg 1 { map(v) { v + weight(1) } }
patch method on host.Row.old { map(v) { v + 10 } }
";

fn written(text: &str, was: &str) -> String {
    let text = text
        .replace("fn weight", &format!("{was}fn grade"))
        .replace(
            "fn Row.old",
            &format!("{}fn Row.fresh", was.replace("weight", "Row.old")),
        );
    let mut result = String::new();
    // was 后面的旧名保留。
    for part in text.split_inclusive("was ") {
        let (kept, rest) = match result.ends_with("was ") {
            true => part.split_at(part.find(' ').unwrap()),
            false => ("", part),
        };
        result.push_str(kept);
        result.push_str(&rest.replace("weight", "grade").replace(".old", ".fresh"));
    }
    result
}

#[test]
fn a_declared_rename_keeps_every_identity_and_every_reference() {
    let files = [file("host", HOST, false), file("user", USER, true)];
    let base = compile(&files);
    let names = [
        ("host::weight", "host::grade"),
        ("host::Row.old", "host::Row.fresh"),
    ];
    let probes = ["host::inner", "host::both", "host::slot", "user::go"];
    let before = probes.map(|name| call(&base, name, &[]));
    let mut live = base.instantiate().unwrap();
    live.invoke("host::slot", &[]).unwrap();

    let draft = [
        file("host", &written(HOST, "was weight "), false),
        file("user", &written(USER, ""), true),
    ];
    assert!(
        draft[0].text.contains("was weight fn grade(")
            && draft[0].text.contains("was Row.old fn Row.fresh(")
    );
    let next = apply(&base, &draft);
    renamed(&base, &next, &names);
    assert_eq!(probes.map(|name| call(&next, name, &[])), before);
    for clause in ["user::whole", "user::choose", "user::step", "user::method"] {
        let (old, new) = (base.inspect(clause).unwrap(), next.inspect(clause).unwrap());
        assert_eq!(
            old["editableTarget"]["key"], new["editableTarget"]["key"],
            "{clause}"
        );
        assert_eq!(
            old["editableTargetOrigin"], new["editableTargetOrigin"],
            "{clause}"
        );
        assert_eq!(new["introducedTarget"], new["editableTarget"], "{clause}");
        assert_eq!(new["explicitlyRetargeted"], false, "{clause}");
        assert_eq!(
            old["introducedTargetOrigin"], new["introducedTargetOrigin"],
            "{clause}"
        );
    }
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    let mut twice = base.instantiate().unwrap();
    twice.invoke("host::slot", &[]).unwrap();
    let expected = twice.invoke("host::slot", &[]).unwrap();
    assert_eq!(live.invoke("host::slot", &[]).unwrap(), expected);

    // 结构化改名自己换掉全部引用，得到同一份程序。原文只改名字，不写 was。
    let edits = json!([
        {"rename":"host::weight","to":"host::grade"},
        {"rename":"host::Row.old","to":"host::Row.fresh"}
    ]);
    let edited = base.edit(&edits).unwrap_or_else(|why| panic!("{why}"));
    let edited = reopened(&edited);
    assert_eq!(edited.version(), next.version());
    let texts = [written(HOST, ""), written(USER, "")];
    assert_eq!(edited.project_files().unwrap().map(|f| f.text), texts);
    // 之后作者明确改选目标，才算转移。
    let choice = json!([{"retarget":"user::whole","target":"host::preset","key":"$entry"}]);
    let moved = reopened(&next.edit(&choice).unwrap());
    let whole = moved.inspect("user::whole").unwrap();
    assert_eq!(whole["explicitlyRetargeted"], true);
    assert_eq!(whole["introducedTarget"]["owner"], "host::grade");
    assert_eq!(origin(&moved, "user::whole"), origin(&base, "user::whole"));
    let (change, preview) = base.preview(&edits).unwrap();
    assert_eq!(
        base.derive(&change).unwrap().encode().unwrap(),
        preview.encode().unwrap()
    );
}

trait Texts {
    fn map(self, f: impl Fn(SourceFile) -> String) -> Vec<String>;
}

impl Texts for Vec<SourceFile> {
    fn map(self, f: impl Fn(SourceFile) -> String) -> Vec<String> {
        self.into_iter().map(f).collect()
    }
}

#[test]
fn a_rename_continues_through_later_generations() {
    let rule = |head: &str, name: &str| {
        RULE.replace("fn weight", &format!("{head}fn {name}"))
            .replace("{ weight(1)", &format!("{{ {name}(1)"))
    };
    let correction = |name: &str| CORRECTION.replace("call weight", &format!("call {name}"));
    let base = compile(&layered(RULE, CORRECTION));
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    let mut total = 5;
    let mut release = base.clone();
    let mut step = |head: &str, name: &str, names: &[(&str, &str)]| {
        let next = apply(&release, &layered(&rule(head, name), &correction(name)));
        renamed(&release, &next, names);
        let plan = live
            .prepare_project(&release, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        total += 5;
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), total);
        release = next.clone();
        next
    };
    let first = step("was weight ", "grade", &[("rule::weight", "rule::grade")]);
    // 标记可以删去、写回来，也可以写成带模块名的样子，程序不变。
    for head in ["", "was weight ", "was rule.weight ", ""] {
        assert_eq!(step(head, "grade", &[]).version(), first.version());
    }
    // 再次改名时写最近的名字或更早的名字都指同一个声明，也可以改回去。
    step("was grade ", "level", &[("rule::grade", "rule::level")]);
    step("was weight ", "rank", &[("rule::level", "rule::rank")]);
    let back = step("was rank ", "weight", &[("rule::rank", "rule::weight")]);
    assert_eq!(origin(&back, "rule::weight"), origin(&base, "rule::weight"));
    assert_ne!(back.version(), base.version());
}

#[test]
fn a_rename_without_a_declared_source_is_a_new_function() {
    let base = compile(&layered(RULE, CORRECTION));
    let rule = RULE.replace("weight(", "grade(");
    // 选中这次调用的补丁失去原来的操作，须由作者确认。
    let error = derive(&base, &layered(&rule, CORRECTION), json!([]))
        .err()
        .unwrap();
    assert!(
        error.contains("correction") && error.contains("weight"),
        "{error}"
    );
    let base = compile(&layered(RULE, "module correction : sim\n"));
    let next = apply(&base, &layered(&rule, "module correction : sim\n"));
    assert_ne!(origin(&next, "rule::grade"), origin(&base, "rule::weight"));
    assert!(origin(&next, "rule::grade")["addition"].is_string());
    assert_eq!(origin(&next, "rule::double"), origin(&base, "rule::double"));
    assert!(base.impact(&next).get("renamed").is_none());
}

#[test]
fn an_unclear_rename_is_rejected_instead_of_guessed() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn a()->i32 { 1 }
fn b()->i32 { 2 }
fn Row.c(self:Row)->i32 { self.n }
fn read(grade:i32)->i32 { a() + grade }
fn use_c()->i32 { Row{}.c() + b() }
";
    let base = compile(&[file("m", text, false)]);
    let draft = |pairs: &[(&str, &str)]| {
        let text = pairs.iter().fold(text.to_owned(), |text, (from, to)| {
            assert!(text.contains(from), "{from}");
            text.replace(from, to)
        });
        derive(&base, &[file("m", &text, false)], json!([]))
    };
    for (pairs, part) in [
        (
            vec![("fn a()", "was gone fn x()"), ("a() +", "x() +")],
            "没有这个函数",
        ),
        (
            vec![("fn a()", "fn a()->i32 { 1 }\nwas a fn x()")],
            "旧名仍指",
        ),
        (vec![("fn b()", "was a fn b()")], "已是另一个声明"),
        (
            vec![
                ("fn a()", "was a fn x()->i32 { 1 }\nwas a fn y()"),
                ("a() +", "x() +"),
            ],
            "另一个声明也写明",
        ),
        (
            vec![("fn Row.c(", "was Row.c fn d("), ("Row{}.c()", "d(Row{})")],
            "最后一段",
        ),
        // 模块要重新引入时来源无法沿用，不能悄悄丢下改名。
        (
            vec![
                ("fn b()", "var kept:i32 = 1\nfn b()"),
                ("fn a()", "was a fn x()"),
                ("a() +", "x() +"),
            ],
            "分开修改",
        ),
        // 引用没有跟着改，或改名后会落到局部变量上。
        (vec![("fn a()", "was a fn x()")], "`a`"),
        (
            vec![("fn a()", "was a fn grade()"), ("a() +", "grade() +")],
            "m.fox:6:",
        ),
    ] {
        let error = draft(&pairs).err().unwrap_or_else(|| panic!("{pairs:?}"));
        assert!(error.contains(part), "{pairs:?}: {error}");
    }
    for (edits, part) in [
        (json!([{"rename":"m::a","to":"m::grade"}]), "同名的变量"),
        (json!([{"rename":"m::a","to":"m::b"}]), "b"),
        (
            json!([{"rename":"m::a","to":"m::x"},{"rename":"m::b","to":"m::x"}]),
            "同一个名字",
        ),
        (json!([{"rename":"m::a","to":"n::x"}]), "最后一段"),
        (json!([{"rename":"m::a","to":"m::Row.x"}]), "最后一段"),
        (json!([{"rename":"m::a","to":"m::1x"}]), "无效"),
        (json!([{"rename":"m::a","to":"m::a"}]), "无效"),
        (json!([{"rename":"m::none","to":"m::x"}]), "不存在"),
        (json!([{"rename":"m::Row","to":"m::Line"}]), "普通函数"),
        (
            json!([{"rename":"m::a","to":"m::x"},{"remove":"m::a"}]),
            "m::a",
        ),
    ] {
        let error = base.edit(&edits).err().unwrap_or_else(|| panic!("{edits}"));
        assert!(error.contains(part), "{edits}: {error}");
    }
    // 两个名字互换须分两步。旧名在原声明还在时不能给别的声明用。
    let next = base.edit(&json!([{"rename":"m::a","to":"m::x"}])).unwrap();
    let mut files = next.project_files().unwrap();
    files[0].text.push_str("fn a()->i32 { 9 }\n");
    let error = derive(&next, &files, json!([])).err().unwrap();
    assert!(
        error.contains("m::a") && error.contains("用过的名字"),
        "{error}"
    );
    let error = next
        .edit(&json!([{"rename":"m::b","to":"m::a"}]))
        .err()
        .unwrap();
    assert!(error.contains("用过的名字"), "{error}");
}

#[test]
fn a_renamed_function_can_be_revised_removed_and_written_again() {
    let text = "module m : sim
fn old(n:i32)->i32 { if n == 0 { 0 } else { old(n-1) + 1 } }
fn read()->i32 { 5 }
";
    let base = compile(&[file("m", text, false)]);
    // 改名的同时改函数体，递归调用一起换名。
    let both = text
        .replace("fn old", "was old fn fresh")
        .replace("old(n-1) + 1", "fresh(n-1) + 2");
    let next = apply(&base, &[file("m", &both, false)]);
    renamed(&base, &next, &[("m::old", "m::fresh")]);
    assert_eq!(call(&next, "m::fresh", &[json!(3)]), 6);
    let edited = reopened(
        &base
            .edit(&json!([
                {"rename":"m::old","to":"m::fresh"},
                {"revise":"m::old","body":"{ if n == 0 { 0 } else { fresh(n-1) + 2 } }"}
            ]))
            .unwrap(),
    );
    assert_eq!(call(&edited, "m::fresh", &[json!(3)]), 6);
    renamed(&base, &edited, &[("m::old", "m::fresh")]);
    // 之后按新名字修订，首次的函数体仍可查到。
    let later = reopened(
        &next
            .edit(&json!([{"revise":"m::fresh","body":"{ n }"}]))
            .unwrap(),
    );
    let info = later.inspect("m::fresh").unwrap();
    assert!(info["introducedBody"].to_string().contains("old"), "{info}");
    assert_eq!(origin(&later, "m::fresh"), origin(&base, "m::old"));
    let gone = reopened(&later.edit(&json!([{"remove":"m::fresh"}])).unwrap());
    assert_eq!(origin(&gone, "m::read"), origin(&base, "m::read"));
    // 声明已经删去，两个名字都可以重新使用，来源各不相同。
    let mut files = gone.project_files().unwrap();
    files[0]
        .text
        .push_str("fn old(n:i32)->i32 { n }\nfn fresh(n:i32)->i32 { old(n) }\n");
    let again = apply(&gone, &files);
    let all = [
        origin(&again, "m::old"),
        origin(&again, "m::fresh"),
        origin(&base, "m::old"),
    ];
    assert!(all[0] != all[1] && all[1] != all[2] && all[0] != all[2]);
    // 后来追加的函数同样可以改名，前后都是那一次追加。
    files[0].text = files[0]
        .text
        .replace("fn old", "was old fn unit")
        .replace("{ old(n) }", "{ unit(n) }");
    let moved = apply(&again, &files);
    renamed(&again, &moved, &[("m::old", "m::unit")]);
    assert_eq!(call(&moved, "m::fresh", &[json!(4)]), 4);
}

#[test]
fn changed_rename_records_are_rejected_when_reopened() {
    let base = compile(&layered(RULE, CORRECTION));
    let next = base
        .edit(&json!([{"rename":"rule::weight","to":"rule::grade"}]))
        .unwrap();
    let source: Value = serde_json::from_str(&reopened(&next).encode_project().unwrap()).unwrap();
    assert_eq!(
        source["introductions"]["rule"]["renamed"],
        json!({"0":["grade"]})
    );
    let changes = [
        json!({}),
        json!({"0":[]}),
        json!({"0":["level"]}),
        json!({"0":["grade", "level"]}),
        json!({"0":["Row.grade"]}),
        json!({"1":["grade"]}),
        json!({"0":["grade"], "1":["double"]}),
        json!({"0":["grade"], "9":["other"]}),
    ];
    for records in changes {
        let mut archive = source.clone();
        archive["introductions"]["rule"]["renamed"] = records.clone();
        assert!(
            Release::decode_project(&archive.to_string()).is_err(),
            "{records}"
        );
    }
}

#[test]
fn a_merge_follows_a_rename_and_reports_what_it_cannot_follow() {
    let correction = "module correction : sim\nfn note()->i32 { 1 }\n";
    let files = layered(RULE, correction);
    let base = compile(&files);
    let mut named = files.clone();
    named[1].text = RULE
        .replace("fn weight", "was weight fn grade")
        .replace("{ weight(1)", "{ grade(1)");
    let structured = json!([{"rename":"rule::weight","to":"rule::grade"}]);
    let mut body = files.clone();
    body[1].text = RULE.replace("value * 2", "value * 6");
    body[2].text = correction.replace("{ 1 }", "{ 2 }");
    let mut other = files.clone();
    other[1].text = RULE.replace("next(message)", "next(message) + 1");
    other[2].text = body[2].text.clone();
    let restated = reopened(&base.edit(&structured).unwrap());
    for (current, draft, two) in [
        (apply(&base, &named), &body, 6),
        (apply(&base, &body), &named, 6),
        (apply(&base, &named), &other, 2),
        (apply(&base, &other), &named, 2),
        (restated.clone(), &other, 2),
    ] {
        let next = merged(&base, &current, draft).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(origin(&next, "rule::grade"), origin(&base, "rule::weight"));
        assert_eq!(origin(&next, "rule::double"), origin(&base, "rule::double"));
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), two);
        assert_eq!(call(&next, "correction::note", &[]), 2);
    }
    // 结构化改名没有在原文留下 was。双方都改过同一个函数时照样合并或明确报告。
    if let Ok(next) = merged(&base, &restated, &body) {
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 6);
        assert_eq!(origin(&next, "rule::grade"), origin(&base, "rule::weight"));
    }
    // 另一侧仍按旧名新写的引用、改成别的名字、删掉它，都不能悄悄合到一起。
    let mut called = files.clone();
    called[2].text = correction.replace("{ 1 }", "{ rule.weight(1) }");
    let mut patched = files.clone();
    patched[2].text = format!("{correction}patch more on rule.weight {{ map(v) {{ v + 1 }} }}\n");
    let mut other = files.clone();
    other[1].text = RULE
        .replace("fn weight", "was weight fn level")
        .replace("{ weight(1)", "{ level(1)");
    let mut deleted = files.clone();
    deleted[1].text = RULE
        .replace("fn weight(value: i32) -> i32 { value * 2 }\n\n", "")
        .replace("{ weight(1)", "{ 2");
    let current = apply(&base, &named);
    for draft in [&called, &patched, &other, &deleted] {
        assert!(merged(&base, &current, draft).is_err());
        let error = merged(&base, &apply(&base, draft), &named).err().unwrap();
        assert!(!error.is_empty());
    }
    // 一侧删掉又重写了同名函数，另一侧的改名说的是原来那个。
    let restored = apply(&apply(&base, &deleted), &files);
    let error = merged(&base, &restored, &named).err().unwrap();
    assert!(
        error.contains("冲突") && error.contains("rule::"),
        "{error}"
    );
}

#[test]
fn independent_changes_follow_a_rename() {
    let base = compile(&layered(RULE, CORRECTION));
    let change = |edits: Value| base.change(&edits).unwrap();
    let rename = change(json!([{"rename":"rule::weight","to":"rule::grade"}]));
    let body = change(json!([{"revise":"rule::weight","body":"{ value * 6 }"}]));
    let state = change(json!([{"revise":"service::decode","body":"{ 7 }"}]));
    for batch in [[rename.clone(), body.clone()], [body, rename.clone()]] {
        let next = base
            .derive_batch(&batch)
            .unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(origin(&next, "rule::grade"), origin(&base, "rule::weight"));
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 9);
    }
    assert!(base.derive_batch(&[rename.clone(), state]).is_ok());
    for edits in [
        json!([{"add":"module more : sim\nfn go()->i32 { rule.weight(1) }","path":"more.fox"}]),
        json!([{"rename":"rule::weight","to":"rule::level"}]),
        json!([{"add":"module more : sim\npatch up on rule.weight { map(v) { v } }","path":"more.fox"}]),
    ] {
        let other = change(edits);
        for batch in [
            [rename.clone(), other.clone()],
            [other.clone(), rename.clone()],
        ] {
            assert!(base.derive_batch(&batch).is_err(), "{:?}", other.edits());
        }
    }
}

#[test]
fn registered_entries_do_not_follow_a_rename_by_themselves() {
    let text = "module jobs : sim\nvar total:i32 = 0\nfn spare()->i32 { 1 }\ntask work() { total += 2; yield; total += spare() * 10 }\nfn read()->i32 { total }\n";
    let base = compile(&[file("jobs", text, false)]);
    let next = base.edit(&json!([
        {"rename":"jobs::spare","to":"jobs::unit"},{"rename":"jobs::work","to":"jobs::run"}
    ]));
    let next = reopened(&next.unwrap());
    renamed(
        &base,
        &next,
        &[("jobs::spare", "jobs::unit"), ("jobs::work", "jobs::run")],
    );
    let mut live = base.instantiate().unwrap();
    let entry = live.register_entry("jobs::spare").unwrap();
    live.work("jobs::work", &[]).unwrap();
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    assert!(
        live.adopt(&plan)
            .unwrap_err()
            .to_string()
            .contains("jobs::work")
    );
    live.drain_once().unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("jobs::read", &[]).unwrap(), 12);
    assert!(live.deliver(&entry, &[]).is_err());
    let names = origins(&next).into_keys().collect::<BTreeSet<_>>();
    assert!(names.contains("jobs::run") && !names.contains("jobs::work"));
}

#[test]
fn a_rename_can_be_combined_with_other_edits_of_its_users() {
    let host = "module host : sim
fn unit(n:i32)->i32 { n }
fn first()->i32 { let f=fn(x:i32) { unit(x) }; f(1) }
fn second()->i32 { let f=fn(x:i32) { unit(x) + 1 }; f(2) }
";
    let user = "module user : sim
use host.*
fn before()->i32 { 0 }
fn go()->i32 { unit(3) + before() }
patch more on host.unit { map(v) { v * 10 } }
";
    let files = [file("host", host, false), file("user", user, true)];
    let base = compile(&files);
    let rename = |text: &str| {
        text.replace("unit(", "size(")
            .replace("host.unit", "host.size")
    };
    // first 的体同时改写，user 则因为增加了状态而整个重新引入，节点从头编号。
    let changed = rename(host)
        .replace("fn size", "was unit fn size")
        .replace("{ size(x) }; f(1)", "{ size(x) }; f(1) + 5");
    let reissued = rename(user).replace("fn before", "var extra:i32 = 1\nfn before");
    let next = apply(
        &base,
        &[file("host", &changed, false), file("user", &reissued, true)],
    );
    assert_eq!(origin(&next, "host::size"), origin(&base, "host::unit"));
    assert_ne!(origin(&next, "user::go"), origin(&base, "user::go"));
    assert_eq!(call(&next, "host::first", &[]), 15);
    assert_eq!(call(&next, "host::second", &[]), 21);
    assert_eq!(call(&next, "user::go", &[]), 30);
    // 没有改写的 second 里，匿名函数仍是原来那个，改写过的 first 里是新的。
    let closure = |release: &Release, owner: &str| {
        let owner = format!("\"name\":\"{owner}\"");
        let all = origins(release).into_iter();
        let mut found = all.filter(|(name, _)| name.contains("#derived") && name.contains(&owner));
        found.next().unwrap().1
    };
    assert_eq!(closure(&next, "second"), closure(&base, "second"));
    assert_ne!(closure(&next, "first"), closure(&base, "first"));
    // 结构化编辑同样可以在一批里改名、改写使用方并重交另一个模块。
    let edited = base.edit(&json!([
        {"rename":"host::unit","to":"host::size"},
        {"revise":"host::first","body":"{ let f=fn(x:i32) { size(x) }; f(1) + 5 }"},
        {"remove":"user"}, {"add":reissued,"path":"user.fox"}
    ]));
    let edited = reopened(&edited.unwrap_or_else(|why| panic!("{why}")));
    assert_eq!(call(&edited, "host::first", &[]), 15);
    assert_eq!(call(&edited, "user::go", &[]), 30);
    assert_eq!(closure(&edited, "second"), closure(&base, "second"));
}

#[test]
fn an_old_name_left_in_a_rewritten_body_does_not_reach_another_declaration() {
    let files = [
        file("a", "module a : sim\nfn rate()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
        file(
            "bill",
            "module bill : sim\nuse a.*\nuse b.*\nfn total()->i32 { rate() }\n",
            false,
        ),
    ];
    let base = compile(&files);
    assert_eq!(call(&base, "bill::total", &[]), 1);
    let mut draft = files.to_vec();
    draft[0].text = files[0].text.replace("fn rate", "was rate fn grade");
    draft[2].text = files[2].text.replace("{ rate() }", "{ rate() + 10 }");
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(
        error.contains("a::rate") && error.contains("b::rate"),
        "{error}"
    );
    for (text, total) in [("{ grade() + 10 }", 11), ("{ b.rate() + 10 }", 12)] {
        draft[2].text = files[2].text.replace("{ rate() }", text);
        assert_eq!(call(&apply(&base, &draft), "bill::total", &[]), total);
    }
}

// 登记的回调、字段默认值和形参默认值里留下的旧写法同样要查。
#[test]
fn an_old_name_left_outside_function_bodies_is_also_reported() {
    let user = "module bill : sim
use a.*
use b.*
struct Rule { apply:fn(i32)->i32 }
registry Rules:Rule
form rule for Rules { body:apply }
rule named(n:i32)->i32 { rate() + n }
struct Row { n:i32=rate() }
fn preset(n:i32=rate())->i32 { n }
fn total()->i32 { let g=Rules[Rules.named].apply; g(0) * 100 + Row{}.n * 10 + preset() }
";
    let files = [
        file("a", "module a : sim\nfn rate()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
        file("bill", user, false),
    ];
    let base = compile(&files);
    assert_eq!(call(&base, "bill::total", &[]), 111);
    let mut draft = files.to_vec();
    draft[0].text = files[0].text.replace("fn rate", "was rate fn grade");
    for place in [
        "{ rate() + n }",
        "Row { n:i32=rate()",
        "preset(n:i32=rate()",
    ] {
        let left = place.replace("rate()", "rate() + 3");
        draft[2].text = user
            .replace(place, &left.replace("rate()", "KEPT"))
            .replace("rate()", "grade()")
            .replace("KEPT", "rate()");
        let error = derive(&base, &draft, json!([])).err().unwrap();
        assert!(
            error.contains("a::rate") && error.contains("b::rate"),
            "{place}: {error}"
        );
        draft[2].text = draft[2].text.replace("rate()", "grade()");
        apply(&base, &draft);
    }
}

#[test]
fn a_renamed_method_stays_on_the_type_it_was_written_for() {
    let files = [
        file("a", "module a : sim\nfn other()->i32 { 1 }\n", false),
        file("b", "module b : sim\nstruct Row { n:i32=1 }\n", false),
        file(
            "user",
            "module user : sim\nuse a.*\nuse b.*\nfn Row.make()->i32 { 4 }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.to_vec();
    draft[2].text = files[2]
        .text
        .replace("fn Row.make", "was Row.make fn Row.build");
    renamed(
        &base,
        &apply(&base, &draft),
        &[("user::Row.make", "user::Row.build")],
    );
    draft[0].text += "struct Row { n:i32=2 }\n";
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(
        error.contains("所属类型") && error.contains("a::Row"),
        "{error}"
    );
}

#[test]
fn a_call_added_by_another_change_is_compared_after_its_user_was_renamed() {
    let base = compile(&[
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
        file(
            "m",
            "module m : sim\nuse b.*\nfn rate()->i32 { 1 }\nfn total()->i32 { 0 }\n",
            false,
        ),
    ]);
    let both = base.change(&json!([
        {"rename":"m::rate","to":"m::grade"},{"rename":"m::total","to":"m::bill"}
    ]));
    let added = base
        .change(&json!([{"revise":"m::total","body":"{ rate() }"}]))
        .unwrap();
    assert_eq!(call(&base.derive(&added).unwrap(), "m::total", &[]), 1);
    let both = both.unwrap();
    for batch in [[both.clone(), added.clone()], [added, both]] {
        let error = base.derive_batch(&batch).err().unwrap();
        assert!(error.contains("b::rate"), "{error}");
    }
}

#[test]
fn a_name_released_in_the_same_batch_is_not_given_to_another_declaration() {
    let text = "module m : sim\nfn a()->i32 { 1 }\nfn b()->i32 { 2 }\nfn read()->i32 { b() }\n";
    let base = compile(&[file("m", text, false)]);
    let error = base.edit(&json!([
        {"remove":"m::b"},{"rename":"m::a","to":"m::b"},
        {"revise":"m::read","body":"{ b() + 10 }"}
    ]));
    assert!(error.err().unwrap().contains("已是另一个声明"));
    let draft = text
        .replace("fn b()->i32 { 2 }\n", "")
        .replace("fn a", "was a fn b")
        .replace("{ b() }", "{ b() + 10 }");
    let error = derive(&base, &[file("m", &draft, false)], json!([]))
        .err()
        .unwrap();
    assert!(error.contains("已是另一个声明"), "{error}");
}

#[test]
fn a_module_that_only_imports_the_name_keeps_its_state() {
    let files = [
        file(
            "a",
            "module a : sim\nfn f()->i32 { 1 }\nfn g()->i32 { 2 }\n",
            false,
        ),
        file(
            "b",
            "module b : sim\nuse a.{g, f}\nvar kept:i32 = 0\nfn step()->i32 { kept += 1; kept }\n",
            false,
        ),
        file("c", "module c : sim\nuse a.f\nvar kept:i32 = 0\n", false),
    ];
    let base = compile(&files);
    let mut live = base.instantiate().unwrap();
    live.invoke("b::step", &[]).unwrap();
    let next = reopened(&base.edit(&json!([{"rename":"a::f","to":"a::h"}])).unwrap());
    renamed(&base, &next, &[("a::f", "a::h")]);
    let texts = next.project_files().unwrap().map(|file| file.text);
    assert!(
        texts[1].contains("use a.{g, h}") && texts[2].contains("use a.h"),
        "{texts:?}"
    );
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("b::step", &[]).unwrap(), 2);
    // 草稿写成同样的内容，结果相同。漏改引入清单时指出名字找不到。
    let mut draft = next.project_files().unwrap();
    draft[0].text = files[0].text.replace("fn f", "was f fn h");
    assert_eq!(apply(&base, &draft).version(), next.version());
    draft[1].text = files[1].text.clone();
    assert!(derive(&base, &draft, json!([])).is_err());
}

#[test]
fn closures_of_an_added_function_keep_their_origin_when_it_is_renamed() {
    let first = compile(&[file(
        "m",
        "module m : sim\nstruct Row { n:i32=1 }\nfn keep()->i32 { 0 }\n",
        false,
    )]);
    let mut files = first.project_files().unwrap();
    files[0].text += "fn f()->i32 { let g=fn(x:i32){ let h=fn(y:i32){y+x}; h(1) }; g(1) }\n\
                      fn Row.f(self:Row)->i32 { let g=fn(x:i32){x+2}; g(self.n) }\n";
    let base = apply(&first, &files);
    let next =
        base.edit(&json!([{"rename":"m::f","to":"m::h"},{"rename":"m::Row.f","to":"m::Row.h"}]));
    let next = reopened(&next.unwrap());
    renamed(&base, &next, &[("m::f", "m::h"), ("m::Row.f", "m::Row.h")]);
    // 换回带闭包的函数体修订后再改一次名，来源仍然一致。
    let closure = origins(&next)
        .into_keys()
        .find(|name| name.contains("#derived") && name.contains("\"Row.h\""));
    let revised = next.edit(&json!([{"revise":closure.unwrap(),"body":"{ x+3 }"}]));
    let revised = reopened(&revised.unwrap());
    let last = reopened(
        &revised
            .edit(&json!([{"rename":"m::Row.h","to":"m::Row.last"}]))
            .unwrap(),
    );
    renamed(&revised, &last, &[("m::Row.h", "m::Row.last")]);
    assert_eq!(call(&last, "m::Row.last", &[json!({"n":1})]), 4);
}

#[test]
fn a_patch_on_an_indirect_call_follows_the_renamed_callee() {
    let host = "module m : sim
fn inc(x:i32)->i32 { x+1 }
fn run()->i32 { let f:fn(i32)->i32=inc; #spot f(1) }
fn nested()->i32 { deep(inc) }
fn deep(f:escaping fn(i32)->i32)->i32 { let g=fn(x:i32) { f(x) }; g(1) }
";
    let layer = "module layer : sim
patch p on m.run at #spot { map(v) { v+10 } }
";
    let base = compile(&[file("m", host, false), file("layer", layer, true)]);
    let next = reopened(
        &base
            .edit(&json!([{"rename":"m::inc","to":"m::plus"}]))
            .unwrap(),
    );
    renamed(&base, &next, &[("m::inc", "m::plus")]);
    assert_eq!(call(&next, "m::run", &[]), 12);
    assert_eq!(call(&next, "m::nested", &[]), 2);
    // 另一侧同时新写了选中这次调用的补丁，合并后仍是同一处。
    let mut draft = base.project_files().unwrap();
    draft[1].text += "patch q on m.run at #spot { map(v) { v+100 } }\n";
    let both = merged(&base, &next, &draft).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(call(&both, "m::run", &[]), 112);
}

#[test]
fn an_advice_edit_is_merged_with_a_rename_of_its_host() {
    let files = [
        file("m", "module m : sim\nfn f()->i32 { 1 }\n", false),
        file(
            "layer",
            "module layer : sim\npatch p on m.f { map(v) { v+1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut named = files.to_vec();
    named[0].text = files[0].text.replace("fn f", "was f fn g");
    named[1].text = files[1].text.replace("m.f", "m.g");
    let mut advice = files.to_vec();
    advice[1].text = files[1].text.replace("v+1", "v+2");
    for (left, right) in [(&named, &advice), (&advice, &named)] {
        let next = merged(&base, &apply(&base, left), right).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(call(&next, "m::g", &[]), 3);
        assert_eq!(origin(&next, "layer::p"), origin(&base, "layer::p"));
        assert_eq!(origin(&next, "m::g"), origin(&base, "m::f"));
    }
}

#[test]
fn a_name_taken_back_by_a_structured_edit_can_still_be_revised() {
    let base = compile(&[file(
        "m",
        "module m : sim\nprivate fn a()->i32 { 1 }\nfn read()->i32 { a() }\n",
        false,
    )]);
    let mut files = base.project_files().unwrap();
    files[0].text = files[0]
        .text
        .replace("fn a", "was a fn b")
        .replace("{ a() }", "{ b() }");
    let next = apply(&base, &files);
    let back = reopened(&next.edit(&json!([{"rename":"m::b","to":"m::a"}])).unwrap());
    let mut files = back.project_files().unwrap();
    assert_eq!(files[0].text, base.project_files().unwrap()[0].text);
    files[0].text = files[0].text.replace("{ 1 }", "{ 5 }");
    let last = apply(&back, &files);
    assert_eq!(call(&last, "m::read", &[]), 5);
    assert_eq!(origin(&last, "m::a"), origin(&base, "m::a"));
    // 作者自己写成同名的标记也不影响继续编辑。
    files[0].text = files[0].text.replace("fn a", "was a fn a");
    assert_eq!(apply(&last, &files).version(), last.version());
}

#[test]
fn a_method_name_that_begins_with_the_module_name_can_be_renamed() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn m.Row.f(self:Row)->i32 { let g=fn(x:i32){x}; g(self.n) }\nfn read()->i32 { Row{}.f() }\n";
    let base = compile(&[file("m", text, false)]);
    // 多段名字里的匿名函数仍按函数记来源，不当成字段。
    let owners = origins(&base)
        .into_values()
        .filter_map(|origin| origin.get("owner").cloned());
    assert_eq!(owners.collect::<Vec<_>>(), [json!("m::m.Row.f")]);
    let text = text.replace("Row{}.f()", "Row{}.g()");
    for was in ["m.Row.f", "m.m.Row.f"] {
        let draft = text.replace("fn m.Row.f", &format!("was {was} fn m.Row.g"));
        let next = apply(&base, &[file("m", &draft, false)]);
        renamed(&base, &next, &[("m::m.Row.f", "m::m.Row.g")]);
    }
}

const SHOP: &str = "module shop : sim
fn price(count:i32,item:i32)->i32 { count * 10 + item }
fn sell()->i32 { price(2,3) }
fn named()->i32 { price(item:3,count:2) }
";

const TAX: &str = "module tax : sim
patch up on shop.price { map(v) { v + 100 } }
patch pick on shop.sell at call price { map(v) { v + 1000 } }
";

fn report(error: &str) -> Value {
    serde_json::from_str(error).unwrap_or_else(|_| panic!("{error}"))
}

/// 派生，不成时按报告逐项确认后再试。
fn agreed(base: &Release, files: &[SourceFile]) -> (Value, Release) {
    let error = match derive(base, files, json!([])) {
        Ok(next) => return (Value::Null, reopened(&next)),
        Err(error) => report(&error),
    };
    let operations = error["signatures"]["operations"].as_array();
    let mut choices = operations.cloned().unwrap_or_default();
    for item in error["selectors"].as_array().unwrap() {
        let mut candidates = item["candidates"].as_array().unwrap().iter();
        // 单独一项还不够时，各项都标为无效，取列在最前的原位置。
        let valid = candidates.clone().find(|item| item["valid"] == true);
        choices.push(valid.or(candidates.next()).unwrap()["operation"].clone());
    }
    let next = derive(base, files, json!(choices));
    let next = next.unwrap_or_else(|why| panic!("{error}\n{why}"));
    (error, reopened(&next))
}

// 改名不免去改签名所需的确认。报告列出的操作可以直接交回，写旧名或新名都一样。
#[test]
fn a_rename_can_change_the_signature_in_the_same_batch() {
    let files = [file("shop", SHOP, false), file("tax", TAX, true)];
    let base = compile(&files);
    assert_eq!(call(&base, "shop::sell", &[]), 1123);
    let shop = SHOP.replace("price(", "cost(");
    // 补上有默认值的形参不影响旧调用，来源、补丁和状态一起沿用。
    let wider = shop.replace(
        "fn cost(count:i32,item:i32)",
        "was price fn cost(count:i32,item:i32,fee:i32=0)",
    );
    let tax = TAX.replace("price", "cost");
    let next = apply(
        &base,
        &[file("shop", &wider, false), file("tax", &tax, true)],
    );
    renamed(&base, &next, &[("shop::price", "shop::cost")]);
    assert_eq!(call(&next, "shop::sell", &[]), 1123);

    let swapped = shop.replace(
        "fn cost(count:i32,item:i32)",
        "was price fn cost(item:i32,count:i32)",
    );
    let draft = [file("shop", &swapped, false), file("tax", &tax, true)];
    let (error, next) = agreed(&base, &draft);
    let uses = error["signatures"]["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{error}");
    assert_eq!(uses[0]["caller"], "shop::sell");
    assert_eq!(error["selectors"].as_array().unwrap().len(), 2, "{error}");
    // sell 按新签名解释为 cost(item:2, count:3)。
    assert_eq!(call(&next, "shop::sell", &[]), 1132);
    assert_eq!(call(&next, "shop::named", &[]), 123);
    let impact = base.impact(&next);
    assert_eq!(impact["renamed"], json!({"shop::price":"shop::cost"}));
    assert_eq!(impact["reintroduced"], json!(["shop::cost"]));
    assert_eq!(
        (&impact["added"], &impact["removed"]),
        (&json!([]), &json!([]))
    );
    assert_ne!(origin(&next, "shop::cost"), origin(&base, "shop::price"));
    for name in ["shop::sell", "shop::named", "tax::up", "tax::pick"] {
        assert_eq!(origin(&next, name), origin(&base, name), "{name}");
    }
    for name in ["shop::price", "shop::cost"] {
        let edits = json!([
            {"rename":"shop::price","to":"shop::cost"},
            {"signature":"shop::price","declaration":"fn price(item:i32,count:i32)->i32"},
            {"confirm":name,"callers":["shop::sell"]},
            {"retarget":"tax::up","target":name,"key":"$entry"},
            {"retarget":"tax::pick","target":"shop::sell",
                "key":base.inspect("tax::pick").unwrap()["editableTarget"]["key"]}
        ]);
        let edited = base
            .edit(&edits)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let edited = reopened(&edited);
        assert_eq!(call(&edited, "shop::sell", &[]), 1132, "{name}");
        assert_eq!(origins(&edited), origins(&next), "{name}");
        let text = edited.project_files().unwrap()[0].text.replace(' ', "");
        assert!(
            text.contains("fncost(item:i32,count:i32)->i32{count*10+item}"),
            "{text}"
        );
    }
}

// 改签名的记录写着当时的名字。以后改名、再改签名、删除和同名重写都不能认错声明。
#[test]
fn signatures_and_names_can_change_in_turn() {
    let text = "module m : sim
fn f(a:i32,b:i32)->i32 { let g=fn(x:i32){x - b}; g(a) }
fn read()->i32 { f(a:5,b:2) }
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
    let signed = step(&base, &[("fn f(a:i32,b:i32)", "fn f(b:i32,a:i32)")]);
    assert_ne!(origin(&signed, "m::f"), origin(&base, "m::f"));
    let moved = step(&signed, &[("fn f(", "was f fn h("), ("{ f(", "{ h(")]);
    renamed(&signed, &moved, &[("m::f", "m::h")]);
    assert_eq!(call(&moved, "m::read", &[]), 3);
    // 首次的声明头是改签名时写下的那一份，名字按现在的写。
    let info = moved.inspect("m::h").unwrap();
    assert_eq!(info["introducedSignature"], info["editableSignature"]);
    let again = step(
        &moved,
        &[("fn h(b:i32,a:i32)", "fn h(a:i32,c:i32=0,b:i32)")],
    );
    assert_ne!(origin(&again, "m::h"), origin(&moved, "m::h"));
    assert_eq!(origin(&again, "m::read"), origin(&base, "m::read"));
    let archive = again.encode().unwrap();
    assert_eq!(archive.matches("\"signatures\"").count(), 1);
    // 跨过几代直接比较时，仍是同一个声明换了名字和签名。
    let impact = base.impact(&again);
    assert_eq!(impact["renamed"], json!({"m::f":"m::h"}));
    assert!(
        impact["reintroduced"]
            .as_array()
            .unwrap()
            .contains(&json!("m::h"))
    );
    let back = step(&again, &[("was f fn h(", "was h fn f("), ("{ h(", "{ f(")]);
    renamed(&again, &back, &[("m::h", "m::f")]);
    let gone = step(
        &back,
        &[
            (
                "was h fn f(a:i32,c:i32=0,b:i32)->i32 { let g=fn(x:i32){x - b}; g(a) }\n",
                "",
            ),
            ("f(a:5,b:2)", "7"),
        ],
    );
    assert!(!gone.encode().unwrap().contains("\"signatures\""));
    let restored = step(
        &gone,
        &[("fn read", "fn f(b:i32,a:i32)->i32 { b }\nfn read")],
    );
    let origins = [&base, &signed, &again, &restored].map(|release| {
        origin(
            release,
            "m::f"
                .replace(
                    'f',
                    if std::ptr::eq(release, &again) {
                        "h"
                    } else {
                        "f"
                    },
                )
                .as_str(),
        )
    });
    for (at, origin) in origins.iter().enumerate() {
        assert!(!origins[..at].contains(origin), "{at}");
    }
    assert_eq!(origin(&restored, "m::read"), origin(&base, "m::read"));
}

// 同一份草稿里改函数名和字段。撤下的字段、新字段和保留字段的默认值都用到这个函数。
#[test]
fn a_rename_can_be_combined_with_field_changes() {
    let text = "module m : sim
fn unit(n:i32)->i32 { n }
struct Row { kept:i32=unit(1), old:i32=unit(2), qty:i32=unit(3) }
var row:Row=default
fn read()->i32 { row.kept + unit(10) }
";
    let base = compile(&[file("m", text, false)]);
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke("m::read", &[]).unwrap(), 11);
    let draft = "module m : sim
was unit fn size(n:i32)->i32 { n }
struct Row { fresh:i32=size(5), kept:i32=size(1), amount was qty:i32=size(4) }
var row:Row=default
fn read()->i32 { row.kept + size(10) + row.fresh * 100 + row.amount * 1000 }
";
    let next = apply(&base, &[file("m", draft, false)]);
    assert_eq!(origin(&next, "m::size"), origin(&base, "m::unit"));
    for name in ["m::Row", "m::row", "m::read"] {
        assert_eq!(origin(&next, name), origin(&base, name), "{name}");
    }
    let impact = base.impact(&next);
    assert_eq!(impact["reintroduced"], json!([]));
    assert_eq!(
        impact["members"]["added"],
        json!(["m::Row.amount", "m::Row.fresh"])
    );
    let migration = faux_pipeline::evolution::Migration::default().discard_field("m::Row", "old");
    let plan = live.prepare_project(&base, &next, migration).unwrap();
    assert!(plan.blockers().is_empty(), "{:?}", plan.blockers());
    live.adopt(&plan).unwrap();
    // 改名的 amount 沿用 qty 的旧值 3。
    assert_eq!(live.invoke("m::read", &[]).unwrap(), 3511);
}

// 删去 b 以后把 a 改名为 b，首次的声明和来源都是 a 的。
#[test]
fn a_released_name_can_be_taken_by_a_later_rename() {
    let text = "module m : sim
fn b()->i32 { 2 }
fn a()->i32 { let f=fn(x:i32){x + 1}; f(0) }
fn read()->i32 { a() }
";
    let base = compile(&[file("m", text, false)]);
    let gone = reopened(&base.edit(&json!([{"remove":"m::b"}])).unwrap());
    let next = reopened(&gone.edit(&json!([{"rename":"m::a","to":"m::b"}])).unwrap());
    renamed(&gone, &next, &[("m::a", "m::b")]);
    let info = next.inspect("m::b").unwrap();
    assert_eq!(
        info["introducedBody"],
        base.inspect("m::a").unwrap()["introducedBody"]
    );
    assert_eq!(origin(&next, "m::b"), origin(&base, "m::a"));
    // 草稿从最初的版本签出，它的 b 是另一个声明，不能接到改名后的函数上。
    let draft = [file(
        "m",
        &format!("{text}fn more()->i32 {{ b() }}\n"),
        false,
    )];
    let error = merged(&base, &next, &draft).err().unwrap();
    assert!(error.contains("冲突"), "{error}");
    let edited = [file("m", &text.replace("{ 2 }", "{ 3 }"), false)];
    assert!(merged(&base, &next, &edited).is_err());
}

// 后来的模块记下了 f 改签名的那一次。f 删去以后，原有的 g 可以改名为 f，旧记录不指它。
#[test]
fn a_record_of_a_removed_function_does_not_describe_the_next_holder_of_its_name() {
    let lib = "module lib : sim
struct Row { n:i32=1 }
fn f()->i32 { 1 }
fn g()->i32 { 2 }
fn Row.p(self:Row)->i32 { 3 }
fn Row.q(self:Row)->i32 { 4 }
fn hook()->i32 { 5 }
fn spare()->i32 { 6 }
";
    let base = compile(&[file("lib", lib, false)]);
    let step = |last: &Release, edits: Value| {
        let next = last.edit(&edits).unwrap_or_else(|why| panic!("{why}"));
        reopened(&next)
    };
    let sign = |name: &str, head: &str| json!([{"signature":name,"declaration":head}]);
    let required = sign("lib::f", "fn f(x:i32)->i32");
    let user = |text: &str| json!([{"path":"user.fox","add":format!("module user : sim\n{text}")}]);
    let release = |gone: &str| json!([{"revise":"user::read","body":"{ 0 }"},{"remove":gone}]);
    let read = "fn read()->i32 { lib.f(1) }\n";
    let cases = [
        // 审核给出的序列。
        (
            vec![required.clone(), user(read), release("lib::f")],
            "lib::g",
            "lib::f",
        ),
        // 使用方还引用着接过名字的那个函数。
        (
            vec![
                required.clone(),
                user(&format!("{read}fn kept()->i32 {{ lib.g() }}\n")),
                release("lib::f"),
            ],
            "lib::g",
            "lib::f",
        ),
        // 记录写下的是改过的名字。
        (
            vec![
                required.clone(),
                json!([{"rename":"lib::f","to":"lib::h"}]),
                user("fn read()->i32 { lib.h(1) }\n"),
                release("lib::h"),
            ],
            "lib::g",
            "lib::h",
        ),
        (
            vec![
                sign("lib::Row.p", "fn Row.p(self:Row,x:i32)->i32"),
                user("fn read()->i32 { lib.Row{}.p(1) }\n"),
                release("lib::Row.p"),
            ],
            "lib::Row.q",
            "lib::Row.p",
        ),
        // 使用方的函数整个删去，或补丁改选了目标。
        (
            vec![
                required.clone(),
                user(&format!("{read}fn rest()->i32 {{ 0 }}\n")),
                json!([{"remove":"user::read"},{"remove":"lib::f"}]),
            ],
            "lib::g",
            "lib::f",
        ),
        (
            vec![
                required.clone(),
                user("patch p on lib.f { map(v) { v + 1 } }\n"),
                json!([{"retarget":"user::p","target":"lib::hook","key":"$entry"},{"remove":"lib::f"}]),
            ],
            "lib::g",
            "lib::f",
        ),
    ];
    for (at, (edits, from, to)) in cases.into_iter().enumerate() {
        let before = edits
            .into_iter()
            .fold(base.clone(), |last, edits| step(&last, edits));
        let next = step(&before, json!([{"rename":from,"to":to}]));
        assert_eq!(origin(&next, to), origin(&base, from), "{at}");
        assert_eq!(call(&next, "lib::spare", &[]), 6, "{at}");
        // 重开以后还能继续改。
        let next = step(&next, json!([{"revise":"lib::spare","body":"{ 7 }"}]));
        assert_eq!(call(&next, "lib::spare", &[]), 7, "{at}");
    }
    // 追加的函数删去以后也可以让出名字。
    let more = format!("{lib}fn more()->i32 {{ 8 }}\n");
    let added = apply(&base, &[file("lib", &more, false)]).without_project();
    let edits = [
        user("fn read()->i32 { lib.more() }\n"),
        release("lib::more"),
        json!([{"rename":"lib::g","to":"lib::more"}]),
    ];
    let next = edits.into_iter().fold(added, |last, edits| {
        let next = last.edit(&edits).unwrap();
        Release::decode(&next.encode().unwrap()).unwrap_or_else(|why| panic!("{why}"))
    });
    assert_eq!(call(&next, "lib::more", &[]), 2);
}

// 名字换过主人也不能随意添上追加记录。引入时就写着这个名字、现在仍指同一个声明的，记录只能指它。
#[test]
fn a_reused_name_does_not_excuse_a_false_record() {
    let lib = "module lib : sim
fn f()->i32 { 1 }
fn g()->i32 { 2 }
fn other()->i32 { 3 }
";
    let base = Release::compile(&[file("lib", lib, false)]).unwrap();
    let edited = |last: &Release, edits: Value| last.edit(&edits).unwrap();
    // other 确实改过签名，user 因此有一份真实的记录。
    let sign = |name: &str| {
        let head = format!("fn {name}(x:i32)->i32");
        json!([{"signature":format!("lib::{name}"),"declaration":head}])
    };
    let kept = edited(&base, sign("other"));
    let gone = edited(&edited(&kept, sign("f")), json!([{"remove":"lib::f"}]));
    let taken = edited(&gone, json!([{"rename":"lib::g","to":"lib::f"}]));
    for used in [
        "fn read()->i32 { lib.f() }",
        "patch p on lib.f { map(v) { v + 1 } }",
    ] {
        let user = format!(
            "module user : sim\n{used}\nfn real()->i32 {{ lib.other(1) }}\nfn rest()->i32 {{ 0 }}\n"
        );
        // 名字换过主人和没有换过时都拒绝，使用方修订过别处也一样。
        for lib in [&taken, &kept] {
            let first = edited(lib, json!([{"path":"user.fox","add":user}]));
            let later = edited(&first, json!([{"revise":"user::rest","body":"{ 1 }"}]));
            for release in [first, later] {
                let mut archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
                Release::decode(&archive.to_string()).unwrap();
                let member = &mut archive["introductions"]["user"]["group"][0];
                assert_eq!(member["module"], "user");
                assert!(member["additions"]["lib::other"].is_string());
                member["additions"]["lib::f"] = json!("a".repeat(64));
                let error = Release::decode(&archive.to_string()).err().expect(used);
                assert!(error.contains("追加声明不符：user → lib::f"), "{error}");
            }
        }
    }
}

// 跨过删除和改名两步直接比较。旧 b 和改名而来的 b 是两个声明，各有各的记录。
#[test]
fn a_reused_name_is_reported_once_for_each_declaration() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn a()->i32 { 1 }
fn b()->i32 { 2 }
fn Row.p(self:Row)->i32 { 3 }
fn Row.q(self:Row)->i32 { 4 }
fn first()->i32 { a() }
fn second()->i32 { b() }
fn third()->i32 { 5 }
";
    let base = compile(&[file("m", text, false)]);
    let step = |last: &Release, edits: Value| reopened(&last.edit(&edits).unwrap());
    for (kept, lost, gone) in [
        ("m::a", "m::b", "m::#method.b"),
        ("m::Row.p", "m::Row.q", "m::#method.Row.q"),
    ] {
        let released = step(
            &base,
            json!([{"remove":lost},{"revise":"m::second","body":"{ 0 }"}]),
        );
        let next = step(&released, json!([{"rename":kept,"to":lost}]));
        let impact = base.impact(&next);
        assert_eq!(impact["renamed"], json!({kept:lost}), "{impact}");
        assert_eq!(impact["removed"], json!([lost]), "{impact}");
        assert_eq!(impact["added"], json!([]), "{impact}");
        assert_eq!(impact["reintroduced"], json!([]), "{impact}");
        let has =
            |field: &str, name: &str| impact[field].as_array().unwrap().contains(&json!(name));
        assert!(!has("changed", lost), "{impact}");
        for name in [lost, gone, "m::second"] {
            assert!(has("affected", name), "{name}: {impact}");
        }
        assert!(!has("affected", "m::third"), "{impact}");
        let changes = base.changed_revisions(&next).unwrap();
        let origins =
            |name: &str| ["before", "after"].map(|side| changes[name][side]["origin"].clone());
        assert_eq!(origins(lost), [origin(&base, kept), origin(&next, lost)]);
        assert_eq!(origins(gone), [origin(&base, lost), Value::Null]);
        // 旧使用方通到被删的那一个，没有接到改名而来的同名函数上。
        if lost == "m::b" {
            let diff = base.revision_diff(&next).unwrap();
            let paths = diff.paths("m::second");
            assert!(
                paths.contains(&vec!["m::second".into(), gone.into()]),
                "{paths:?}"
            );
            assert!(
                !paths.iter().flatten().any(|name| name == lost),
                "{paths:?}"
            );
        }
        // 反过来比较时，b 是新增的，a 是改回原名的那一个。
        let back = next.impact(&base);
        assert_eq!(back["renamed"], json!({lost:kept}), "{back}");
        assert_eq!(back["added"], json!([lost]), "{back}");
        assert_eq!(back["removed"], json!([]), "{back}");
        assert_eq!(back["reintroduced"], json!([]), "{back}");
        let changes = next.changed_revisions(&base).unwrap();
        assert_eq!(changes[kept]["before"]["origin"], origin(&next, lost));
        assert_eq!(changes[lost]["before"], Value::Null);
        // 逐步比较没有同名的两个声明，写法不变。
        let changes = base.changed_revisions(&released).unwrap();
        assert_eq!(changes[lost]["after"], Value::Null);
        assert!(!changes.contains_key(gone));
        renamed(&released, &next, &[(kept, lost)]);
    }
}

// `use a.f` 先找模块 a.f，再找 a 中的函数 f。声明形式也先于同名函数。
#[test]
fn a_rename_leaves_an_import_of_a_submodule_or_form_alone() {
    let files = [
        file(
            "a",
            "module a : sim
struct Rule { apply:fn(i32)->i32 }
registry Rules:Rule
form rule for Rules { body:apply }
fn f()->i32 { 0 }
fn rule()->i32 { 3 }
fn own()->i32 { f() * 10 + rule() }
",
            false,
        ),
        file("a.f", "module a.f : sim\nfn value()->i32 { 1 }\n", false),
        file(
            "c",
            "module c : sim\nuse a.f\nfn read()->i32 { f.value() }\n",
            false,
        ),
        file(
            "d",
            "module d : sim\nuse a.{f}\nfn read()->i32 { f() + 7 }\n",
            false,
        ),
        file(
            "e",
            "module e : sim\nuse a.rule\nrule named(n:i32)->i32 { n + 1 }\n\
             fn read()->i32 { let g=a.Rules[a.Rules.named].apply; g(1) }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let results = |release: &Release| {
        ["a::own", "c::read", "d::read", "e::read"].map(|name| call(release, name, &[]))
    };
    let expected = [3, 1, 7, 2].map(Value::from);
    assert_eq!(results(&base), expected);
    let names = [("a::f", "a::h"), ("a::rule", "a::rate")];
    let edits = names.map(|(old, new)| json!({"rename":old,"to":new}));
    let next = reopened(&base.edit(&json!(edits)).unwrap());
    renamed(&base, &next, &names);
    assert_eq!(results(&next), expected);
    let texts = next.project_files().unwrap();
    // 只有真正引入函数的 d 换了写法。
    for (at, text) in [(1, &files[1]), (2, &files[2]), (4, &files[4])] {
        assert_eq!(texts[at], *text);
    }
    assert!(texts[3].text.contains("use a.{h}"), "{}", texts[3].text);
    // 草稿写明的改名相同，不必改 c 和 e。
    let mut draft = files.clone();
    draft[0].text = files[0]
        .text
        .replace("fn f()", "was f fn h()")
        .replace("fn rule()", "was rule fn rate()")
        .replace("f() * 10 + rule()", "h() * 10 + rate()");
    draft[3].text = files[3]
        .text
        .replace("{f}", "{h}")
        .replace("f() + 7", "h() + 7");
    let written = apply(&base, &draft);
    renamed(&base, &written, &names);
    assert_eq!(results(&written), expected);
    // 没有同名的子模块时，`use a.f` 引入的就是函数，照常换名。
    let plain = [
        file("a", "module a : sim\nfn f()->i32 { 5 }\n", false),
        file(
            "c",
            "module c : sim\nuse a.f\nfn read()->i32 { f() }\n",
            false,
        ),
    ];
    let base = compile(&plain);
    let next = reopened(&base.edit(&json!([{"rename":"a::f","to":"a::h"}])).unwrap());
    assert_eq!(call(&next, "c::read", &[]), 5);
    assert!(next.project_files().unwrap()[1].text.contains("use a.h"));
}

// 一侧改名，另一侧改签名、函数体或选中它的补丁，两个方向结果相同。
#[test]
fn a_merge_combines_a_rename_with_signature_and_body_changes() {
    let shop = "module shop : sim
fn price(
    count:i32,
    item:i32,
)->i32 {
    let base = count * 10
    base + item
}
fn sell()->i32 { price(2,3) }
fn other()->i32 { price(1,1) + 1 }
";
    let tax = "module tax : sim
patch pick on shop.sell at call price { map(v) { v + 1000 } }
";
    let files = vec![file("shop", shop, false), file("tax", tax, true)];
    let base = compile(&files);
    let edit = |pairs: &[(usize, &str, &str)]| {
        let mut files = files.clone();
        for (at, from, to) in pairs {
            assert!(files[*at].text.contains(from), "{from}");
            files[*at].text = files[*at].text.replace(from, to);
        }
        files
    };
    let named = edit(&[
        (0, "price(", "cost("),
        (0, "fn cost(", "was price fn cost("),
        (1, "price", "cost"),
    ]);
    let structured = base
        .edit(&json!([{"rename":"shop::price","to":"shop::cost"}]))
        .unwrap();
    let structured = reopened(&structured);
    let cases = [
        (
            edit(&[
                (0, "    item:i32,\n", "    item:i32,\n    fee:i32=7,\n"),
                (0, "base + item", "base + item + fee"),
            ]),
            1030,
        ),
        (edit(&[(0, "count * 10", "count * 20")]), 1043),
        (edit(&[(0, "+ 1 }", "+ 5 }")]), 1023),
        (edit(&[(1, "v + 1000", "v + 2000")]), 2023),
    ];
    for (at, (other, sold)) in cases.iter().enumerate() {
        let theirs = apply(&base, other);
        for (current, draft) in [(&apply(&base, &named), other), (&theirs, &named)] {
            let next = merged(&base, current, draft).unwrap_or_else(|why| panic!("{at}: {why}"));
            assert_eq!(call(&next, "shop::sell", &[]), *sold, "{at}");
            assert_eq!(
                origin(&next, "shop::cost"),
                origin(&base, "shop::price"),
                "{at}"
            );
        }
        // 结构化改名没有留下 was，改到同一个函数时可以要求确认，不能合错。
        match merged(&base, &structured, other) {
            Ok(next) => assert_eq!(call(&next, "shop::sell", &[]), *sold, "{at}"),
            Err(why) => assert!(why.contains("冲突"), "{at}: {why}"),
        }
    }
    // 另一侧换了形参次序并改写调用。改名的一侧没有碰过实参，两处改动可以合在一起。
    let swapped = edit(&[
        (
            0,
            "    count:i32,\n    item:i32,\n",
            "    item:i32,\n    count:i32,\n",
        ),
        (0, "price(2,3)", "price(count:2,item:3)"),
        (0, "price(1,1)", "price(item:1,count:1)"),
    ]);
    let (_, theirs) = agreed(&base, &swapped);
    for (current, draft) in [(&apply(&base, &named), &swapped), (&theirs, &named)] {
        match merged(&base, current, draft) {
            Ok(next) => {
                assert_eq!(call(&next, "shop::sell", &[]), 1023);
                assert_ne!(origin(&next, "shop::cost"), origin(&base, "shop::price"));
            }
            Err(why) => assert!(why.contains("price") || why.contains("cost"), "{why}"),
        }
    }
}
