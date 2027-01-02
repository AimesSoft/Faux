//! 在已有模块里新写函数，不改变原有声明的引入身份、绑定和活动状态。
//! 每次派生后都从归档重开，确认记录足以继续编辑。
use faux::SourceFile;
use faux_pipeline::{
    evolution::Error,
    release::{Release, project_file_diff},
};
use serde_json::{Value, json};

const SERVICE: &str = include_str!("../../examples/evolving/service.fox");
const RULE: &str = include_str!("../../examples/evolving/rule.fox");
const CORRECTION: &str = include_str!("../../examples/evolving/correction.fox");
const HELPER: &str = "fn extra_helper() -> i32 { 5 }";
const RECEIVE: &str = "service::receive";
const PREMIUM: &str = "correction::premium";

fn file(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    }
}

fn service() -> Vec<SourceFile> {
    vec![file("service", SERVICE, false)]
}

fn layered() -> Vec<SourceFile> {
    vec![
        file("service", SERVICE, false),
        file("rule", RULE, true),
        file("correction", CORRECTION, true),
    ]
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

/// 基础版的每个定义都仍在，来源和引用位置逐项不变。
fn retained(base: &Release, next: &Release) {
    for name in names(base) {
        let (old, new) = (base.inspect(&name).unwrap(), next.inspect(&name).unwrap());
        assert_eq!(old["origin"], new["origin"], "{name}");
        for field in ["editableTarget", "introducedTarget", "editableTargetOrigin"] {
            assert_eq!(old[field], new[field], "{name} {field}");
        }
    }
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    assert_eq!(impact["removed"], json!([]), "{impact}");
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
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

#[test]
fn a_helper_at_any_position_keeps_the_running_state() {
    let base = reopened(&Release::compile_project(&service()).unwrap());
    let positions = insertions(SERVICE, HELPER);
    for text in positions
        .into_iter()
        .chain([format!("{SERVICE}\n{HELPER}")])
        .chain([SERVICE.replace('\n', "\r\n") + "\r\n// 说明\r\n" + HELPER])
    {
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), 1);
        let next = apply(&base, &[file("service", &text, false)]);
        retained(&base, &next);
        assert_eq!(
            base.impact(&next)["added"],
            json!(["service::extra_helper"])
        );
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), 2, "{text}");
        assert_eq!(live.invoke("service::extra_helper", &[]).unwrap(), 5);
        let added = next.inspect("service::extra_helper").unwrap();
        assert!(added["origin"]["addition"].is_string());
        assert_ne!(added["origin"]["change"], origin(&base, RECEIVE)["change"]);
        let range: std::ops::Range<usize> =
            serde_json::from_value(added["projectSource"]["range"].clone()).unwrap();
        assert_eq!(&text[range], HELPER);
        let decode = next.inspect("service::decode").unwrap();
        let range: std::ops::Range<usize> =
            serde_json::from_value(decode["projectSource"]["range"].clone()).unwrap();
        assert!(text[range].starts_with("fn decode("));
    }
}

#[test]
fn a_helper_in_a_patched_module_keeps_the_selected_call_and_its_effect() {
    let files = layered();
    let base = reopened(&Release::compile_project(&files).unwrap());
    assert_eq!(call(&base, RECEIVE, &[json!("two")]), 5);
    for text in insertions(RULE, HELPER) {
        let mut draft = files.clone();
        draft[1].text = text;
        let next = apply(&base, &draft);
        retained(&base, &next);
        let premium = next.inspect(PREMIUM).unwrap();
        assert_eq!(premium["explicitlyRetargeted"], false);
        assert_eq!(premium["editableTarget"]["owner"], "rule::double");
        let range: std::ops::Range<usize> =
            serde_json::from_value(premium["targetSource"]["range"].clone()).unwrap();
        assert_eq!(&draft[1].text[range], "weight(1)");
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 10);
        assert_eq!(live.invoke("rule::extra_helper", &[]).unwrap(), 5);
    }
}

#[test]
fn later_text_and_structured_edits_continue_from_the_reopened_project() {
    let mut files = layered();
    let first = reopened(&Release::compile_project(&files).unwrap());
    let mut live = first.instantiate().unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    let mut adopt = |base: &Release, next: &Release, message: &str, total: i32| {
        retained(base, next);
        let plan = live
            .prepare_project(base, next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!(message)]).unwrap(), total);
    };
    // 新函数与旧函数体在同一次保存里一起改。
    files[1].text = RULE
        .replace("fn weight", &format!("{HELPER}\n\nfn weight"))
        .replace("value * 2", "value * extra_helper()");
    let second = apply(&first, &files);
    adopt(&first, &second, "two", 13);
    let identity = origin(&second, "rule::extra_helper");
    // 修订新函数自身，另在别处再加一个。
    files[1].text = files[1].text.replace("{ 5 }", "{ base() + 1 }") + "fn base() -> i32 { 6 }\n";
    files[0].text = format!("{SERVICE}fn count() -> i32 {{ connection.accepted }}\n");
    let third = apply(&second, &files);
    adopt(&second, &third, "two", 23);
    assert_eq!(origin(&third, "rule::extra_helper"), identity);
    assert_eq!(call(&third, "service::count", &[]), 0);
    let body = &third.inspect("rule::extra_helper").unwrap()["introducedBody"];
    assert_eq!(
        body["block"]["stmts"][0]["kind"]["Expr"]["kind"]["Int"],
        "5"
    );
    // 已追加的函数在文件中挪动位置，不产生新的程序版本。
    let mut moved = files.clone();
    moved[1].text = files[1]
        .text
        .replace("fn base() -> i32 { 6 }\n", "")
        .replacen("fn weight", "fn base() -> i32 { 6 }\nfn weight", 1);
    let same = apply(&third, &moved);
    assert_eq!(same.version(), third.version());
    assert_ne!(same.project_revision(), third.project_revision());
    // 结构化修订写回这份原文，只改动选中的字节。
    let fourth = same
        .edit(&json!([
            {"revise":"rule::base","body":"{ 8 }"},
            {"patch":"rule::bonus","target":"rule::base","op":"add","value":1}
        ]))
        .unwrap();
    let fourth = reopened(&fourth);
    adopt(&third, &same, "one", 24);
    adopt(&same, &fourth, "two", 37);
    let written = fourth.project_files().unwrap();
    let expected = moved[1].text.replace("{ 6 }", "{ 8 }");
    let suffix = written[1].text.strip_prefix(&expected).unwrap();
    assert!(suffix.trim().starts_with("patch bonus on rule.base"));
    // 追加子句之后还可以继续加函数。
    let mut last = written.clone();
    last[1].text = written[1]
        .text
        .replacen("fn base", "fn spare() -> i32 { base() }\nfn base", 1);
    let fifth = apply(&fourth, &last);
    adopt(&fourth, &fifth, "one", 38);
    assert_eq!(call(&fifth, "rule::spare", &[]), 9);
    for name in ["rule::extra_helper", "rule::base", "rule::bonus"] {
        assert_eq!(origin(&fourth, name), origin(&fifth, name));
    }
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
fn slot()->i32 { tally<Row> += 1; tally<Row> }
"#;

#[test]
fn declarations_named_by_their_index_keep_their_identity() {
    let source = |text: &str| {
        vec![
            file("shapes", text, false),
            file(
                "layer",
                "module layer : sim\npatch margin on shapes.Row.margin { map(v) { v + 100 } }\n\
                 patch tuned on shapes.total { map(v) { v + 1000 } }",
                true,
            ),
        ]
    };
    let base = reopened(&Release::compile_project(&source(SHAPES)).unwrap());
    let probes = ["read", "rows", "top", "slot"].map(|name| format!("shapes::{name}"));
    let results = probes.each_ref().map(|name| call(&base, name, &[]));
    assert_eq!(results, [json!(1132), json!(34), json!(200), json!(1)]);
    // 夹具确实含有按下标取名的定义，否则此测试不检查任何东西。
    let all = names(&base);
    for part in ["$impl.", "$extend.", "$default."] {
        assert!(
            all.iter().any(|name| name.contains(part)),
            "{part}: {all:?}"
        );
    }
    let helper = "fn helper<T: Score>(row:T)->i32 { let f = fn(x:i32) { x + 1 }; f(row.score()) - 1 + tally<Row> }";
    for text in insertions(SHAPES, helper) {
        let next = apply(&base, &source(&text));
        retained(&base, &next);
        for (name, expected) in probes.iter().zip(&results) {
            assert_eq!(&call(&next, name, &[]), expected, "{name}\n{text}");
        }
        let used = text.replace("{ tally<Row> += 1; tally<Row> }", "{ helper(Row{n:5}) }");
        let next = apply(&next, &source(&used));
        assert_eq!(call(&next, "shapes::slot", &[]), 15);
    }
}

#[test]
fn a_new_function_on_the_line_of_an_older_one_does_not_mix_their_bounds() {
    let old = "module m : sim
interface Score { fn score(self)->i32 }
interface Name { fn name(self)->i32 }
struct Row { n:i32 }
struct Tag { n:i32 }
impl Score for Row { fn score(self)->i32 { self.n } }
impl Name for Tag { fn name(self)->i32 { self.n * 2 } }
fn first<T: Score>(row:T)->i32 { row.score() }
fn read()->i32 { first(Row{n:3}) }
";
    let base = reopened(&Release::compile_project(&[file("m", old, false)]).unwrap());
    // 插入的函数占用 first 原来的行列，约束的接口不同。
    let text = old.replace(
        "fn first",
        "fn other<T: Name>(tag:T)->i32 { tag.name() }\nfn first",
    ) + "fn use_other()->i32 { other(Tag{n:4}) }\n";
    let next = apply(&base, &[file("m", &text, false)]);
    retained(&base, &next);
    assert_eq!(call(&next, "m::read", &[]), 3);
    assert_eq!(call(&next, "m::use_other", &[]), 8);
    let generics =
        |r: &Release, name: &str| r.inspect(name).unwrap()["definition"]["generics"].clone();
    assert_eq!(generics(&base, "m::first"), generics(&next, "m::first"));
    assert!(generics(&next, "m::other").to_string().contains("Name"));
    assert!(!generics(&next, "m::other").to_string().contains("Score"));
}

#[test]
fn numbered_selectors_follow_their_nodes_when_lines_move() {
    let host = "module host : sim
registry Stock:i32
define Stock.item = cost()
fn cost()->i32 { 2 }
fn step(n:i32)->i32 { n }
fn read()->i32 { 0 + step(1) + step(2) }
fn stock()->i32 { var n=0; for (_,item) in Stock { n+=item }; n }
";
    let first = Release::compile_project(&[file("host", host, false)]).unwrap();
    // 一处按语法节点号选中调用，一处选中登记展开后才有的节点。
    let late = first.inspect("host::step").unwrap()["uses"][1]["key"].clone();
    let entry = first.inspect("host::Stock").unwrap()["registrations"][0]["valueOwner"].clone();
    let root =
        first.inspect(entry.as_str().unwrap()).unwrap()["definition"]["body"]["root"].clone();
    let base = first
        .edit(&json!([
            {"patch":"tax::late","target":"host::read","key":late,"op":"add","value":30},
            {"patch":"tax::stock","target":entry,"key":root,"op":"add","value":40}
        ]))
        .unwrap();
    // 第三处由草稿写成行列号。
    let at = |text: &str| {
        let line = text.lines().position(|l| l.starts_with("fn read")).unwrap();
        let column = text.lines().nth(line).unwrap().find("step(1)").unwrap();
        format!("@{}:{}", line + 1, column + 1)
    };
    let mut files = reopened(&base).project_files().unwrap();
    let spot = |at: &str| {
        format!("module spot : sim\npatch early on host.read at {at} {{ map(v) {{ v + 500 }} }}\n")
    };
    files.push(file("spot", &spot(&at(host)), true));
    let base = apply(&base, &files);
    let results = |r: &Release| ["read", "stock"].map(|n| call(r, &format!("host::{n}"), &[]));
    assert_eq!(results(&base), [json!(533), json!(42)]);
    for text in insertions(host, "fn helper()->i32 { step(9) }") {
        let mut draft = files.clone();
        draft[0].text = text.clone();
        let next = reopened(&derive(&base, &draft, json!([])).unwrap());
        for name in [
            "host::read",
            "host::cost",
            "spot::early",
            "tax::late",
            "tax::stock",
        ] {
            assert_eq!(origin(&base, name), origin(&next, name), "{name}");
        }
        assert_eq!(base.impact(&next)["reintroduced"], json!([]));
        assert_eq!(results(&next), [json!(533), json!(42)], "{text}");
        // 坐标写回到移动后的行，再按文件读取仍命中同一次调用。
        let written = next.project_files().unwrap();
        let moved = written.iter().find(|f| f.path == "spot.fox").unwrap();
        assert_eq!(moved.text, spot(&at(&text)));
        let mut later = written.clone();
        later[0].text = text.replace("step(9)", "step(8) + cost()");
        let later = reopened(&derive(&next, &later, json!([])).unwrap());
        assert_eq!(results(&later), [json!(533), json!(42)]);
        assert_eq!(call(&later, "host::helper", &[]), 10);
    }
}

#[test]
fn a_new_selector_and_a_new_function_are_resolved_in_the_same_draft() {
    let host =
        "module host : sim\nfn step(n:i32)->i32 { n }\nfn read()->i32 { 0 + step(1) + step(2) }\n";
    let base = Release::compile_project(&[file("host", host, false)]).unwrap();
    let text = host.replace("fn read", "fn helper()->i32 { step(9) }\nfn read");
    let line = text.lines().nth(3).unwrap();
    for (nth, amount) in [(0, 200), (1, 300)] {
        let column = line.find(&format!("step({})", nth + 1)).unwrap() + 1;
        let draft = [
            file("host", &text, false),
            file(
                "spot",
                &format!(
                    "module spot : sim\npatch pick on host.read at @4:{column} {{ map(v) {{ v + {amount} }} }}\n"
                ),
                true,
            ),
        ];
        let next = apply(&base, &draft);
        retained(&base, &next);
        assert_eq!(call(&next, "host::read", &[]), 3 + amount);
        let key = next.inspect("spot::pick").unwrap()["editableTarget"]["key"].clone();
        let uses = &base.inspect("host::step").unwrap()["uses"];
        assert_eq!(key, uses[nth]["key"]);
    }
}

#[test]
fn an_explicit_removal_or_a_rewritten_function_creates_a_new_identity() {
    let files = layered();
    let base = Release::compile_project(&files).unwrap();
    let mut draft = files.clone();
    draft[1].text = format!("{RULE}\n{HELPER}\n");
    // 显式撤下后重交，文件中同时有新函数也不能当作原来的模块。
    let error = derive(&base, &draft, json!([{"remove":"rule"}]))
        .err()
        .unwrap();
    assert!(error.contains("rule"), "{error}");
    let key = base.inspect(PREMIUM).unwrap()["editableTarget"]["key"].clone();
    let retarget = json!({"retarget":PREMIUM,"target":"rule::double","key":key});
    let again = derive(&base, &draft, json!([{"remove":"rule"}, retarget])).unwrap();
    let again = reopened(&again);
    assert_ne!(
        origin(&again, "rule::weight"),
        origin(&base, "rule::weight")
    );
    assert!(
        origin(&again, "rule::extra_helper")
            .get("addition")
            .is_none()
    );
    assert_eq!(
        again.inspect(PREMIUM).unwrap()["explicitlyRetargeted"],
        true
    );

    // 有活动状态的模块同样如此。
    let alone = Release::compile_project(&service()).unwrap();
    let with_helper = [file("service", &format!("{SERVICE}\n{HELPER}\n"), false)];
    let added = apply(&alone, &with_helper);
    let mut live = added.instantiate().unwrap();
    live.invoke(RECEIVE, &[json!("one")]).unwrap();
    let reissued = derive(&added, &with_helper, json!([{"remove":"service"}])).unwrap();
    let blocked = |result: Result<_, Error>| {
        let error = result.map(|_| ()).unwrap_err().to_string();
        assert!(
            error.contains("service::connection") && error.contains("同名异源"),
            "{error}"
        );
    };
    blocked(live.prepare_project(&added, &reissued, Default::default()));
    // 只删除函数时状态照常沿用。再写回同名函数时得到另一份来源。
    let deleted = apply(&added, &service());
    let restored = apply(&deleted, &with_helper);
    assert_ne!(
        origin(&restored, "service::extra_helper"),
        origin(&added, "service::extra_helper")
    );
    assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), 2);
    for (from, to, total) in [(&added, &deleted, 3), (&deleted, &restored, 4)] {
        let plan = live.prepare_project(from, to, Default::default()).unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), total);
    }
}

#[test]
fn incompatible_changes_are_not_hidden_by_an_added_function() {
    let base = Release::compile_project(&service()).unwrap();
    let mut live = base.instantiate().unwrap();
    live.invoke(RECEIVE, &[json!("one")]).unwrap();
    let receive = &SERVICE[SERVICE.find("fn receive").unwrap()..];
    let swapped = SERVICE
        .replace(receive, "")
        .replace("fn decode", &format!("{}\nfn decode", receive.trim_end()));
    for (what, text) in [
        // 新增、撤下字段和调换字段次序不重新引入模块，见 project_fields。
        (
            "字段类型",
            SERVICE.replace("accepted: i32", "accepted: i64"),
        ),
        (
            "改种类",
            SERVICE.replace(
                "fn decode(message: Text) -> i32 {\n    match message { \"one\" => 1, _ => 0 }\n}",
                "extern fn decode(message: Text) -> i32",
            ),
        ),
        ("换序", swapped),
        (
            "引入",
            SERVICE.replace(
                "module service : sim",
                "module service : sim\nuse std.math.*",
            ),
        ),
        (
            "状态",
            SERVICE.replace("fn decode", "var extra: i32 = 0\nfn decode"),
        ),
        (
            "外部方法",
            SERVICE.replace(
                "fn decode",
                "extern fn Connection.size(self: Connection) -> i32\nfn decode",
            ),
        ),
    ] {
        assert_ne!(text, SERVICE, "{what}");
        let draft = [file("service", &format!("{text}\n{HELPER}\n"), false)];
        let next = reopened(&derive(&base, &draft, json!([])).unwrap());
        assert_ne!(origin(&next, RECEIVE), origin(&base, RECEIVE), "{what}");
        let error = live
            .prepare_project(&base, &next, Default::default())
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(error.contains("同名异源"), "{what}: {error}");
    }
    // 签名可以单独修订，与新函数写在同一份草稿里也一样，其余声明和状态都保留。
    let text = SERVICE.replace("decode(message: Text)", "decode(message: Text, n: i32 = 0)");
    let next = apply(
        &base,
        &[file("service", &format!("{text}\n{HELPER}\n"), false)],
    );
    retained(&base, &next);
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), 2);
    let twice = [file(
        "service",
        &format!("{SERVICE}\n{HELPER}\n{HELPER}\n"),
        false,
    )];
    assert!(derive(&base, &twice, json!([])).is_err());
}

#[test]
fn default_arguments_of_an_added_function_can_be_read_and_revised() {
    let base = Release::compile_project(&service()).unwrap();
    let text = format!(
        "{SERVICE}fn add(n: i32, by: i32 = 2) -> i32 {{ n + by }}\nfn read() -> i32 {{ add(1) }}\n"
    );
    let next = apply(&base, &[file("service", &text, false)]);
    let argument =
        |r: &Release| r.inspect("service::add").unwrap()["defaultArguments"]["by"].clone();
    let first = argument(&next);
    assert_eq!(first["introducedBody"], first["editableBody"]);
    let later = apply(
        &next,
        &[file("service", &text.replace("= 2", "= 7"), false)],
    );
    retained(&next, &later);
    assert_eq!(call(&later, "service::read", &[]), 8);
    assert_eq!(argument(&later)["introducedBody"], first["introducedBody"]);
    assert_ne!(argument(&later)["editableBody"], first["editableBody"]);
}

#[test]
fn a_new_function_cannot_capture_an_existing_reference() {
    let files = [
        file("a", "module a : sim\nfn other()->i32 { 1 }", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }", false),
        file(
            "reader",
            "module reader : sim\nuse a.*\nuse b.*\nfn bill()->i32 { rate() }",
            false,
        ),
    ];
    let base = Release::compile_project(&files).unwrap();
    for (at, provider) in [(0, "a::rate"), (2, "reader::rate")] {
        let mut draft = files.clone();
        draft[at].text.push_str("\nfn rate()->i32 { 9 }\n");
        assert_eq!(
            call(
                &Release::compile_project(&draft).unwrap(),
                "reader::bill",
                &[]
            ),
            9
        );
        let error = derive(&base, &draft, json!([])).err().unwrap();
        assert!(
            error.contains("b::rate") && error.contains(provider),
            "{error}"
        );
        draft[2].text = draft[2].text.replace("{ rate() }", "{ b.rate() }");
        let next = apply(&base, &draft);
        retained(&base, &next);
        assert_eq!(call(&next, "reader::bill", &[]), 2);
    }
}

#[test]
fn a_patch_on_an_added_function_is_bound_to_that_addition() {
    let base = Release::compile_project(&layered()).unwrap();
    let branch = |value: i32| {
        let mut files = layered();
        files[1].text = format!("{RULE}\nfn extra_helper() -> i32 {{ {value} }}\n");
        let next = apply(&base, &files);
        files.push(file(
            "outer",
            "module outer : sim\npatch more on rule.extra_helper { map(v) { v + 10 } }\n\
             fn read() -> i32 { rule.extra_helper() }",
            true,
        ));
        (apply(&next, &files), files)
    };
    let (first, mut files) = branch(5);
    let (second, _) = branch(6);
    assert_eq!(call(&first, "outer::read", &[]), 15);
    assert_eq!(call(&second, "outer::read", &[]), 16);
    assert_ne!(
        origin(&first, "outer::more"),
        origin(&second, "outer::more")
    );
    // 脱离工程后没有修订路径可区分，只调用新函数的模块也要记住是哪一次追加。
    let caller = json!([{"path":"quote.fox",
        "add":"module quote : sim\nfn read() -> i32 { rule.extra_helper() }"}]);
    let quotes = [&first, &second].map(|release| {
        let next = release.without_project().edit(&caller).unwrap();
        origin(
            &Release::decode(&next.encode().unwrap()).unwrap(),
            "quote::read",
        )
    });
    assert_ne!(quotes[0], quotes[1]);
    // 目标是追加的函数时，仍可明确改选到别处，重开后沿用原来的来源。
    files[1].text.push_str("fn spare() -> i32 { 1 }\n");
    let wider = apply(&first, &files);
    let moved = wider
        .edit(&json!([{"retarget":"outer::more","target":"rule::spare","key":"$entry"}]))
        .unwrap();
    let moved = reopened(&moved);
    assert_eq!(call(&moved, "outer::read", &[]), 5);
    assert_eq!(call(&moved, "rule::spare", &[]), 11);
    assert_eq!(origin(&moved, "outer::more"), origin(&first, "outer::more"));
    assert_eq!(
        moved.inspect("outer::more").unwrap()["introducedTargetOrigin"],
        origin(&first, "rule::extra_helper")
    );
}

#[test]
fn moving_and_reordering_files_together_with_a_new_function_keeps_every_source() {
    let mut files = layered();
    files.push(file(
        "extra",
        "module extra : sim\nfn unit() -> i32 { 1 }",
        true,
    ));
    let base = reopened(&Release::compile_project(&files).unwrap());
    let mut draft = files.clone();
    draft[1].path = "pricing/规则.fox".into();
    draft[1].text = format!("{HELPER}\n{RULE}").replacen(
        &format!("{HELPER}\nmodule rule : sim"),
        &format!("// 规则\nmodule rule : sim\n{HELPER}"),
        1,
    );
    draft.swap(1, 3);
    let moves = [("rule.fox".to_owned(), "pricing/规则.fox".to_owned())];
    let next = base
        .with_project_files(&draft, &moves.into(), &json!([]))
        .unwrap();
    let next = reopened(&next);
    assert_eq!(next.project_files().unwrap(), draft);
    retained(&base, &next);
    assert_eq!(call(&next, RECEIVE, &[json!("two")]), 5);
    assert_eq!(call(&next, "rule::extra_helper", &[]), 5);
}

#[test]
fn mutually_recursive_modules_keep_their_shared_introduction() {
    let mut files = vec![
        file(
            "meter",
            "module meter : sim\nvar used:i32 = 0\nfn value(n:i32)->i32 { used += 1; if n == 0 { 1 } else { scale.total(n-1) } }\n",
            false,
        ),
        file(
            "scale",
            "module scale : sim\nfn total(n:i32)->i32 { if n == 0 { 2 } else { meter.value(n-1) } }\n",
            false,
        ),
    ];
    let base = Release::compile_project(&files).unwrap();
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke("meter::value", &[json!(1)]).unwrap(), 2);
    files[1].text = files[1]
        .text
        .replace(
            "fn total",
            "fn floor()->i32 { meter.value(0) + 7 }\nfn total",
        )
        .replace("{ 2 }", "{ floor() }");
    let next = apply(&base, &files);
    retained(&base, &next);
    // 两个模块随后分别改动，仍属于最初的同一组。
    files[0].text.push_str("fn count()->i32 { used }\n");
    let last = apply(&next, &files);
    retained(&next, &last);
    for (from, to) in [(&base, &next), (&next, &last)] {
        let plan = live.prepare_project(from, to, Default::default()).unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke("meter::value", &[json!(1)]).unwrap(), 8);
    }
    assert_eq!(live.invoke("meter::count", &[]).unwrap(), 5);
}

#[test]
fn a_split_call_beside_a_new_function_still_needs_an_explicit_choice() {
    let files = layered();
    let base = Release::compile_project(&files).unwrap();
    let mut draft = files.clone();
    draft[1].text = RULE
        .replace(
            "{ weight(1) } else",
            r#"{ #two weight(1) } else if message == "four" { #four weight(2) } else"#,
        )
        .replace("patch double", &format!("{HELPER}\n\npatch double"));
    let report: Value =
        serde_json::from_str(&derive(&base, &draft, json!([])).err().unwrap()).unwrap();
    let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
    for (key, two, four) in [("two", 5, 4), ("four", 2, 7)] {
        let choice = json!([{"retarget":PREMIUM,"target":"rule::double","key":key}]);
        let next = reopened(&derive(&base, &draft, choice).unwrap());
        let candidate = candidates.iter().find(|c| c["key"] == key).unwrap();
        assert_eq!(candidate["valid"], true);
        assert_eq!(candidate["version"], next.version());
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), two);
        assert_eq!(call(&next, RECEIVE, &[json!("four")]), four);
        assert_eq!(base.impact(&next)["reintroduced"], json!([]));
        assert_eq!(call(&next, "rule::extra_helper", &[]), 5);
    }
}

#[test]
fn a_waiting_task_is_treated_like_in_an_update_of_one_body() {
    let text = "module jobs : sim
var total:i32 = 0
fn unit()->i32 { 1 }
task work() { total += 2; yield; total += unit() * 10 }
fn read()->i32 { total }
";
    let base = Release::compile_project(&[file("jobs", text, false)]).unwrap();
    let body = text.replace("{ 1 }", "{ 3 }");
    let added = text
        .replace(
            "fn unit()->i32 { 1 }",
            "fn scale()->i32 { 3 }\nfn unit()->i32 { scale() }",
        )
        .replace("fn read", "task later() { yield; total += 100 }\nfn read");
    let observe = |text: &str| {
        let next = apply(&base, &[file("jobs", text, false)]);
        retained(&base, &next);
        let mut live = base.instantiate().unwrap();
        let mut seen = vec![json!(live.work("jobs::work", &[]).unwrap())];
        seen.push(live.invoke("jobs::read", &[]).unwrap());
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        for _ in 0..3 {
            seen.push(json!(live.adopt(&plan).map_err(|e| e.to_string()).is_ok()));
            live.drain_once().unwrap();
            seen.push(live.invoke("jobs::read", &[]).unwrap());
        }
        assert_eq!(live.current_release().unwrap().version(), next.version());
        live.work("jobs::work", &[]).unwrap();
        live.drain_once().unwrap();
        seen.push(live.invoke("jobs::read", &[]).unwrap());
        seen
    };
    let seen = observe(&body);
    assert_eq!(seen[1], 2);
    assert_eq!(observe(&added), seen);
    // 旧任务完成得 12。采用后重新运行一次，使用新函数再加 2 + 30。
    assert_eq!(seen.last().unwrap(), &json!(44));
}

#[test]
fn changed_addition_records_are_rejected_when_reopened() {
    let base = Release::compile_project(&layered()).unwrap();
    let mut files = layered();
    files[1].text = format!("{RULE}\n{HELPER}\n");
    let next = apply(&base, &files);
    type Tamper = fn(&mut Value);
    let changes: [(&str, Tamper); 8] = [
        ("缺少记录", |all| *all = json!([])),
        ("批次无效", |all| all[0]["batch"] = json!("0")),
        ("多出目标", |all| {
            all[0]["owner"] = json!("rule::weight")
        }),
        ("改名", |all| {
            all[0]["decl"]["kind"]["Routine"]["name"] = json!(["weight"])
        }),
        ("外部声明", |all| {
            all[0]["decl"]["external"] = json!(true)
        }),
        ("节点倒退", |all| all[0]["nodes"] = json!(1)),
        ("重复记录", |all| {
            let entry = all[0].clone();
            all.as_array_mut().unwrap().push(entry);
        }),
        ("多余实参", |all| {
            let ty = json!({"Array":{"Named":{"id":900,"pos":{"line":1,"col":1},"path":["i32"],"args":[]}}});
            all[0]["state_args"] = json!([[901, ty]]);
        }),
    ];
    let full: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    let source: Value = serde_json::from_str(&next.encode_project().unwrap()).unwrap();
    for (what, tamper) in changes {
        for (archive, project) in [(&full, false), (&source, true)] {
            let mut archive = archive.clone();
            let entries = &mut archive["introductions"]["rule"]["additions"];
            assert_eq!(entries.as_array().unwrap().len(), 1);
            tamper(entries);
            let text = archive.to_string();
            let result = if project {
                Release::decode_project(&text)
            } else {
                archive.as_object_mut().unwrap().remove("project");
                Release::decode(&archive.to_string())
            };
            assert!(result.is_err(), "{what}");
        }
    }
}

fn merged(base: &Release, current: &Release, draft: &[SourceFile]) -> Result<Release, String> {
    let files = current.merge_project(base, draft)?;
    let next = derive(current, &files, json!([]))?;
    assert_eq!(next.project_files().unwrap(), files);
    Ok(reopened(&next))
}

#[test]
fn an_upstream_function_and_a_body_edit_are_both_kept() {
    let files = layered();
    let base = reopened(&Release::compile_project(&files).unwrap());
    for text in insertions(RULE, HELPER) {
        let mut upstream = files.clone();
        upstream[1].text = text;
        let mut mine = files.clone();
        mine[1].text = RULE.replace("value * 2", "value * 6");
        mine[2].text = CORRECTION.replace("+ 3", "+ 4");
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let current = apply(&base, left);
            let next = merged(&base, &current, right).unwrap();
            retained(&base, &next);
            retained(&current, &next);
            assert_eq!(call(&next, RECEIVE, &[json!("two")]), 10);
            assert_eq!(call(&next, "rule::extra_helper", &[]), 5);
            assert_eq!(
                next.inspect(PREMIUM).unwrap()["explicitlyRetargeted"],
                false
            );
        }
    }
}

#[test]
fn both_sides_can_add_functions_and_use_their_own() {
    let files = service();
    let base = reopened(&Release::compile_project(&files).unwrap());
    let edited = |name: &str, value: i32, before: &str, from: &str, to: &str| {
        let function = format!("fn {name}() -> i32 {{ {value} }}\n\n{before}");
        vec![file(
            "service",
            &SERVICE.replace(before, &function).replace(from, to),
            false,
        )]
    };
    let upstream = edited("first", 4, "fn decode", "_ => 0", "_ => first()");
    let mine = edited(
        "second",
        20,
        "fn receive",
        "accepted += 1",
        "accepted += second()",
    );
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let current = apply(&base, left);
        let next = merged(&base, &current, right).unwrap();
        retained(&base, &next);
        assert_eq!(call(&next, RECEIVE, &[json!("other")]), 4);
        assert_eq!(call(&next, "service::second", &[]), 20);
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("one")]).unwrap(), 1);
        for (from, to) in [(&base, &current), (&current, &next)] {
            let plan = live.prepare_project(from, to, Default::default()).unwrap();
            live.adopt(&plan).unwrap();
        }
        assert_eq!(live.invoke(RECEIVE, &[json!("other")]).unwrap(), 5);
        // 合并后的工程还能作为下一轮的共同基础。
        let mut again = next.project_files().unwrap();
        again[0].text = again[0].text.replace("{ 20 }", "{ 21 }");
        let mut other = next.project_files().unwrap();
        other[0]
            .text
            .push_str("fn third() -> i32 { first() + 1 }\n");
        let after = merged(&next, &apply(&next, &other), &again).unwrap();
        assert_eq!(call(&after, "service::second", &[]), 21);
        assert_eq!(call(&after, "service::third", &[]), 5);
    }
}

#[test]
fn a_merge_does_not_let_an_upstream_function_take_over_a_draft_reference() {
    let files = [
        file("a", "module a : sim\nfn other()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
        file(
            "bill",
            "module bill : sim\nuse a.*\nuse b.*\nfn total()->i32 { 9 }\n",
            false,
        ),
    ];
    let base = Release::compile_project(&files).unwrap();
    // 两侧都改变了 bill 的声明数目，草稿的引用写在新函数里。
    let mut upstream = files.to_vec();
    upstream[0].text.push_str("fn rate()->i32 { 1 }\n");
    upstream[2].text = upstream[2]
        .text
        .replace("fn total", "fn spare()->i32 { other() }\nfn total");
    let mut draft = files.to_vec();
    draft[2].text.push_str("fn mine()->i32 { rate() }\n");
    for (left, right) in [(&upstream, &draft), (&draft, &upstream)] {
        let current = apply(&base, left);
        let error = merged(&base, &current, right).err().unwrap();
        assert!(
            error.contains("a::rate") && error.contains("b::rate"),
            "{error}"
        );
    }
    draft[2].text = draft[2].text.replace("{ rate() }", "{ b.rate() }");
    let next = merged(&base, &apply(&base, &upstream), &draft).unwrap();
    assert_eq!(call(&next, "bill::mine", &[]), 2);
    assert_eq!(call(&next, "bill::spare", &[]), 1);
}

#[test]
fn functions_with_the_same_name_from_two_branches_are_not_interchangeable() {
    let files = layered();
    let base = Release::compile_project(&files).unwrap();
    let with = |body: &str, comment: &str| {
        let mut files = files.clone();
        files[1].text = format!("{RULE}\nfn extra_helper() -> i32 {{ {body} }}\n");
        files[0].text = format!("{SERVICE}{comment}");
        files
    };
    // 同时新增，内容不同或相同都需要确认。
    let mut changed = with("5", "");
    changed[2].text = CORRECTION.replace("+ 3", "+ 4");
    for (left, right) in [("5", "6"), ("5", "5")] {
        let current = apply(&base, &with(left, ""));
        let mut draft = changed.clone();
        draft[1].text = with(right, "")[1].text.clone();
        assert!(merged(&base, &current, &draft).is_err(), "{left} {right}");
    }

    // 两份工程现在的原文相同，函数却来自不同的提交。
    let first = apply(&base, &with("5", ""));
    let fork = apply(&apply(&base, &with("6", "")), &with("5", ""));
    assert_eq!(
        first.project_files().unwrap(),
        fork.project_files().unwrap()
    );
    let helper = "rule::extra_helper";
    assert_ne!(origin(&first, helper), origin(&fork, helper));
    assert_eq!(
        origin(&first, "rule::weight"),
        origin(&fork, "rule::weight")
    );
    for (base, current) in [(&first, &fork), (&fork, &first)] {
        let mut edited = with("5", "");
        edited[1].text = edited[1].text.replace("{ 5 }", "{ 7 }");
        let error = current.merge_project(base, &edited).unwrap_err();
        assert!(error.contains(helper) && error.contains("来源"), "{error}");
        let mut called = with("5", "");
        called[1].text = called[1]
            .text
            .replace("value * 2", "value * extra_helper()");
        let error = current.merge_project(base, &called).unwrap_err();
        assert!(
            error.contains(helper) && error.contains("rule::weight") && error.contains("绑定"),
            "{error}"
        );
        let mut inner = with("5", "");
        inner.push(file(
            "extra",
            "module extra : sim\nfn read() -> i32 { let f = fn(x: i32) { x + rule.extra_helper() }; f(1) }",
            true,
        ));
        let error = current.merge_project(base, &inner).unwrap_err();
        assert!(
            error.contains("extra.fox") && error.contains(helper),
            "{error}"
        );
        let mut independent = with("5", "");
        independent[1].text = independent[1].text.replace("value * 2", "value * 6");
        let next = merged(base, current, &independent).unwrap();
        assert_eq!(origin(&next, helper), origin(current, helper));
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 9);
    }
}

#[test]
fn the_reported_difference_only_lists_the_edited_file() {
    let files = layered();
    let base = Release::compile_project(&files).unwrap();
    let mut draft = files.clone();
    draft[1].text = format!("{RULE}\n{HELPER}\n");
    let next = apply(&base, &draft);
    let diff = project_file_diff(
        &base.project_files().unwrap(),
        &next.project_files().unwrap(),
    );
    assert_eq!(diff.as_array().unwrap().len(), 1);
    assert_eq!(diff[0]["path"], "rule.fox");
    let revisions = base.changed_revisions(&next).unwrap();
    assert_eq!(revisions.keys().collect::<Vec<_>>(), ["rule::extra_helper"]);
}

#[test]
fn projects_saved_before_methods_could_be_added_keep_their_revisions() {
    // 修订号由只支持追加普通函数时的代码算出。匿名函数的来源写在工程索引里，算法一变，
    // 那时保存的工程就打不开了。
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn read()->i32 { 0 }\nfn late(n:i32=3)->i32 { n }\n";
    let file = |name: &str, text: &str, is_mod| SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    };
    let mut files = vec![file("m", text, false)];
    let mut release = Release::compile_project(&files).unwrap();
    let mut save = |files: &[SourceFile]| {
        release = release
            .with_project_files(files, &Default::default(), &json!([]))
            .unwrap();
        let opened = Release::decode_project(&release.encode_project().unwrap()).unwrap();
        assert_eq!(opened.encode().unwrap(), release.encode().unwrap());
        release.project_revision().unwrap().to_owned()
    };
    files[0].text += "fn helper(x:i32)->i32 { x+1 }\n";
    save(&files);
    files[0].text = files[0]
        .text
        .replace("{ 0 }", "{ let f=fn(x:i32){ helper(x) }; f(1) }");
    assert_eq!(
        save(&files),
        "a4fcf5bba176fbd1cc6967696c9e2dc3f0029f947a9912d2f543fa713526b1b4"
    );
    files[0].text += "fn more()->i32 { let g=fn(){ helper(2)+helper(3) }; g() }\n";
    assert_eq!(
        save(&files),
        "58713881037b576fa94bf93c5c848103522c4d13b4f14dfba45760c3eb04030f"
    );
    let user = "module user : sim\nuse m.*\nfn go()->i32 { let f=fn(){ helper(5) }; f() }\npatch up on m.helper { map(v) { v+1 } }\n";
    files.push(file("user", user, true));
    assert_eq!(
        save(&files),
        "ac5766f85b4338b725556c95f7cc402c8f6dc6bfe2d9b61971695b354bba5d49"
    );
}
