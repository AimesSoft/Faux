//! 在已有模块里给类型新写方法，不改变原有声明的引入身份、绑定和活动状态。
//! 方法参与按类型的查找，旧调用因此改选目标时必须报告，不能静默接管。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};
use std::{ops::Range, sync::atomic::Ordering::Relaxed};

const SERVICE: &str = include_str!("../../examples/evolving/service.fox");
const RULE: &str = include_str!("../../examples/evolving/rule.fox");
const CORRECTION: &str = include_str!("../../examples/evolving/correction.fox");
const METHOD: &str =
    "fn Connection.average(self: Connection) -> i32 { self.total * 10 / self.accepted }";
const RECEIVE: &str = "service::receive";
const PREMIUM: &str = "correction::premium";

fn file(name: &str, text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    }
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
        assert_eq!(fresh.encode().unwrap(), archive);
        let files = fresh.project_files().unwrap();
        assert_eq!(files, release.project_files().unwrap());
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
    release.inspect(name).unwrap()["origin"].clone()
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

fn names(release: &Release) -> Vec<String> {
    let all = release.inspect("").unwrap();
    ["definitions", "packages", "members"]
        .iter()
        .flat_map(|field| all[field].as_array().unwrap().clone())
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
}

/// 字段与新方法同名时，字段改用 #member 地址，原来的地址指方法。
fn moved(base: &Release, next: &Release, name: &str) -> String {
    let listed = |release: &Release, kind: &str| {
        let all = release.inspect("").unwrap();
        all[kind]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == name)
    };
    if listed(base, "members") && listed(next, "definitions") {
        let (owner, member) = name.rsplit_once('.').unwrap();
        return format!("{owner}.#member.{member}");
    }
    name.to_owned()
}

/// 基础版的每个定义都仍在，来源和引用位置逐项不变。
fn retained(base: &Release, next: &Release) {
    for name in names(base) {
        let old = base.inspect(&name).unwrap();
        let new = next.inspect(&moved(base, next, &name)).unwrap();
        assert_eq!(old["origin"], new["origin"], "{name}");
        for field in ["editableTarget", "introducedTarget", "editableTargetOrigin"] {
            assert_eq!(old[field], new[field], "{name} {field}");
        }
    }
    unchanged(base, next);
}

fn unchanged(base: &Release, next: &Release) {
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    assert_eq!(impact["removed"], json!([]), "{impact}");
    assert_eq!(
        impact["members"],
        json!({"added":[],"removed":[],"changed":[]})
    );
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

fn source<'a>(release: &Release, files: &'a [SourceFile], name: &str) -> &'a str {
    let info = release.inspect(name).unwrap();
    let range: Range<usize> =
        serde_json::from_value(info["projectSource"]["range"].clone()).unwrap();
    let path = info["projectSource"]["path"].as_str().unwrap();
    &files.iter().find(|f| f.path == path).unwrap().text[range]
}

#[test]
fn a_method_at_any_position_keeps_the_running_state() {
    let base = compile(&layered());
    let probe = "fn average() -> i32 { connection.average() }";
    for text in insertions(SERVICE, METHOD) {
        let mut files = layered();
        files[0].text = format!("{text}{probe}\n");
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
        let next = apply(&base, &files);
        retained(&base, &next);
        let name = "service::Connection.average";
        assert_eq!(
            base.impact(&next)["added"],
            json!([name, "service::average"])
        );
        assert_eq!(source(&next, &files, name), METHOD);
        assert!(origin(&next, name)["addition"].is_string());
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 10);
        assert_eq!(live.invoke("service::average", &[]).unwrap(), 50);
        assert_eq!(
            next.inspect(PREMIUM).unwrap()["explicitlyRetargeted"],
            false
        );
    }
}

#[test]
fn a_method_added_to_a_patched_module_can_be_revised_and_selected_later() {
    let mut files = layered();
    let first = compile(&files);
    let mut live = first.instantiate().unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    let mut adopt = |base: &Release, next: &Release, message: &str, total: i32| {
        // 重写方法体会换掉其中的匿名函数，其余定义都保留。
        for name in names(base).iter().filter(|name| !name.contains("#derived")) {
            assert_eq!(origin(base, name), origin(next, name), "{name}");
        }
        assert_eq!(base.impact(next)["reintroduced"], json!([]));
        let plan = live
            .prepare_project(base, next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!(message)]).unwrap(), total);
    };
    // 别的模块给 service 的类型和内建类型各加一个方法，同一次保存里改用它们。
    files[1].text = RULE
        .replace(
            "fn weight",
            "fn i32.scaled(self: i32, by: i32 = 5) -> i32 { let f = fn(x: i32) { x * by }; f(self) }\nfn weight",
        )
        .replace("value * 2", "value.scaled()")
        + "fn service.Connection.rate(self: service.Connection) -> i32 { self.total }\n\
           fn service.Connection.empty() -> service.Connection { service.Connection { accepted: 0, total: 7 } }\n";
    let second = apply(&first, &files);
    adopt(&first, &second, "two", 13);
    let scaled = "rule::i32.scaled";
    let rate = "rule::service.Connection.rate";
    for name in [scaled, rate, "rule::service.Connection.empty"] {
        assert_eq!(origin(&second, name)["module"], "rule");
    }
    assert_eq!(call(&second, scaled, &[json!(3), json!(5)]), 15);
    let defaults = &second.inspect(scaled).unwrap()["defaultArguments"];
    assert_eq!(
        defaults["by"]["introducedBody"],
        defaults["by"]["editableBody"]
    );
    // 默认参数、匿名函数和方法体都能在重开后继续改，引入时的身份不变。
    files[1].text = files[1]
        .text
        .replace("= 5)", "= 6)")
        .replace("x * by", "x * by + 1");
    let third = apply(&second, &files);
    adopt(&second, &third, "two", 23);
    let lambda = third.inspect(scaled).unwrap()["anonymous"][0].clone();
    // 已追加的方法在文件中挪动位置，不产生新的程序版本。
    let mut moved = files.clone();
    let method = "fn service.Connection.rate(self: service.Connection) -> i32 { self.total }\n";
    moved[1].text =
        files[1]
            .text
            .replace(method, "")
            .replacen("fn i32", &format!("{method}fn i32"), 1);
    let same = apply(&third, &moved);
    assert_eq!(same.version(), third.version());
    // 结构化修订和追加子句写回原文件，只改动选中的字节。
    let fourth = reopened(
        &same
            .edit(&json!([
                {"revise":lambda,"body":"{ x * by }"},
                {"revise":rate,"body":"{ self.total * 2 }"},
                {"patch":"rule::raised","target":rate,"op":"add","value":1}
            ]))
            .unwrap(),
    );
    adopt(&third, &same, "one", 24);
    adopt(&same, &fourth, "two", 33);
    let connection = json!({"accepted": 1, "total": 4});
    assert_eq!(call(&fourth, rate, &[connection.clone()]), 9);
    let written = fourth.project_files().unwrap();
    let expected = moved[1]
        .text
        .replace("x * by + 1", "x * by")
        .replace("{ self.total }", "{ self.total * 2 }");
    let suffix = written[1].text.strip_prefix(&expected).unwrap();
    assert!(
        suffix
            .trim()
            .starts_with("patch raised on rule.#method.service.Connection.rate"),
        "{suffix}"
    );
    // 追加子句之后还可以继续加方法，并由另一个文件里的补丁选中它们。
    let mut last = written.clone();
    last[1].text = written[1].text.replacen(
        "fn i32",
        "fn service.Connection.double(self: service.Connection) -> i32 { self.rate() + self.rate() }\nfn i32",
        1,
    );
    let fifth = apply(&fourth, &last);
    adopt(&fourth, &fifth, "one", 34);
    assert_eq!(
        call(
            &fifth,
            "rule::service.Connection.double",
            &[connection.clone()]
        ),
        18
    );
    last.push(file(
        "outer",
        "module outer : sim
patch all on rule.#method.service.Connection.rate { map(v) { v + 100 } }
patch short on service.Connection.empty { map(v) { v with { accepted: 3 } } }
patch one on service.Connection.double at call service.Connection.rate[1] { map(v) { v + 1000 } }
",
        true,
    ));
    let sixth = match derive(&fifth, &last, json!([])) {
        Ok(next) => reopened(&next),
        Err(why) => panic!("{why}"),
    };
    adopt(&fifth, &sixth, "one", 35);
    assert_eq!(
        call(&sixth, "rule::service.Connection.double", &[connection]),
        1218
    );
    assert_eq!(
        call(&sixth, "rule::service.Connection.empty", &[]),
        json!({"accepted": 3, "total": 7})
    );
}

const SHAPES: &str = "module shapes : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=({ let f = fn(x:i32) { x + 2 }; f(3) }) }
struct Rule { apply:sim fn(i32)->i32 }
enum Grade { Low, High(i32) }
var saved:Row=Row{}
impl Score for Row { fn score(self)->i32 { self.n + 10 } }
fn double(x:i32)->i32 { x * 2 }
fn scored(row:Row)->i32 { row.score() }
fn total<T: Score>(row:T)->i32 { row.score() }
fn applied(rule:Rule)->i32 { rule.apply(7) }
fn sample()->i32 { saved.n += 1; scored(saved) * 10000 + total(saved) * 100 + applied(Rule{apply:double}) }
";

/// 新方法写在末尾，旧文字逐字不变。
fn shapes(method: &str) -> Vec<SourceFile> {
    vec![file("shapes", &format!("{SHAPES}{method}\n"), false)]
}

#[test]
fn a_new_method_does_not_take_over_a_call_that_reached_an_interface_or_a_field() {
    let base = compile(&[file("shapes", SHAPES, false)]);
    assert_eq!(call(&base, "shapes::sample", &[]), 161614);
    for (method, old, new, at, text, expected) in [
        (
            "fn Row.score(self:Row)->i32 { 5 }",
            "shapes::Score.score",
            "shapes::Row.score",
            "fn scored，shapes.fox:9:27",
            "{ row.score() }",
            51614,
        ),
        (
            "private fn Row.score(self:Row)->i32 { 5 }",
            "shapes::Score.score",
            "shapes::Row.score",
            "fn scored，shapes.fox:9:27",
            "{ row.score() }",
            51614,
        ),
        (
            "fn Rule.apply(self:Rule,x:i32)->i32 { x }",
            "shapes::Rule.#member.apply",
            "shapes::Rule.apply",
            "fn applied，shapes.fox:11:30",
            "{ rule.apply(7) }",
            161607,
        ),
    ] {
        let files = shapes(method);
        // 整份重新编译确实会改选新方法，而且不报错。
        assert_eq!(
            call(
                &Release::compile_project(&files).unwrap(),
                "shapes::sample",
                &[]
            ),
            expected
        );
        let error = derive(&base, &files, json!([])).err().unwrap();
        for part in [old, new, at, "绑定"] {
            assert!(error.contains(part), "{part}: {error}");
        }
        // 作者在同一份草稿里重写这处调用，就是确认要用新方法。
        let mut files = files;
        let line = SHAPES.lines().find(|line| line.ends_with(text)).unwrap();
        let rewritten = line.replace("{ r", "{ 0 + r");
        files[0].text = files[0].text.replace(line, &rewritten);
        let next = apply(&base, &files);
        retained(&base, &next);
        assert_eq!(call(&next, "shapes::sample", &[]), expected);
    }
    // 名字不同，或接收者类型不同，都不影响这些调用。
    let next = apply(
        &base,
        &shapes(
            "fn Row.rank(self:Row)->i32 { self.score() }\nfn Grade.score(self:Grade)->i32 { 5 }\nfn i32.score(self:i32)->i32 { self }\nfn Grade.High(self:Grade)->i32 { 3 }",
        ),
    );
    retained(&base, &next);
    assert_eq!(call(&next, "shapes::sample", &[]), 161614);
}

#[test]
fn rejected_or_unrelated_declarations_keep_their_existing_rules() {
    let base = compile(&[file("shapes", SHAPES, false)]);
    for (method, why) in [
        (
            "fn Row.rank(self:Row)->i32 { 1 }\nfn Row.rank(self:Row)->i32 { 2 }",
            "`Row.rank` 声明了两次",
        ),
        (
            "fn Row.rank(self:Row)->i32 { 1 }\nfn shapes.Row.rank(self:Row)->i32 { 2 }",
            "`shapes.Row.rank` 声明了两次",
        ),
        (
            "fn Missing.rank(self:Row)->i32 { 1 }",
            "找不到类型 `Missing`",
        ),
    ] {
        let error = derive(&base, &shapes(method), json!([])).err().unwrap();
        assert!(
            error.contains(why) && error.contains("shapes.fox:1"),
            "{error}"
        );
    }
    // 任务和没有 self 的方法也可以单独加入，外部方法仍随模块重新引入。
    let next = apply(
        &base,
        &shapes(
            "task Row.wait(self:Row) { yield }\nfn Row.make()->i32 { 4 }\nprivate fn Grade.rank(self:Grade)->i32 { 1 }",
        ),
    );
    retained(&base, &next);
    let next = derive(&base, &shapes("extern fn Row.wait(self:Row)"), json!([])).unwrap();
    assert_ne!(origin(&next, "shapes::Row"), origin(&base, "shapes::Row"));
}

const LAYER: &str = "module layer : sim
use shapes.*
patch bigger on shapes.Row.n { map(v) { v + 100 } }
patch tuned on shapes.scored { map(v) { v + 1 } }
extend Row { margin:i32=({ let f = fn(x:i32) { x * 4 }; f(2) }) }
fn both()->i32 { Row{}.margin * 1000 + scored(Row{}) }
";

#[test]
fn a_method_named_like_a_field_moves_the_address_but_not_the_field() {
    let first = vec![file("shapes", SHAPES, false), file("layer", LAYER, true)];
    let base = compile(&first);
    assert_eq!(call(&base, "layer::both", &[]), 8116);
    // 另有一处匿名函数经过单独修订，一条追加子句直接选中字段。
    let field = "shapes::Row.n";
    let lambda = base.inspect(field).unwrap()["anonymous"][0].clone();
    let base = reopened(
        &base
            .edit(&json!([
                {"revise":lambda,"body":"{ x + 3 }"},
                {"patch":"layer::more","target":field,"op":"add","value":1000}
            ]))
            .unwrap(),
    );
    assert_eq!(call(&base, "layer::both", &[]), 9117);
    let files = base.project_files().unwrap();
    let member = "shapes::Row.#member.n";
    for (at, method, target) in [
        (0, "fn Row.n(self:Row)->i32 { self.n * 2 }", member),
        (1, "fn Row.n(self:Row)->i32 { self.n * 2 }", field),
        (1, "fn shapes.Row.n(self:Row)->i32 { self.n * 2 }", field),
    ] {
        let mut draft = files.clone();
        draft[at].text = format!("{}{method}\n", draft[at].text);
        // 补丁写的是 shapes.Row.n，现在会指方法。报告给出可直接采用的操作。
        let error = derive(&base, &draft, json!([])).err().unwrap();
        let report: Value = serde_json::from_str(&error).unwrap();
        assert!(
            report["error"].as_str().unwrap().contains("layer::bigger"),
            "{error}"
        );
        let selectors = report["selectors"].as_array().unwrap();
        // 结构化编辑写下的 layer::more 本来就是明确的地址。
        assert_eq!(selectors.len(), 1, "{error}");
        let candidate = &selectors[0]["candidates"][0];
        assert_eq!(candidate["valid"], true, "{error}");
        let operation = json!({"retarget":"layer::bigger","target":target,"key":"$entry"});
        assert_eq!(candidate["operation"], operation);
        let next = reopened(&derive(&base, &draft, json!([operation])).unwrap());
        assert_eq!(candidate["version"], next.version());
        let written = next.project_files().unwrap();
        let expected = draft[1]
            .text
            .replacen("on shapes.Row.n ", "on shapes.Row.#member.n ", 1);
        assert_eq!(written[1].text, expected);
        assert_eq!(written[0], draft[0]);

        for name in names(&base) {
            let new = moved(&base, &next, &name);
            assert_eq!(origin(&base, &name), origin(&next, &new), "{name}");
        }
        unchanged(&base, &next);
        let changed = base.changed_revisions(&next).unwrap();
        assert!(!changed.contains_key(target), "{changed:?}");
        let info = next.inspect("layer::bigger").unwrap();
        assert_eq!(info["introducedTarget"]["owner"], target);
        assert_eq!(info["editableTarget"]["owner"], target);
        assert_eq!(
            call(&next, "layer::both", &[]),
            call(&base, "layer::both", &[])
        );
        // 活动状态、已注册的入口都继续使用，字段的地址变化不影响它们。
        let mut live = base.instantiate().unwrap();
        let entry = live.register_entry("shapes::scored").unwrap();
        let row = json!({"n": 5, "margin": 0});
        assert_eq!(live.invoke("shapes::sample", &[]).unwrap(), 11_291_714);
        assert_eq!(live.deliver(&entry, &[row.clone()]).unwrap(), 16);
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.deliver(&entry, &[row]).unwrap(), 16);
        assert_eq!(live.invoke("shapes::sample", &[]).unwrap(), 11_301_814);
        // 之后分别修订字段和方法，各自只影响自己。
        let pkg = if at == 0 { "shapes" } else { "layer" };
        let method = format!("{pkg}::{}", method[3..].split('(').next().unwrap());
        let revised = next
            .edit(&json!([{"revise":method,"body":"{ self.n * 3 }"},{"revise":lambda,"body":"{ x + 4 }"}]))
            .unwrap();
        let revised = reopened(&revised);
        unchanged_origins(&next, &revised);
        assert_eq!(call(&revised, &method, &[json!({"n": 5, "margin": 0})]), 15);
    }
}

fn unchanged_origins(base: &Release, next: &Release) {
    for name in names(base) {
        assert_eq!(origin(base, &name), origin(next, &name), "{name}");
    }
    assert_eq!(base.impact(next)["reintroduced"], json!([]));
}

#[test]
fn closures_that_read_an_extension_field_keep_their_origin() {
    let files = vec![
        file("shapes", SHAPES, false),
        file(
            "extra",
            "module extra : sim\nuse shapes.*\nextend Row { margin:i32=2 }",
            true,
        ),
        file(
            "reader",
            "module reader : sim\nuse shapes.*\nfn read()->i32 { let f = fn(r:Row) { double(r.margin) }; f(Row{}) }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let lambda = base.inspect("reader::read").unwrap()["anonymous"][0].clone();
    let info = base.inspect(lambda.as_str().unwrap()).unwrap();
    let double = info["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["references"] == json!(["shapes::double"]));
    let key = double.unwrap()["key"].clone();
    let base = reopened(
        &base
            .edit(&json!([{"patch":"tip::add","target":lambda,"key":key,"op":"add","value":30}]))
            .unwrap(),
    );
    let mut files = base.project_files().unwrap();
    files[0].text += "fn Row.margin(self:Row)->i32 { self.margin }\n";
    let next = apply(&base, &files);
    retained(&base, &next);
    assert_eq!(call(&next, "reader::read", &[]), 34);
    // 之后修订匿名函数本身，来源仍是第一次写下它的那一份。
    let revised = reopened(
        &next
            .edit(&json!([{"revise":lambda,"body":"{ #go double(r.margin) * 5 }","targets":{"tip::add":"go"}}]))
            .unwrap(),
    );
    unchanged_origins(&next, &revised);
    assert_eq!(call(&revised, "reader::read", &[]), 170);
}

#[test]
fn upstream_methods_and_draft_edits_are_combined_in_both_directions() {
    let files = layered();
    let base = compile(&files);
    let mut upstream = files.clone();
    upstream[0].text = SERVICE.replace("fn decode", &format!("{METHOD}\n\nfn decode"));
    upstream[1].text = format!(
        "{RULE}\nfn service.Connection.rate(self: service.Connection) -> i32 {{ self.average() }}\n"
    );
    let mut mine = files.clone();
    mine[0].text = SERVICE
        .replace(
            "fn receive",
            "fn Connection.half(self: Connection) -> i32 { self.total / 2 }\n\nfn receive",
        )
        .replace("_ => 0", "_ => 8");
    mine[1].text = RULE.replace("value * 2", "value * 6");
    mine[2].text = CORRECTION.replace("+ 3", "+ 4");
    let connection = json!({"accepted": 2, "total": 9});
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let current = apply(&base, left);
        let next = merged(&base, &current, right).unwrap();
        retained(&base, &next);
        retained(&current, &next);
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 10);
        assert_eq!(call(&next, RECEIVE, &[json!("other")]), 8);
        for (name, value) in [
            ("rule::service.Connection.rate", 45),
            ("service::Connection.half", 4),
        ] {
            assert_eq!(call(&next, name, &[connection.clone()]), value);
        }
        // 合并后的工程还能作为下一轮的共同基础。
        let mut again = next.project_files().unwrap();
        again[0].text = again[0].text.replace("self.total / 2", "self.total / 3");
        let mut other = next.project_files().unwrap();
        other[1].text += "fn service.Connection.sum(self: service.Connection) -> i32 { self.half() + self.rate() }\n";
        let after = merged(&next, &apply(&next, &other), &again).unwrap();
        assert_eq!(
            call(
                &after,
                "rule::service.Connection.sum",
                &[connection.clone()]
            ),
            48
        );
    }
}

#[test]
fn a_merge_reports_calls_and_types_that_the_other_side_would_rebind() {
    let files = [
        file("shapes", SHAPES, false),
        file(
            "reader",
            "module reader : sim\nuse shapes.*\nfn first()->i32 { 1 }\n",
            false,
        ),
    ];
    let base = compile(&files);
    // 一方加方法，另一方新写的调用原来要用接口实现或函数字段。
    for (method, body, old, new) in [
        (
            "fn Row.score(self:Row)->i32 { 5 }",
            "{ Row{}.score() }",
            "shapes::Score.score",
            "shapes::Row.score",
        ),
        (
            "fn Rule.apply(self:Rule,x:i32)->i32 { x }",
            "{ let r=Rule{apply:double}; r.apply(3) }",
            "shapes::Rule.#member.apply",
            "shapes::Rule.apply",
        ),
    ] {
        let mut upstream = files.to_vec();
        // 原有的调用另行确认过，只剩草稿里的新调用会受影响。
        upstream[0].text = SHAPES
            .replace("{ row.score() }\nfn total", "{ 0 + row.score() }\nfn total")
            .replace("{ rule.apply(7) }", "{ 0 + rule.apply(7) }")
            + method
            + "\n";
        for text in [
            files[1].text.replace("{ 1 }", body),
            format!("{}fn second()->i32 {body}\n", files[1].text),
            format!("{}fn Row.second(self:Row)->i32 {body}\n", files[1].text),
        ] {
            let mut draft = files.to_vec();
            draft[1].text = text;
            for (left, right) in [(&upstream, &draft), (&draft, &upstream)] {
                let current = apply(&base, left);
                let error = merged(&base, &current, right).err().unwrap();
                assert!(
                    error.contains(old) && error.contains(new) && error.contains("绑定"),
                    "{error}"
                );
            }
        }
    }
    // 两方各在自己的模块里给同一个类型加同名方法。
    let method = "fn Row.rank(self:Row)->i32 { 1 }\n";
    let [left, right] = [0, 1].map(|at| {
        let mut files = files.to_vec();
        files[at].text += method;
        files
    });
    for (left, right) in [(&left, &right), (&right, &left)] {
        let current = apply(&base, left);
        let error = merged(&base, &current, right).err().unwrap();
        assert!(error.contains("`Row.rank` 声明了两次"), "{error}");
    }
    // 上游重新引入了整个模块，草稿仍按签出时的那一份追加。
    let mut draft = files.to_vec();
    draft[1].text += "fn Row.make()->i32 { 4 }\n";
    let again = derive(
        &base,
        &files,
        json!([{"remove":"shapes"}, {"remove":"reader"}]),
    )
    .unwrap();
    let error = merged(&base, &again, &draft).err().unwrap();
    assert!(
        error.contains("reader") && error.contains("重新引入"),
        "{error}"
    );
}

#[test]
fn a_method_keeps_its_module_bound_to_the_type_it_extends() {
    let files = [
        file("host", "module host : sim\nfn unit()->i32 { 1 }\n", false),
        file("a", "module a : sim\nstruct Other { n:i32 }\n", true),
        file("b", "module b : sim\nstruct Row { n:i32=1 }\n", true),
        file(
            "user",
            "module user : sim\nuse a.*\nuse b.*\nfn first()->i32 { 1 }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.to_vec();
    draft[3].text += "fn Row.make()->i32 { 4 }\nfn sample()->i32 { b.Row.make() }\n";
    let next = apply(&base, &draft);
    retained(&base, &next);
    assert_eq!(call(&next, "user::sample", &[]), 4);
    draft[3].text = draft[3]
        .text
        .replace("fn sample()->i32 { b.Row.make() }\n", "");
    let next = apply(&base, &draft);
    // 类型撤下重交，或者通配引入的另一个模块抢先提供同名类型，都须确认。
    let error = derive(&next, &draft, json!([{"remove":"b"}]))
        .err()
        .unwrap();
    assert!(
        error.contains("方法 Row.make 所属类型") && error.contains("b::Row"),
        "{error}"
    );
    let mut captured = draft.clone();
    captured[1].text += "struct Row { n:i32=2 }\n";
    let error = derive(&next, &captured, json!([])).err().unwrap();
    assert!(
        error.contains("方法 Row.make 所属类型") && error.contains("a::Row"),
        "{error}"
    );
}

#[test]
fn methods_with_the_same_name_from_two_branches_are_not_interchangeable() {
    let files = layered();
    let base = compile(&files);
    let with = |body: &str| {
        let mut files = files.clone();
        files[0].text =
            format!("{SERVICE}\nfn Connection.rank(self: Connection) -> i32 {{ {body} }}\n");
        files
    };
    for (left, right) in [("5", "6"), ("5", "5")] {
        let current = apply(&base, &with(left));
        let mut draft = with(right);
        draft[2].text = CORRECTION.replace("+ 3", "+ 4");
        assert!(merged(&base, &current, &draft).is_err(), "{left} {right}");
    }
    // 两份工程现在的原文相同，方法却来自不同的提交。
    let first = apply(&base, &with("5"));
    let fork = apply(&apply(&base, &with("6")), &with("5"));
    let rank = "service::Connection.rank";
    assert_eq!(
        first.project_files().unwrap(),
        fork.project_files().unwrap()
    );
    assert_ne!(origin(&first, rank), origin(&fork, rank));
    for (base, current) in [(&first, &fork), (&fork, &first)] {
        let edited = with("7");
        let error = current.merge_project(base, &edited).unwrap_err();
        assert!(error.contains(rank) && error.contains("来源"), "{error}");
        let mut called = with("5");
        called[1].text = RULE.replace("value * 2", "value * service.connection.rank()");
        let error = current.merge_project(base, &called).unwrap_err();
        assert!(
            error.contains(rank) && error.contains("rule::weight"),
            "{error}"
        );
        let mut patched = with("5");
        patched.push(file(
            "outer",
            "module outer : sim\npatch up on service.Connection.rank { map(v) { v + 1 } }\n",
            true,
        ));
        let error = current.merge_project(base, &patched).unwrap_err();
        assert!(
            error.contains(rank) && error.contains("outer.fox"),
            "{error}"
        );
        let mut independent = with("5");
        independent[1].text = RULE.replace("value * 2", "value * 6");
        let next = merged(base, current, &independent).unwrap();
        assert_eq!(origin(&next, rank), origin(current, rank));
    }
}

#[test]
fn a_method_and_a_change_to_the_field_of_the_same_name_can_be_merged() {
    let files = [file("shapes", SHAPES, false)];
    let base = compile(&files);
    let mut upstream = files.to_vec();
    upstream[0].text += "fn Row.n(self:Row)->i32 { self.n * 2 }\n";
    let mut mine = files.to_vec();
    mine[0].text = SHAPES.replace("f(3)", "f(4)");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let current = apply(&base, left);
        let next = merged(&base, &current, right).unwrap();
        assert_eq!(base.impact(&next)["reintroduced"], json!([]));
        let member = "shapes::Row.#member.n";
        assert_eq!(origin(&next, member), origin(&base, "shapes::Row.n"));
        let changed = base.changed_revisions(&next).unwrap();
        assert!(changed[member]["before"].is_object() && changed[member]["after"].is_object());
        assert!(changed["shapes::Row.n"]["before"].is_null());
        assert_eq!(call(&next, "shapes::sample", &[]), 171714);
    }
}

#[test]
fn modules_that_use_an_added_method_remember_which_addition_it_was() {
    let base = compile(&layered());
    let quotes = ["5", "6"].map(|value| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}fn Connection.rank(self: Connection) -> i32 {{ {value} }}\n");
        let next = apply(&base, &files);
        let users = json!([
            {"path":"quote.fox","add":"module quote : sim\nfn read() -> i32 { service.connection.rank() }"},
            {"path":"outer.fox","add":"module outer : sim\npatch up on service.Connection.rank { map(v) { v + 10 } }"}
        ]);
        let next = next.without_project().edit(&users).unwrap();
        let next = Release::decode(&next.encode().unwrap()).unwrap();
        ["quote::read", "outer::up"].map(|name| origin(&next, name))
    });
    for (left, right) in quotes[0].iter().zip(&quotes[1]) {
        assert_ne!(left, right);
    }
}

#[test]
fn a_waiting_task_continues_as_in_an_update_of_one_body() {
    let text = "module jobs : sim
struct Total { n:i32 }
var total:Total=default
fn unit()->i32 { 1 }
task work() { total.n += 2; yield; total.n += unit() * 10 }
fn read()->i32 { total.n }
";
    let base = compile(&[file("jobs", text, false)]);
    let body = text.replace("{ 1 }", "{ 3 }");
    let added = text.replace(
        "fn unit()->i32 { 1 }",
        "fn Total.scale(self:Total)->i32 { 3 }\nfn unit()->i32 { total.scale() }",
    );
    let observe = |text: &str| {
        let next = apply(&base, &[file("jobs", text, false)]);
        retained(&base, &next);
        let mut live = base.instantiate().unwrap();
        let mut seen = vec![json!(live.work("jobs::work", &[]).unwrap())];
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        for _ in 0..3 {
            seen.push(json!(live.adopt(&plan).is_ok()));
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
    assert_eq!(seen.last().unwrap(), &json!(44));
    assert_eq!(observe(&added), seen);
}

#[test]
fn withdrawing_or_reshaping_a_method_still_creates_a_new_identity() {
    let base = compile(&layered());
    let with = |method: &str| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}{method}\n");
        files
    };
    let added = apply(&base, &with(METHOD));
    let mut live = added.instantiate().unwrap();
    live.invoke(RECEIVE, &[json!("two")]).unwrap();
    let retarget = json!([{"retarget":"rule::double","target":"service::decode","key":"$entry"}]);
    // 后来追加的方法也能单独改签名，不影响模块和选中同模块函数的补丁。
    let scaled =
        "fn Connection.average(self: Connection, scale: i32 = 1) -> i32 { self.total * scale }";
    let next = apply(&added, &with(scaled));
    retained(&added, &next);
    let plan = live.prepare_project(&added, &next, Default::default());
    assert!(plan.unwrap().blockers().is_empty());
    // 没有别处使用的方法可以单独删除，其余声明不变。写回来时是另一个声明。
    let deleted = apply(&added, &with(""));
    assert_eq!(added.impact(&deleted)["reintroduced"], json!([]));
    assert_eq!(origin(&deleted, RECEIVE), origin(&added, RECEIVE));
    let restored = apply(&deleted, &with(METHOD));
    let average = "service::Connection.average";
    assert_ne!(origin(&restored, average), origin(&added, average));
    // 换一种写法的名字是另一个声明，不接上原来的来源。
    let spelled = METHOD.replace("fn Connection", "fn service.Connection");
    let spelled = apply(&added, &with(&spelled));
    assert_eq!(added.impact(&spelled)["reintroduced"], json!([]));
    assert_eq!(added.impact(&spelled)["removed"], json!([average]));
    assert_ne!(
        origin(&spelled, "service::service.Connection.average"),
        origin(&added, average)
    );
    for method in [
        "extern fn Connection.average(self: Connection) -> i32",
    ] {
        assert!(
            derive(&added, &with(method), json!([])).is_err(),
            "{method}"
        );
        let next = reopened(&derive(&added, &with(method), retarget.clone()).unwrap());
        assert_ne!(origin(&next, RECEIVE), origin(&added, RECEIVE));
        let blocked = live.prepare_project(&added, &next, Default::default());
        let error = blocked.map(|_| ()).unwrap_err().to_string();
        assert!(
            error.contains("service::connection") && error.contains("同名异源"),
            "{error}"
        );
    }
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 10);
    // 归档中的追加记录改成另一个名字或类型后不能打开。
    let archive: Value = serde_json::from_str(&added.encode_project().unwrap()).unwrap();
    for name in [
        json!(["Connection", "decode"]),
        json!(["average"]),
        json!(["i32", "average"]),
    ] {
        let mut archive = archive.clone();
        let entry = &mut archive["introductions"]["service"]["additions"][0];
        assert_eq!(
            entry["decl"]["kind"]["Routine"]["name"],
            json!(["Connection", "average"])
        );
        entry["decl"]["kind"]["Routine"]["name"] = name;
        assert!(Release::decode_project(&archive.to_string()).is_err());
    }
}

#[test]
fn a_new_patch_in_a_merge_keeps_the_declaration_its_author_selected() {
    let files = vec![
        file("shapes", SHAPES, false),
        file("a", "module a : sim\nfn other()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
    ];
    // 草稿新写整个文件，或者只改写已有补丁的目标。
    let mut earlier = files.clone();
    earlier.push(file(
        "tip",
        "module tip : sim\nuse a.*\nuse b.*\npatch up on a.other { map(v) { v + 50 } }\n",
        true,
    ));
    for base in [compile(&files), compile(&earlier)] {
        new_patches(&files, &base);
    }
}

fn new_patches(files: &[SourceFile], base: &Release) {
    for (at, added, patch, clear, old, new) in [
        (
            0,
            "fn Row.n(self:Row)->i32 { self.n * 2 }",
            "on shapes.Row.n",
            "on shapes.Row.#member.n",
            "shapes::Row.#member.n",
            "shapes::Row.n",
        ),
        (
            1,
            "fn rate()->i32 { 7 }",
            "on rate",
            "on b.rate",
            "b::rate",
            "a::rate",
        ),
    ] {
        let mut upstream = base.project_files().unwrap();
        upstream[at].text += &format!("{added}\n");
        let with = |target: &str| {
            let mut files = files.to_vec();
            files.push(file("tip", &format!("module tip : sim\nuse a.*\nuse b.*\npatch up {target} {{ map(v) {{ v + 50 }} }}\n"), true));
            files
        };
        let draft = with(patch);
        for (left, right) in [(&upstream, &draft), (&draft, &upstream)] {
            let current = apply(base, left);
            let error = merged(base, &current, right).err().unwrap();
            assert!(
                error.contains(old) && error.contains(new) && error.contains("tip::up"),
                "{error}"
            );
        }
        let next = merged(base, &apply(base, &upstream), &with(clear)).unwrap();
        assert_eq!(call(&next, "b::rate", &[]), if at == 1 { 52 } else { 2 });
        assert_eq!(
            call(&next, "shapes::sample", &[]),
            if at == 0 { 666614 } else { 161614 }
        );
    }
}

#[test]
fn independent_changes_cannot_take_over_each_others_member_calls() {
    let base = compile(&[file(
        "shapes",
        SHAPES
            .replace(
                "fn scored(row:Row)->i32 { row.score() }",
                "fn scored(row:Row)->i32 { 0 }",
            )
            .as_str(),
        false,
    )]);
    let base = base.without_project();
    let change = |text: &str| base.change(&json!([{"add":text}])).unwrap();
    let method = change("module extra : sim\nuse shapes.*\nfn Row.score(self:Row)->i32 { 5 }");
    let user = change("module reader : sim\nuse shapes.*\nfn read()->i32 { Row{}.score() }");
    assert_eq!(call(&base.derive(&user).unwrap(), "reader::read", &[]), 15);
    for order in [[&method, &user], [&user, &method]] {
        let error = base.derive_batch(&order.map(Clone::clone)).err().unwrap();
        assert!(
            error.contains("shapes::Score.score") && error.contains("extra::Row.score"),
            "{error}"
        );
    }
    // 分两次提交时，先有的调用同样受保护。
    let used = base.derive(&user).unwrap();
    let add =
        json!([{"add":"module extra : sim\nuse shapes.*\nfn Row.score(self:Row)->i32 { 5 }"}]);
    let error = used.edit(&add).err().unwrap();
    assert!(
        error.contains("fn read") && error.contains("extra::Row.score"),
        "{error}"
    );
}

#[test]
fn recorded_external_calls_still_match_after_a_method_takes_the_field_address() {
    let text = "module host : sim
struct Row { n:i32=1 }
extern fn send(row:Row)->i32
fn first(row:Row)->i32 { send(row) }
";
    let base = compile(&[file("host", text, false)]);
    let layouts = |r: &Release| r.inspect("host::send").unwrap()["externalLayouts"].clone();
    assert!(
        layouts(&base)[0]["schema"].is_string(),
        "{}",
        layouts(&base)
    );
    let text = format!("{text}fn Row.n(self:Row)->i32 {{ self.n * 2 }}\n");
    let next = apply(&base, &[file("host", &text, false)]);
    retained(&base, &next);
    assert_eq!(layouts(&base), layouts(&next));
}

#[test]
fn an_interface_and_an_imported_type_of_the_same_name_are_told_apart() {
    // 显式导入优先，api 中 Score 作类型时指 data.Score，作接口时须写全名。
    let api = "module api : sim
use data.Score
interface Score { fn value(self)->i32 }
impl api.Score for Score { fn value(self)->i32 { self.n } }
fn read(x:Score)->i32 { x.value() }
fn sample()->i32 { read(Score{n:7}) }
";
    let files = [
        file("data", "module data : sim\nstruct Score { n:i32 }\n", false),
        file("api", api, false),
    ];
    let base = compile(&files);
    assert_eq!(call(&base, "api::sample", &[]), 7);
    let mut draft = files.to_vec();
    draft[1].text += "fn Score.value(self:Score)->i32 { 42 }\n";
    let compiled = Release::compile_project(&draft).unwrap();
    assert_eq!(call(&compiled, "api::sample", &[]), 42);
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(
        error.contains("fn read，api.fox:5:25")
            && error.contains("从 接口方法 api::Score.value 变为 api::Score.value"),
        "{error}"
    );
}

#[test]
fn merged_edits_of_one_body_are_compared_where_they_were_written() {
    let text = "module shapes : sim
use a.*
use b.*
interface Score { fn score(self)->i32 }
struct Row { n:i32=10 }
impl Score for Row { fn score(self)->i32 { self.n } }
fn read(x:Row)->i32 { 5 + 7 }
fn sample()->i32 { read(Row{}) }
";
    let files = [
        file("shapes", text, false),
        file("a", "module a : sim\nfn other()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn rate()->i32 { 2 }\n", false),
    ];
    let base = compile(&files);
    let edited = |from: &str, to: &str, at: usize, added: &str| {
        let mut files = files.to_vec();
        assert!(text.contains(from));
        files[0].text = text.replace(from, to);
        files[at].text += added;
        files
    };
    for (at, added, used, quoted, old, new) in [
        (
            0,
            "fn Row.score(self:Row)->i32 { 42 }\n",
            "x.score()",
            "x.score",
            "接口方法 shapes::Score.score",
            "shapes::Row.score",
        ),
        (
            1,
            "fn rate()->i32 { 9 }\n",
            "rate()",
            "rate",
            "b::rate",
            "a::rate",
        ),
    ] {
        // 一侧把前半句挪成单独的语句，另一侧改写后半句。文本互不重叠。
        let upstream = edited("{ 5 + 7 }", "{ let v=5; v + 7 }", at, added);
        let mine = edited("+ 7 }", &format!("+ {used} }}"), 0, "");
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let current = apply(&base, left);
            let error = merged(&base, &current, right).err().unwrap();
            for part in [&format!("shapes.fox:7:27 合并冲突：\"{quoted}\""), old, new] {
                assert!(error.contains(part), "{part}: {error}");
            }
        }
        // 上游没有同名声明时，同样的两处修改可以合并。
        let upstream = edited(
            "{ 5 + 7 }",
            "{ let v=5; v + 7 }",
            at,
            "fn unrelated()->i32 { 9 }\n",
        );
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let next = merged(&base, &apply(&base, left), right).unwrap();
            retained(&base, &next);
            assert_eq!(
                call(&next, "shapes::sample", &[]),
                if at == 0 { 15 } else { 7 }
            );
        }
    }
    // 上游改写了旧调用，确认改用自己的新方法。草稿只改同一文件的别处，以上游为准。
    let called = text.replace("{ 5 + 7 }", "{ x.score() }");
    let base_files = [
        file("shapes", &called, false),
        files[1].clone(),
        files[2].clone(),
    ];
    let earlier = compile(&base_files);
    let mut upstream = base_files.to_vec();
    upstream[0].text = called
        .replace("{ x.score() }", "{ 0 + x.score() }")
        .replace(
            "impl Score",
            "fn Row.score(self:Row)->i32 { 42 }\nimpl Score",
        );
    let mut mine = base_files.to_vec();
    mine[0].text = called.replace("{ read(Row{}) }", "{ read(Row{n:3}) + 1 }");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&earlier, &apply(&earlier, left), right).unwrap();
        assert_eq!(call(&next, "shapes::sample", &[]), 43);
    }
    // 两侧在同一个体的不同位置各自调用不同的声明，不因语句序号相同而误报。
    let upstream = edited(
        "{ 5 + 7 }",
        "{ a.other(); 5 + 7 }",
        0,
        "fn Row.rank(self:Row)->i32 { 1 }\n",
    );
    let mine = edited("+ 7 }", "+ 7 + b.rate() }", 0, "");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "shapes::sample", &[]), 14);
    }
}

const QUOTE: &str = "module quote : sim
fn rate(n:i32)->i32 { n+1 }
fn eval(f:fn(i32)->i32)->i32 { f(1) }
struct Item { cost:i32=eval(fn(n:i32) { #inner rate(n) }), tax:i32=4 }
fn fresh()->i32 { Item{}.cost }
";
const TIP: &str = "module tip : sim
patch up on quote.Item.cost at #inner { map(v) { v+3 } }
";

#[test]
fn a_patch_inside_a_default_is_not_handed_to_a_method_with_the_same_label() {
    let files = vec![file("quote", QUOTE, false)];
    let base = compile(&files);
    let mut upstream = files.clone();
    upstream[0].text += "fn Item.cost(self:Item)->i32 { eval(fn(n:i32) { #inner rate(n) }) }\n";
    let with = |target: &str| {
        let mut files = files.clone();
        files.push(file("tip", &TIP.replace("quote.Item.cost", target), true));
        files
    };
    let mine = with("quote.Item.cost");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let current = apply(&base, left);
        let error = merged(&base, &current, right).err().unwrap();
        assert!(
            error.contains("tip::up") && error.contains("quote::Item.cost"),
            "{error}"
        );
    }
    let next = merged(
        &base,
        &apply(&base, &upstream),
        &with("quote.Item.#member.cost"),
    )
    .unwrap();
    assert_eq!(call(&next, "quote::fresh", &[]), 5);
}

#[test]
fn an_installed_patch_inside_a_default_can_be_kept_when_a_method_takes_the_name() {
    // 第二种标签与节点号的写法相同。
    for label in ["inner", "e995"] {
        kept_inside_a_default(label);
    }
}

fn kept_inside_a_default(label: &str) {
    let named = |text: &str| text.replace("#inner", &format!("#{label}"));
    let files = vec![
        file("quote", &named(QUOTE), false),
        file("tip", &named(TIP), true),
    ];
    let base = compile(&files);
    assert_eq!(call(&base, "quote::fresh", &[]), 5);
    let target = base.inspect("tip::up").unwrap()["editableTarget"].clone();
    for (at, method) in [
        (0, "fn Item.cost(self:Item)->i32 { self.cost }"),
        (
            0,
            "fn Item.cost(self:Item)->i32 { eval(fn(n:i32) { #inner rate(n) }) }",
        ),
        (1, "fn quote.Item.cost(self:quote.Item)->i32 { self.cost }"),
    ] {
        let mut draft = files.clone();
        draft[at].text += &format!("{}\n", named(method));
        let report = derive(&base, &draft, json!([])).err().unwrap();
        let report: Value = serde_json::from_str(&report).unwrap();
        let candidate = &report["selectors"][0]["candidates"][0];
        assert_eq!(candidate["valid"], true, "{report}");
        let operation = &candidate["operation"];
        assert_eq!(operation["target"], target["owner"]);
        assert_eq!(operation["key"], label);
        let next = reopened(&derive(&base, &draft, json!([operation])).unwrap());
        assert_eq!(call(&next, "quote::fresh", &[]), 5);
        assert_eq!(origin(&base, "tip::up"), origin(&next, "tip::up"));
        let written = next.project_files().unwrap();
        assert!(
            written[1]
                .text
                .contains(&named("on quote.Item.#member.cost at #inner")),
            "{}",
            written[1].text
        );
        // 写回的明确地址重开后可以继续编辑。
        let mut later = written.clone();
        later[1].text = later[1].text.replace("v+3", "v+4");
        assert_eq!(call(&apply(&next, &later), "quote::fresh", &[]), 6);
    }
}

#[test]
fn only_patches_on_the_type_that_gained_the_method_are_reported() {
    let row = |name: &str| {
        file(
            name,
            &format!(
                "module {name} : sim\nstruct Row {{ n:i32=1 }}\nfn read()->i32 {{ Row{{}}.n }}\n"
            ),
            false,
        )
    };
    let files = vec![
        row("a"),
        row("b"),
        file(
            "tip",
            "module tip : sim\npatch first on a.Row.n { map(v) { v+10 } }\npatch second on b.Row.n { map(v) { v+20 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[0].text += "fn Row.n(self:Row)->i32 { self.n }\n";
    // 别的模块看不见私有方法，它不影响那里的写法。
    draft[1].text += "private fn Row.n(self:Row)->i32 { self.n }\n";
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let selectors = report["selectors"].as_array().unwrap();
    assert_eq!(selectors.len(), 1, "{error}");
    assert_eq!(selectors[0]["clause"], "tip::first");
    assert!(report.get("combinations").is_none(), "{error}");
    let next = derive(
        &base,
        &draft,
        json!([selectors[0]["candidates"][0]["operation"]]),
    )
    .unwrap();
    assert_eq!(
        ["a::read", "b::read"].map(|name| call(&next, name, &[])),
        [11, 21]
    );
    // tip 看不见 b 的方法，原写法一直指字段，重选它仍然是重复操作。
    let same = json!([{"retarget":"tip::second","target":"b::Row.#member.n","key":"$entry"}]);
    let error = derive(&base, &draft, same).err().unwrap();
    assert!(!error.contains("\"valid\":true"), "{error}");
}

#[test]
fn failures_are_reported_at_their_place_in_the_draft() {
    let files = vec![
        file("shapes", SHAPES, false),
        file(
            "tip",
            "module tip : sim\npatch up on shapes.scored at call shapes.Score.score { map(v) { v + 1 } }\n",
            true,
        ),
    ];
    let mut moved = files.clone();
    moved[1].text = files[1]
        .text
        .replace("patch up", "fn first()->i32 { 1 }\n\n  patch up");
    let base = apply(&compile(&files), &moved);
    let mut draft = moved.clone();
    draft[0].text += "fn Row.score(self:Row)->i32 { 1 }\n";
    let error = derive(&base, &draft, json!([])).err().unwrap();
    assert!(error.contains("tip.fox:4:3: 选择器"), "{error}");
}

const TWO_CALLS: &str = "module quote : sim
struct Row { n:i32 }
fn inc(n:i32)->i32 { n+1 }
fn other()->i32 { 1 }
fn read()->i32 {
    let a=inc(1)
    let b=inc(2)
    10*a+b
}
";

#[test]
fn a_new_patch_in_a_merge_keeps_the_call_its_author_selected() {
    let files = vec![file("quote", TWO_CALLS, false)];
    let base = compile(&files);
    let method = TWO_CALLS.replace("fn read", "fn Row.zero()->i32 { 0 }\nfn read");
    let longer = TWO_CALLS.replace("{ 1 }", "{\n    1\n}");
    let earlier = TWO_CALLS.replace("    let a", "    inc(0)\n    let a");
    let rewritten = TWO_CALLS
        .replace("inc(2)", "inc(1+1)")
        .replace("n+1", "n + 1");
    for (selector, upstream, kept) in [
        // 前面多了一行，行列落到第一次调用。
        ("@7:11", &method, false),
        (
            "@7:11",
            &longer.replacen("{\n    1\n}", "{\n    1 }", 1),
            false,
        ),
        // 前面多了一次调用，序号落到原来的第一次调用。
        ("call inc[2]", &earlier, false),
        ("call inc[2]", &method, true),
        ("call inc[2]", &rewritten, true),
        ("@7:11", &rewritten, true),
    ] {
        let upstream = [file("quote", upstream, false)];
        let mut mine = files.clone();
        mine.push(file("tip", &format!("module tip : sim\npatch change on quote.read at {selector} {{ replace(n) {{ 9 }} }}\n"), true));
        assert_eq!(call(&apply(&base, &mine), "quote::read", &[]), 29);
        let current = apply(&base, &upstream);
        let result = merged(&base, &current, &mine);
        if kept {
            assert_eq!(call(&result.unwrap(), "quote::read", &[]), 29, "{selector}");
        } else {
            let error = result.err().unwrap();
            assert!(
                error.contains("tip::change 原来选中 quote.fox:7:11"),
                "{error}"
            );
        }
        // 补丁先发布时，草稿移动的是它的目标，原来的选择沿用或报告，不会改选。
        if let Ok(files) = apply(&base, &mine).merge_project(&base, &upstream)
            && let Ok(next) = derive(&apply(&base, &mine), &files, json!([]))
        {
            assert_eq!(call(&next, "quote::read", &[]), 29, "{selector}");
        }
    }
}

#[test]
fn the_same_new_call_with_two_meanings_is_not_treated_as_agreement() {
    let files = [
        file("shapes", SHAPES, false),
        file(
            "reader",
            "module reader : sim\nuse shapes.*\nfn first()->i32 { 1 }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let mut mine = files.to_vec();
    mine[1].text = mine[1].text.replace("{ 1 }", "{ Row{}.score() }");
    let mut upstream = mine.clone();
    upstream[0].text = SHAPES.replace("{ row.score() }\nfn total", "{ 0 + row.score() }\nfn total")
        + "fn Row.score(self:Row)->i32 { 5 }\n";
    let results = [&mine, &upstream].map(|files| call(&apply(&base, files), "reader::first", &[]));
    assert_eq!(results, [json!(15), json!(5)]);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("shapes::Score.score") && error.contains("shapes::Row.score"),
            "{error}"
        );
    }
}

#[test]
fn a_moved_field_patch_does_not_depend_on_the_withdrawn_method() {
    let files = vec![
        file("host", "module host : sim\nfn alt()->i32 { 1 }\n", false),
        file("data", "module data : sim\nstruct Row { n:i32=1 }\n", true),
        file("layer", "module layer : sim\nfn unit()->i32 { 1 }\n", true),
    ];
    let base = compile(&files);
    let patched = reopened(
        &base
            .edit(&json!([{"patch":"layer::up","target":"data::Row.n","op":"add","value":4}]))
            .unwrap(),
    );
    let method = "fn Row.n(self:Row)->i32 { self.n }\n";
    let mut draft = patched.project_files().unwrap();
    draft[1].text += method;
    let added = apply(&patched, &draft);
    // 另一条补丁在方法加入之后才写下。
    let later = reopened(
        &added
            .edit(&json!([{"patch":"layer::late","target":"data::Row.#member.n","op":"add","value":8}]))
            .unwrap(),
    );
    assert_eq!(origin(&patched, "layer::up"), origin(&later, "layer::up"));
    let moved = reopened(
        &later
            .edit(&json!([
                {"retarget":"layer::up","target":"host::alt","key":"$entry"},
                {"retarget":"layer::late","target":"host::alt","key":"$entry"}
            ]))
            .unwrap(),
    );
    assert_eq!(
        moved.inspect("layer::up").unwrap()["introducedTarget"]["owner"],
        "data::Row.#member.n"
    );
    let next = reopened(&moved.remove(&["data"]).unwrap());
    assert_eq!(call(&next, "host::alt", &[]), 13);
    for name in ["layer::up", "layer::late"] {
        assert_eq!(origin(&next, name), origin(&later, name));
    }
}

#[test]
fn a_changed_default_and_a_method_of_its_name_still_offer_the_field() {
    let files = vec![
        file(
            "rates",
            "module rates : sim\nfn base(n:i32)->i32 { n+1 }\nstruct Line { price:i32=#cost base(4) }\n\
             fn read()->i32 { Line{}.price }\n",
            false,
        ),
        file(
            "bonus",
            "module bonus : sim\npatch tip on rates.Line.price at #cost { map(v) { v*2 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    for (default, keys) in [
        ("#cost base(5)", vec!["cost"]),
        ("#e995 base(5)", vec!["e995"]),
        ("#left base(5) + #right base(3)", vec!["left", "right"]),
    ] {
        let mut draft = files.clone();
        // 方法里也有相同的标签，候选仍须指字段。
        draft[0].text = files[0].text.replace("#cost base(4)", default)
            + "fn Line.price(self:Line)->i32 { #cost base(9) + #e995 base(9) }\n";
        let error = derive(&base, &draft, json!([])).err().unwrap();
        let report: Value = serde_json::from_str(&error).unwrap();
        assert_eq!(report["selectors"].as_array().unwrap().len(), 1, "{error}");
        let valid = report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["valid"] == true)
            .collect::<Vec<_>>();
        assert_eq!(
            valid
                .iter()
                .map(|item| item["key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            keys,
            "{error}"
        );
        for item in valid {
            assert_eq!(item["operation"]["target"], "rates::Line.#member.price");
            let next = reopened(&derive(&base, &draft, json!([item["operation"]])).unwrap());
            assert_eq!(next.version(), item["version"]);
            let expected = match item["key"].as_str().unwrap() {
                "cost" | "e995" => 12,
                "left" => 16,
                _ => 14,
            };
            assert_eq!(call(&next, "rates::read", &[]), expected);
        }
    }
}

#[test]
fn a_call_is_still_compared_after_the_other_side_rewrites_its_receiver() {
    let text = "module shapes : sim
use a.*
interface Score { fn score(self)->i32 }
struct Row { n:i32=10 }
impl Score for Row { fn score(self)->i32 { self.n } }
fn read(x:Row)->i32 { x.n }
fn half(rate:i32)->i32 { rate+7 }
fn sample()->i32 { read(Row{}) }
";
    let files = [
        file("shapes", text, false),
        file("a", "module a : sim\nfn five()->i32 { 5 }\n", false),
    ];
    let base = compile(&files);
    let edited = |changes: &[(&str, &str)]| {
        let mut files = files.to_vec();
        for (from, to) in changes {
            assert_eq!(files[0].text.matches(from).count(), 1, "{from}");
            files[0].text = files[0].text.replace(from, to);
        }
        files
    };
    let method = ("fn half", "fn Row.score(self:Row)->i32 { 42 }\nfn half");
    for (upstream, mine, found) in [
        // 上游给接收者加了括号。
        (
            edited(&[method, ("x.n", "(x).n")]),
            edited(&[("x.n", "x.score()")]),
            "shapes::Row.score",
        ),
        // 上游把同名的参数留给局部变量，草稿里的函数引用会改指它。
        (
            edited(&[
                ("{ rate+7 }", "{ let five=fn(){ 1 }; rate+7 }"),
                ("fn half", "fn Row.zero()->i32 { 0 }\nfn half"),
            ]),
            edited(&[("rate+7", "rate+five()")]),
            "局部变量",
        ),
    ] {
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            assert!(
                error.contains(found) || error.contains("a::five"),
                "{error}"
            );
        }
    }
    // 只是换了接收者的名字，绑定不变，两侧的修改都保留。
    let upstream = edited(&[
        ("fn half", "fn Row.zero()->i32 { 0 }\nfn half"),
        ("x.n", "(x).n"),
    ]);
    let mine = edited(&[("x.n", "x.score()")]);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "shapes::sample", &[]), 10);
    }
}

#[test]
fn a_shadowed_patch_without_candidates_does_not_hide_the_others() {
    let files = vec![
        file(
            "rates",
            "module rates : sim\nfn base(n:i32)->i32 { n+1 }\nstruct Line { price:i32=#cost base(4), tax:i32=3 }\n",
            false,
        ),
        file(
            "bonus",
            "module bonus : sim\npatch tip on rates.Line.price at #cost { map(v) { v*2 } }\n\
             patch duty on rates.Line.tax { map(v) { v+1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[0].text = files[0].text.replace("#cost base(4)", "8")
        + "fn Line.price(self:Line)->i32 { self.price }\nfn Line.tax(self:Line)->i32 { self.tax }\n";
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let clauses = report["selectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["clause"].clone());
    assert_eq!(clauses.collect::<Vec<_>>(), ["bonus::tip", "bonus::duty"]);
    // 默认值里已经没有可选的调用，改选整个字段仍然可行。
    let next = derive(
        &base,
        &draft,
        json!([
            {"retarget":"bonus::tip","target":"rates::Line.#member.price","key":"$entry"},
            {"retarget":"bonus::duty","target":"rates::Line.#member.tax","key":"$entry"}
        ]),
    );
    reopened(&next.unwrap());
}

#[test]
fn a_patch_and_a_method_added_together_can_be_moved_after_reopening() {
    let files = vec![
        file("host", "module host : sim\nfn alt()->i32 { 1 }\n", false),
        file(
            "data",
            "module data : sim\nstruct Row { n:i32=1 }\nfn read()->i32 { Row{}.n }\n",
            true,
        ),
        file("layer", "module layer : sim\nfn unit()->i32 { 1 }\n", true),
    ];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[1].text += "fn Row.n(self:Row)->i32 { self.n }\n";
    let patch = json!([{"patch":"layer::up","target":"data::Row.#member.n","op":"add","value":4}]);
    let added = reopened(&derive(&base, &draft, patch).unwrap());
    assert_eq!(call(&added, "data::read", &[]), 5);
    let moved = added
        .edit(&json!([{"retarget":"layer::up","target":"host::alt","key":"$entry"}]))
        .unwrap();
    let moved = reopened(&moved);
    assert_eq!(call(&moved, "host::alt", &[]), 5);
    assert_eq!(origin(&moved, "layer::up"), origin(&added, "layer::up"));
}

#[test]
fn a_conflict_points_into_the_draft_when_the_call_has_moved() {
    let base = compile(&[file("shapes", SHAPES, false)]);
    let text = SHAPES.replace(
        "fn scored",
        "fn Row.score(self:Row)->i32 { 5 }\n  fn scored",
    );
    let error = derive(&base, &[file("shapes", &text, false)], json!([]))
        .err()
        .unwrap();
    assert!(error.contains("fn scored，shapes.fox:10:29"), "{error}");
    let extra = json!([{"revise":"shapes::double","body":"{ x * 3 }"}]);
    let error = derive(&base, &[file("shapes", &text, false)], extra)
        .err()
        .unwrap();
    assert!(error.contains("fn scored，shapes.fox:10:29"), "{error}");
}

#[test]
fn a_labelled_call_with_a_new_meaning_is_not_taken_over_by_a_new_patch() {
    let text = SHAPES.replace(
        "{ row.score() }\nfn total",
        "{ #spot row.score() }\nfn total",
    );
    let files = vec![file("shapes", &text, false)];
    let base = compile(&files);
    let mut upstream = files.clone();
    upstream[0].text = text.replace("{ #spot row.score() }", "{ 0 + #spot row.score() }")
        + "fn Row.score(self:Row)->i32 { 5 }\n";
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        "module tip : sim\npatch up on shapes.scored at #spot { map(v) { v+1 } }\n",
        true,
    ));
    let row = [json!({"n":1})];
    assert_eq!(call(&apply(&base, &mine), "shapes::scored", &row), 12);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(error.contains("tip::up"), "{error}");
    }
    // 宿主改写后仍是同一次调用时，补丁照常合并。
    upstream[0].text = text.replace("{ #spot row.score() }", "{ 0 + #spot row.score() }")
        + "fn Row.rank(self:Row)->i32 { 5 }\n";
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "shapes::scored", &row), 12);
    }
}

#[test]
fn a_node_number_is_checked_when_only_an_added_method_was_moved() {
    let text = "module quote : sim
struct Row { n:i32 }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { 10*inc(1)+inc(2) }
";
    let method = "fn Row.zero()->i32 { 0 }\n";
    let first = compile(&[file("quote", text, false)]);
    let files = vec![file("quote", &format!("{text}{method}"), false)];
    let base = apply(&first, &files);
    let node = base.inspect("quote::inc").unwrap()["uses"][1]["key"]
        .as_str()
        .unwrap()[1..]
        .to_owned();
    let upstream = [file(
        "quote",
        &text.replace("fn read", &format!("{method}fn read")),
        false,
    )];
    let current = apply(&base, &upstream);
    assert_eq!(current.version(), base.version());
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        &format!(
            "module tip : sim\npatch p on quote.read at node {node} {{ replace(n) {{ 9 }} }}\n"
        ),
        true,
    ));
    assert_eq!(call(&apply(&base, &mine), "quote::read", &[]), 29);
    let error = merged(&base, &current, &mine).err().unwrap();
    assert!(error.contains("tip::p 原来选中 quote.fox:4:28"), "{error}");
    // 草稿还缺一个要由附加编辑提供的模块，暂时不能派生，位置仍须核对。
    mine[1].text += "fn other()->i32 { tax.one() }\n";
    let error = current.merge_project(&base, &mine).unwrap_err();
    assert!(error.contains("tip::p 原来选中 quote.fox:4:28"), "{error}");
    let column = text.lines().nth(3).unwrap().find("inc(2)").unwrap() + 1;
    mine[1].text = mine[1]
        .text
        .replace(&format!("node {node}"), &format!("@4:{column}"));
    assert!(current.merge_project(&base, &mine).is_err());
    mine[1].text = mine[1].text.replace(&format!("@4:{column}"), "call inc[2]");
    let files = current.merge_project(&base, &mine).unwrap();
    let tax = json!([{"add":"module tax : sim\nfn one()->i32 { 1 }"}]);
    let next = derive(&current, &files, tax).unwrap();
    assert_eq!(call(&next, "quote::read", &[]), 29);
}

#[test]
fn a_new_call_is_compared_when_the_other_side_only_changes_a_receiver() {
    let text = "module m : sim
struct A { n:i32=1 }
struct B { n:i32=2 }
fn B.f(self:B)->i32 { 99 }
fn A.g(self:A)->i32 { 1 }
fn B.g(self:B)->i32 { 2 }
fn read()->i32 { let x=A{}; x.n }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let upstream = [file("m", &text.replace("let x=A{}", "let x=B{}"), false)];
    for (called, method, expected) in [
        ("x.f()", "fn A.f(self:A)->i32 { 42 }\n", 42),
        ("x.g()", "", 1),
    ] {
        let mine = [file(
            "m",
            &(text.replace("x.n }", &format!("{called} }}")) + method),
            false,
        )];
        assert_eq!(call(&apply(&base, &mine), "m::read", &[]), expected);
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            assert!(error.contains("m::A") && error.contains("m::B"), "{error}");
        }
    }
}

#[test]
fn a_new_patch_keeps_the_host_variable_its_author_captured() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn inc(n:i32)->i32 { n+1 }
fn Row.read(self:Row,x:i32)->i32 { #spot inc(1) }
";
    let files = vec![file("m", text, false)];
    let base = compile(&files);
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        "module tip : sim\npatch p on m.Row.read at #spot { around(v) { next(v)+host.x } }\n",
        true,
    ));
    let args = [json!({"n":1}), json!(3)];
    assert_eq!(call(&apply(&base, &mine), "m::Row.read", &args), 5);
    // 草稿新写补丁，或者只在已有补丁里新加一处引用。
    let mut earlier = mine.clone();
    earlier[1].text = earlier[1].text.replace("+host.x", "+1");
    for base in [base, compile(&earlier)] {
        captured(&files, &mine, &base);
    }
}

fn captured(files: &[SourceFile], mine: &[SourceFile], base: &Release) {
    let text = &files[0].text;
    let args = [json!({"n":1}), json!(3)];
    for (inserted, kept) in [("let x=100; ", false), ("let y=100; ", true)] {
        let mut upstream = base.project_files().unwrap();
        upstream[0].text =
            text.replace("#spot", &format!("{inserted}#spot")) + "fn Row.zero()->i32 { 0 }\n";
        for (left, right) in [(&upstream[..], mine), (mine, &upstream[..])] {
            let result = merged(base, &apply(base, left), right);
            if kept {
                assert_eq!(call(&result.unwrap(), "m::Row.read", &args), 5);
            } else {
                let error = result.err().unwrap();
                assert!(
                    error.contains("host.x") || error.contains("tip::p"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn a_withdrawn_patch_is_not_part_of_the_suggested_choices() {
    let mut files = vec![file(
        "m",
        "module m : sim\nstruct Row { n:i32=1 }\nfn read()->i32 { Row{}.n }\n",
        false,
    )];
    for name in ["a", "b", "c"] {
        files.push(file(
            name,
            &format!("module {name} : sim\npatch up on m.Row.n {{ map(v) {{ v+1 }} }}\n"),
            true,
        ));
    }
    let base = compile(&files);
    let mut draft = files[..3].to_vec();
    draft[0].text += "fn Row.n(self:Row)->i32 { self.n }\n";
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let choices = report["combinations"][0]["choices"].as_array().unwrap();
    let clauses = choices
        .iter()
        .map(|item| item["clause"].clone())
        .collect::<Vec<_>>();
    assert_eq!(clauses, ["a::up", "b::up"], "{error}");
    let operations = choices
        .iter()
        .map(|item| json!({"retarget":item["clause"],"target":item["owner"],"key":item["key"]}))
        .collect::<Vec<_>>();
    let next = reopened(&derive(&base, &draft, json!(operations)).unwrap());
    assert_eq!(call(&next, "m::read", &[]), 3);
}

#[test]
fn new_uses_of_locals_and_fields_keep_what_their_author_saw() {
    let text = "module m : sim
struct A { n:i32=1 }
struct B { n:i32=2 }
fn read(x:i32)->i32 { let a=A{}; 10+0 }
fn sample()->i32 { read(5) }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let edited = |changes: &[(&str, &str)]| {
        let mut text = text.to_owned();
        for (from, to) in changes {
            assert_eq!(text.matches(from).count(), 1, "{from}");
            text = text.replace(from, to);
        }
        [file("m", &text, false)]
    };
    let method = ("fn sample", "fn A.zero()->i32 { 0 }\nfn sample");
    for (upstream, mine, expected) in [
        // 上游在前面加了同名的局部变量，草稿新写的 x 会改指它。
        (
            edited(&[method, ("let a=A{};", "let a=A{}; let x=100;")]),
            edited(&[("+0", "+x")]),
            Err("局部变量"),
        ),
        // 上游换了接收者的类型，草稿新写的读取会改读另一个字段。
        (
            edited(&[method, ("a=A{}", "a=B{}")]),
            edited(&[("+0", "+a.n")]),
            Err("m::A"),
        ),
        // 无关的局部变量，或者只是换了初值，不影响合并。
        (
            edited(&[method, ("let a=A{};", "let a=A{}; let y=100;")]),
            edited(&[("+0", "+x")]),
            Ok(15),
        ),
        (
            edited(&[method, ("a=A{}", "a=A{n:7}")]),
            edited(&[("+0", "+a.n")]),
            Ok(17),
        ),
    ] {
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let result = merged(&base, &apply(&base, left), right);
            match expected {
                Ok(value) => assert_eq!(call(&result.unwrap(), "m::sample", &[]), value),
                Err(part) => {
                    let error = result.err().unwrap();
                    assert!(
                        error.contains(part) && error.contains("m.fox:4:"),
                        "{error}"
                    );
                }
            }
        }
    }
}

#[test]
fn reading_a_function_field_and_calling_it_are_different_uses() {
    let text = SHAPES.replace("{ rule.apply(7) }", "{ let y=rule.apply; 0 }");
    let files = [file("shapes", &text, false)];
    let base = compile(&files);
    let mine = [file(
        "shapes",
        &text.replace("{ let y=rule.apply; 0 }", "{ let y=rule.apply(7); y }"),
        false,
    )];
    let upstream = [file(
        "shapes",
        &(mine[0].text.clone() + "fn Rule.apply(self:Rule,x:i32)->i32 { x }\n"),
        false,
    )];
    let results = [&mine, &upstream].map(|files| call(&apply(&base, files), "shapes::sample", &[]));
    assert_eq!(results, [json!(161614), json!(161607)]);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("shapes::Rule.#member.apply") && error.contains("shapes::Rule.apply"),
            "{error}"
        );
    }
}

#[test]
fn a_new_interface_call_keeps_the_implementation_its_author_saw() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct A { n:i32=0 }
struct B { n:i32=0 }
impl Score for A { fn score(self)->i32 { 1 } }
impl Score for B { fn score(self)->i32 { 2 } }
fn read()->i32 { let x=A{}; x.n }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let mine = [file(
        "m",
        &(text.replace("x.n }", "x.score() }") + "fn A.zero()->i32 { 0 }\n"),
        false,
    )];
    assert_eq!(call(&apply(&base, &mine), "m::read", &[]), 1);
    let upstream = [file("m", &text.replace("x=A{}", "x=B{}"), false)];
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(error.contains("m::A") && error.contains("m::B"), "{error}");
    }
    let upstream = [file("m", &text.replace("x=A{}", "x=A{n:3}"), false)];
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "m::read", &[]), 1);
    }
}

#[test]
fn conflicts_on_names_outside_ascii_can_be_described() {
    let text = "module m : sim\nstruct A { n:i32=1 }\nfn read(甲:i32)->i32 { let a=A{}; 10+0 }\n";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let mine = [file("m", &text.replace("+0", "+甲"), false)];
    let method = "fn A.zero()->i32 { 0 }\n";
    let upstream = [file(
        "m",
        &(text.replace("let a=A{};", "let a=A{}; let 甲=100;") + method),
        false,
    )];
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("m.fox:3:9") && error.contains("m.fox:3:38"),
            "{error}"
        );
    }
}

#[test]
fn an_explicit_field_patch_is_offered_with_its_explicit_address() {
    let files = vec![
        file(
            "rates",
            "module rates : sim\nfn base(n:i32)->i32 { n+1 }\nstruct Line { price:i32=#cost base(4) }\n\
             fn read()->i32 { Line{}.price }\n",
            false,
        ),
        file(
            "bonus",
            "module bonus : sim\npatch tip on rates.Line.#member.price at #cost { map(v) { v*2 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    // 地址已经写明，单独新增方法不影响它。
    let mut draft = files.clone();
    draft[0].text += "fn Line.price(self:Line)->i32 { #cost base(9) }\n";
    let next = apply(&base, &draft);
    unchanged(&base, &next);
    assert_eq!(origin(&base, "bonus::tip"), origin(&next, "bonus::tip"));
    assert_eq!(call(&next, "rates::read", &[]), 10);
    draft[0].text = draft[0]
        .text
        .replace("#cost base(4)", "#fresh base(5)")
        .replace("#cost base(9)", "#fresh base(9)");
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let candidate = &report["selectors"][0]["candidates"][0];
    assert_eq!(candidate["valid"], true, "{error}");
    assert_eq!(
        candidate["operation"]["target"],
        "rates::Line.#member.price"
    );
    let next = derive(&base, &draft, json!([candidate["operation"]])).unwrap();
    assert_eq!(call(&next, "rates::read", &[]), 12);
}

#[test]
fn a_historic_target_is_not_renamed_after_its_module_was_reissued() {
    let files = vec![
        file("host", "module host : sim\nfn alt()->i32 { 1 }\n", false),
        file("data", "module data : sim\nstruct Row { n:i32=1 }\n", true),
        file(
            "layer",
            "module layer : sim\npatch up on data.Row.n { map(v) { v+1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let moved = reopened(
        &base
            .edit(&json!([{"retarget":"layer::up","target":"host::alt","key":"$entry"}]))
            .unwrap(),
    );
    let target = |r: &Release| r.inspect("layer::up").unwrap()["introducedTarget"]["owner"].clone();
    let mut draft = moved.project_files().unwrap();
    draft[1].text += "fn Row.n(self:Row)->i32 { self.n }\n";
    // 追加方法时字段还是原来那一个。重交模块后则是另一个字段。
    assert_eq!(target(&apply(&moved, &draft)), "data::Row.#member.n");
    let again = reopened(&derive(&moved, &draft, json!([{"remove":"data"}])).unwrap());
    assert_eq!(target(&again), "data::Row.n");
}

#[test]
fn a_node_number_is_compared_with_the_whole_expression() {
    let text = "module quote : sim
struct Row { n:i32 }
fn read()->i32 { 1+2+3+4 }
fn keep()->i32 { 0 }
";
    let method = "fn Row.zero()->i32 { 0 }\n";
    let first = compile(&[file("quote", text, false)]);
    let files = vec![file("quote", &format!("{text}{method}"), false)];
    let base = apply(&first, &files);
    let upstream = [file(
        "quote",
        &text.replace("fn read", &format!("{method}fn read")),
        false,
    )];
    let current = apply(&base, &upstream);
    let root = base.inspect("quote::read").unwrap()["sites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|site| site["op"]["binary"].is_object())
        .map(|site| site["key"].as_str().unwrap()[1..].parse::<u32>().unwrap())
        .max()
        .unwrap();
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        &format!("module tip : sim\npatch p on quote.read at node {root} {{ map(v) {{ v*2 }} }}\n"),
        true,
    ));
    assert_eq!(call(&apply(&base, &mine), "quote::read", &[]), 20);
    let error = merged(&base, &current, &mine).err().unwrap();
    assert!(error.contains("tip::p"), "{error}");
}

#[test]
fn a_call_rewritten_by_both_sides_needs_agreement_in_either_order() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=3 }
impl Score for Row { fn score(self)->i32 { self.n } }
fn read(x:Row,y:Row)->i32 { x.score() }
fn other()->i32 { 1 }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let changed = text.replace("x.score()", "y.score()");
    let first = [file(
        "m",
        &(changed.clone() + "fn Row.score(self:Row)->i32 { 42 }\n"),
        false,
    )];
    let second = [file("m", &changed.replace("{ 1 }", "{ 2 }"), false)];
    for (left, right) in [(&first, &second), (&second, &first)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("m::Score.score") && error.contains("m::Row.score"),
            "{error}"
        );
    }
}

#[test]
fn a_changed_fallback_is_offered_apart_from_the_method_of_its_name() {
    let files = vec![
        file(
            "cart",
            "module cart : sim\nfn level(n:i32)->i32 { n }\nenum Kind { Value(i32) }\n\
             extend Kind { Extra(n:i32) else Kind.Value(#old level(n)) }\n",
            false,
        ),
        file(
            "view",
            "module view : sim\nuse cart.*\n\
             fn read()->i32 { match Kind.Extra(2) { Kind.Value(n) => n } }\n",
            true,
        ),
        file(
            "tip",
            "module tip : sim\npatch up on cart.Kind.Extra at #old { map(v) { v+1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[0].text += "fn Kind.Extra(self:Kind)->i32 { #old level(9) }\n";
    // 变体在查找中先于方法，补丁的写法不受影响。
    let next = apply(&base, &draft);
    assert_eq!(origin(&base, "tip::up"), origin(&next, "tip::up"));
    assert_eq!(
        next.inspect("tip::up").unwrap()["editableTarget"]["owner"],
        "cart::Kind.#member.Extra"
    );
    draft[0].text = draft[0].text.replace("#old", "#fresh");
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
    let candidate = candidates
        .iter()
        .find(|item| item["valid"] == true)
        .unwrap();
    assert_eq!(candidate["key"], "fresh");
    assert_eq!(candidate["operation"]["target"], "cart::Kind.#member.Extra");
    let next = reopened(&derive(&base, &draft, json!([candidate["operation"]])).unwrap());
    assert_eq!(
        next.inspect("tip::up").unwrap()["editableTarget"]["owner"],
        "cart::Kind.#member.Extra"
    );
}

#[test]
fn a_numeric_label_in_a_method_added_by_the_same_batch_can_be_selected() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn inc(n:i32)->i32 { n+1 }
fn read()->i32 { Row{}.n }
";
    let base = compile(&[file("m", text, false)]);
    let draft = [file(
        "m",
        &format!("{text}fn Row.n(self:Row)->i32 {{ #e995 inc(self.n) }}\n"),
        false,
    )];
    let patch = json!([{"patch":"tip::p","target":"m::Row.n","key":"e995","op":"add","value":10}]);
    let next = reopened(&derive(&base, &draft, patch).unwrap());
    assert_eq!(call(&next, "m::Row.n", &[json!({"n":1})]), 12);
    assert_eq!(call(&next, "m::read", &[]), 1);
}

#[test]
fn an_edit_of_a_registered_callback_is_not_written_into_a_new_method() {
    let text = "module m : sim
struct Action { apply:sim fn(i32)->i32 }
registry Actions:Action
form actionrow for Actions { body:apply }
actionrow record(n:i32)->i32 { 10+0 }
fn read()->i32 { record(1) }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let method = "fn Action.zero()->i32 { 10+0 }\n";
    let upstream = [file(
        "m",
        &text.replace("{ 10+0 }\n", &format!("{{ 20+0 }}\n{method}")),
        false,
    )];
    let mine = [file("m", &text.replace("10+0", "10+5"), false)];
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        retained(&base, &next);
        assert_eq!(call(&next, "m::read", &[]), 25);
        assert_eq!(call(&next, "m::Action.zero", &[]), 10);
    }
}

#[test]
fn modules_that_exchange_paths_are_compared_with_their_own_text() {
    let files = [
        file("a", "module a : sim\nfn read()->i32 { 1 }\n", false),
        file("b", "module b : sim\nfn abcdefg甲()->i32 { 1 }\n", false),
        file("c", "module c : sim\nstruct Row { n:i32 }\n", false),
    ];
    let base = compile(&files);
    let mut swapped = files.to_vec();
    swapped[0].path = "b.fox".into();
    swapped[1].path = "a.fox".into();
    let mut method = files.to_vec();
    method[2].text += "fn Row.make()->i32 { a.read() }\n";
    for (left, right) in [(&swapped, &method), (&method, &swapped)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        retained(&base, &next);
        assert_eq!(call(&next, "c::Row.make", &[]), 1);
    }
}

#[test]
fn a_module_both_sides_reissued_alike_is_not_a_conflict() {
    let files = [
        file(
            "a",
            "module a : sim\nfn k()->i32 { 1 }\nfn read()->i32 { k() }\n",
            false,
        ),
        file("b", "module b : sim\nstruct B { n:i32 }\n", false),
    ];
    let base = compile(&files);
    let mut mine = files.to_vec();
    mine[0].text = files[0].text.replace("k()->i32", "k(n:i32=4)->i32");
    let mut upstream = mine.clone();
    upstream[1].text += "fn B.f()->i32 { 2 }\n";
    let mut other = mine.clone();
    other.push(file(
        "d",
        "module d : sim\nfn total()->i32 { a.read() }\n",
        true,
    ));
    for (left, right) in [(&upstream, &other), (&other, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "d::total", &[]), 1);
        assert_eq!(call(&next, "b::B.f", &[]), 2);
    }
}

#[test]
fn a_call_with_changed_arguments_is_not_an_inherited_use() {
    let files = [file("shapes", SHAPES, false)];
    let base = compile(&files);
    let changed = SHAPES.replace("rule.apply(7)", "rule.apply(8)");
    let first = [file(
        "shapes",
        &(changed.clone() + "fn Rule.apply(self:Rule,x:i32)->i32 { x }\n"),
        false,
    )];
    let second = [file("shapes", &changed.replace("x * 2", "x * 3"), false)];
    for (left, right) in [(&first, &second), (&second, &first)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("shapes::Rule.#member.apply") && error.contains("shapes::Rule.apply"),
            "{error}"
        );
    }
}

#[test]
fn patches_follow_their_host_when_its_file_is_moved() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn inc(n:i32)->i32 { n+1 }
fn Row.read(self:Row,x:i32)->i32 { #spot inc(1) }
";
    let short = file("b", "module b : sim\nfn f()->i32 { 0 }\n", false);
    let files = vec![file("m", text, false), short];
    let base = compile(&files);
    let args = [json!({"n":1}), json!(3)];
    let with = |patch: &str| {
        let mut files = files.clone();
        files.push(file(
            "tip",
            &format!("module tip : sim\npatch up on m.Row.read {patch}\n"),
            true,
        ));
        files
    };
    let mut renamed = files.clone();
    renamed[0].path = "lib/m.fox".into();
    let mut swapped = files.clone();
    (swapped[0].path, swapped[1].path) = ("b.fox".into(), "m.fox".into());
    for moved in [&renamed, &swapped] {
        for (patch, expected) in [
            ("at call inc { map(v) { v+1 } }", 3),
            ("at #spot { around(v) { next(v)+host.x } }", 5),
        ] {
            let mine = with(patch);
            for (left, right) in [(moved, &mine), (&mine, moved)] {
                let next = merged(&base, &apply(&base, left), right).unwrap();
                retained(&base, &next);
                assert_eq!(call(&next, "m::Row.read", &args), expected);
            }
        }
        // 宿主改名的同时又遮住了变量，仍能给出各自原文中的位置。
        let mut upstream = moved.clone();
        upstream[0].text = text.replace("#spot", "let x=100; #spot");
        let mine = with("at #spot { around(v) { next(v)+host.x } }");
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            assert!(
                error.contains("host.x") || error.contains("tip::up"),
                "{error}"
            );
        }
    }
}

#[test]
fn a_method_on_an_imported_type_only_takes_the_address() {
    let text = "module rates : sim
use data.Line
fn base(n:i32)->i32 { n+1 }
struct Line { price:i32=#cost base(4) }
fn read()->i32 { rates.Line{}.price }
";
    let files = vec![
        file(
            "data",
            "module data : sim\nstruct Line { price:i32=1 }\n",
            false,
        ),
        file("rates", text, false),
        file(
            "bonus",
            "module bonus : sim\npatch tip on rates.Line.price at #cost { map(v) { v*2 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    assert_eq!(call(&base, "rates::read", &[]), 10);
    let method = "fn Line.price(self:Line)->i32 { #cost base(9) }\n";
    let mut draft = files.clone();
    draft[1].text += method;
    // 方法属于 data.Line，补丁的写法仍指本模块的字段。
    let next = apply(&base, &draft);
    assert_eq!(origin(&base, "bonus::tip"), origin(&next, "bonus::tip"));
    assert_eq!(call(&next, "rates::read", &[]), 10);
    draft[1].text = draft[1]
        .text
        .replace("#cost", "#fresh")
        .replace("base(4)", "base(5)");
    let error = derive(&base, &draft, json!([])).err().unwrap();
    let report: Value = serde_json::from_str(&error).unwrap();
    let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
    let candidate = candidates
        .iter()
        .find(|item| item["valid"] == true)
        .unwrap();
    assert_eq!(
        candidate["operation"]["target"],
        "rates::Line.#member.price"
    );
    let next = derive(&base, &draft, json!([candidate["operation"]])).unwrap();
    assert_eq!(call(&next, "rates::read", &[]), 12);
}

#[test]
fn moving_an_added_method_does_not_conflict_with_a_patch_on_it() {
    let text = "module m : sim
struct Row { n:i32=1 }
fn inc(n:i32)->i32 { n+1 }
fn other()->i32 { 0 }
";
    let method = "fn Row.read(self:Row)->i32 { inc(1) }\n";
    let first = compile(&[file("m", text, false)]);
    let files = vec![file("m", &format!("{text}{method}"), false)];
    let base = apply(&first, &files);
    let upstream = [file(
        "m",
        &text.replace(
            "fn inc",
            &format!("{method}fn Row.zero()->i32 {{ 0 }}\nfn inc"),
        ),
        false,
    )];
    for patch in ["at call inc { map(v) { v+1 } }", "{ map(v) { v+1 } }"] {
        let mut mine = files.clone();
        mine.push(file(
            "tip",
            &format!("module tip : sim\npatch up on m.Row.read {patch}\n"),
            true,
        ));
        for (left, right) in [(&upstream[..], &mine[..]), (&mine[..], &upstream[..])] {
            let next = merged(&base, &apply(&base, left), right).unwrap();
            retained(&base, &next);
            assert_eq!(call(&next, "m::Row.read", &[json!({"n":1})]), 3);
        }
    }
}

#[test]
fn reports_in_either_direction_keep_the_field_apart_from_the_method() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn read()->i32 { Row{}.n }\n";
    let base = compile(&[file("m", text, false)]);
    let next = apply(
        &base,
        &[file(
            "m",
            &format!("{text}fn Row.n(self:Row)->i32 {{ self.n }}\n"),
            false,
        )],
    );
    let forward = base.changed_revisions(&next).unwrap();
    assert_eq!(forward.keys().collect::<Vec<_>>(), ["m::Row.n"]);
    assert!(forward["m::Row.n"]["before"].is_null());
    let backward = next.changed_revisions(&base).unwrap();
    assert_eq!(backward.keys().collect::<Vec<_>>(), ["m::#method.Row.n"]);
    assert!(backward["m::#method.Row.n"]["after"].is_null());
    let impact = next.impact(&base);
    assert_eq!(impact["removed"], json!(["m::Row.n"]));
    assert_eq!(
        impact["members"],
        json!({"added":[],"removed":[],"changed":[]})
    );
    assert_eq!(impact["reintroduced"], json!([]));
    assert_eq!(impact["affected"], json!(["m::#method.Row.n"]));
}

#[test]
fn builtin_operations_and_methods_of_the_same_name_are_told_apart() {
    let text = "module m : sim
struct A { n:i32=1 }
fn read()->i32 { let x=[1]; 7 }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let upstream = [file(
        "m",
        &(text.replace("let x=[1]", "let x=A{}") + "fn A.clone(self:A)->[i32] { [42] }\n"),
        false,
    )];
    let mine = [file("m", &text.replace("; 7 }", "; x.clone()[0] }"), false)];
    assert_eq!(call(&apply(&base, &mine), "m::read", &[]), 1);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(error.contains("[i32]") && error.contains("m::A"), "{error}");
    }
}

#[test]
fn withdrawing_a_field_and_its_method_reports_both() {
    let files = vec![
        file("host", "module host : sim\nfn unit()->i32 { 1 }\n", false),
        file("data", "module data : sim\nstruct Row { n:i32=1 }\n", true),
    ];
    let mut added = files.clone();
    added[1].text += "fn Row.n(self:Row)->i32 { self.n }\n";
    let full = apply(&compile(&files), &added);
    let rest = full.remove(&["data"]).unwrap();
    let changed = full.changed_revisions(&rest).unwrap();
    for name in ["data::Row", "data::Row.n", "data::Row.#member.n"] {
        assert!(
            changed[name]["before"].is_object() && changed[name]["after"].is_null(),
            "{name}"
        );
    }
    assert_eq!(
        full.impact(&rest)["members"]["removed"],
        json!(["data::Row.#member.n"])
    );
}

#[test]
fn a_conflict_in_a_registered_callback_points_into_the_draft() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=3 }
impl Score for Row { fn score(self)->i32 { self.n } }
struct Action { apply:sim fn(i32)->i32 }
registry Actions:Action
form actionrow for Actions { body:apply }
actionrow record(n:i32)->i32 { Row{}.score() }
";
    let base = compile(&[file("m", text, false)]);
    let draft = text.replace(
        "actionrow record",
        "fn Row.score(self:Row)->i32 { 5 }\nactionrow record",
    );
    let error = derive(&base, &[file("m", &draft, false)], json!([]))
        .err()
        .unwrap();
    assert!(error.contains("m.fox:9:32"), "{error}");
}

#[test]
fn a_new_patch_on_a_registry_entry_keeps_its_registry() {
    let files = [
        file("a", "module a : sim\nfn unit()->i32 { 1 }\n", false),
        file(
            "b",
            "module b : sim\nstruct Row { n:i32 }\nregistry Stock:i32\ndefine Stock.item = 2\n\
             fn read()->i32 { Stock[Stock.item] }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let mut upstream = files.to_vec();
    upstream[0].text += "registry Stock:i32\ndefine Stock.item = 7\n";
    upstream[1].text += "fn Row.zero()->i32 { 0 }\n";
    let mut mine = files.to_vec();
    mine.push(file(
        "tip",
        "module tip : sim\nuse a.*\nuse b.*\npatch up on Stock.item { map(v) { v+1 } }\n",
        true,
    ));
    assert_eq!(call(&apply(&base, &mine), "b::read", &[]), 3);
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(error.contains("a::") && error.contains("b::"), "{error}");
    }
    // 只在前面多出声明时，同一条登记仍然对应。
    let mut upstream = files.to_vec();
    upstream[1].text = files[1]
        .text
        .replace("registry", "fn Row.zero()->i32 { 0 }\nregistry");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "b::read", &[]), 3);
    }
}

#[test]
fn builtin_members_and_indexing_follow_the_type_their_author_saw() {
    let text = "module m : sim
registry Stock:i32
define Stock.item = 2
struct Row { name:Text }
fn read()->Text { let x=Stock.item; \"\" }
fn list()->i32 { let x=[1,2]; 0 }
fn half()->[i64] { [9] }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let method = "fn Row.zero()->i32 { 0 }\n";
    for (from, to, used, place, name, value) in [
        (
            "x=Stock.item",
            "x=Row{name:\"row\"}",
            "; x.name }",
            "; \"\" }",
            "m::read",
            json!("item"),
        ),
        (
            "x=[1,2]",
            "x=[1,2,3]",
            "; x[1] }",
            "; 0 }",
            "m::list",
            json!(2),
        ),
    ] {
        let mine = [file("m", &text.replace(place, used), false)];
        assert_eq!(call(&apply(&base, &mine), name, &[]), value);
        let upstream = [file("m", &(text.replace(from, to) + method), false)];
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let result = merged(&base, &apply(&base, left), right);
            if name == "m::list" {
                // 类型没有变，两侧的修改都保留。
                assert_eq!(call(&result.unwrap(), name, &[]), value);
            } else {
                let error = result.err().unwrap();
                assert!(
                    error.contains("Id<m::Stock>") && error.contains("m::Row"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn a_patch_on_a_local_does_not_depend_on_internal_numbers() {
    let files = vec![file(
        "m",
        "module m : sim\nstruct Row { n:i32=1 }\nfn unit()->i32 { 1 }\n",
        false,
    )];
    let base = compile(&files);
    let mut mine = files.clone();
    mine[0].text += "fn Row.read(self:Row)->i32 { let x=1; #spot x }\n";
    mine.push(file(
        "tip",
        "module tip : sim\npatch up on m.Row.read at #spot { map(v) { v+1 } }\n",
        true,
    ));
    let mut upstream = files.clone();
    upstream[0].text = files[0]
        .text
        .replace("fn unit", "fn Row.zero()->i32 { let y=0; y }\nfn unit");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "m::Row.read", &[json!({"n":1})]), 2);
    }
    // 选中的局部变量若被另一侧新加的同名变量遮住，仍须确认。
    let earlier = compile(&mine[..1]);
    let mut upstream = mine[..1].to_vec();
    upstream[0].text =
        mine[0].text.replace("#spot x", "let x=5; #spot x") + "fn Row.zero()->i32 { 0 }\n";
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&earlier, &apply(&earlier, left), right)
            .err()
            .unwrap();
        assert!(error.contains("tip::up"), "{error}");
    }
}

#[test]
fn an_explicit_target_cannot_be_chosen_again() {
    let files = vec![
        file("m", "module m : sim\nstruct Row { n:i32=1 }\n", false),
        file(
            "tip",
            "module tip : sim\npatch up on m.Row.#member.n { map(v) { v+1 } }\n",
            true,
        ),
    ];
    let base = compile(&files);
    let mut draft = files.clone();
    draft[1].text += "fn m.Row.n(self:m.Row)->i32 { 42 }\n";
    let next = apply(&base, &draft);
    assert_eq!(
        next.inspect("tip::up").unwrap()["explicitlyRetargeted"],
        false
    );
    let same = json!([{"retarget":"tip::up","target":"m::Row.n","key":"$entry"}]);
    let error = derive(&base, &draft, same).err().unwrap();
    assert!(error.contains("目标未改变"), "{error}");
}

#[test]
fn members_of_a_replaced_receiver_need_confirmation() {
    let text = "module m : sim
interface Score { fn score(self)->i32 }
struct A { n:i32=1, k:i32=10 }
struct B { n:i32=2, k:i32=20 }
impl Score for A { fn score(self)->i32 { 1 } }
impl Score for B { fn score(self)->i32 { 2 } }
fn total<T: Score>(x:T)->i32 { x.score() }
fn plain<T>(x:T)->i32 { 0 }
fn read()->i32 { A{}.n }
fn pass()->i32 { plain(A{}) }
";
    let files = [file("m", text, false)];
    let base = compile(&files);
    let method = "fn A.zero()->i32 { 0 }\n";
    for (old, other, mine, name, value) in [
        ("A{}.n", "B{}.n", "A{}.score()", "m::read", 1),
        ("A{}.n", "B{}.n", "A{}.k", "m::read", 10),
        ("plain(A{})", "plain(B{})", "total(A{})", "m::pass", 1),
    ] {
        let upstream = [file("m", &text.replace(old, other), false)];
        let mine = [file("m", &(text.replace(old, mine) + method), false)];
        assert_eq!(call(&apply(&base, &mine), name, &[]), value);
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            assert!(error.contains("m::A") && error.contains("m::B"), "{error}");
        }
    }
}

#[test]
fn a_label_in_an_extension_field_is_found_in_its_own_module() {
    let ext = "module ext : sim
use data.*
fn inc(n:i32)->i32 { n+1 }
fn twice(n:i32)->i32 { n*2 }
extend Row { fee:i32=#spot inc(4) }
fn read()->i32 { Row{}.fee }
";
    let files = vec![
        file("data", "module data : sim\nstruct Row { n:i32=1 }\n", false),
        file("ext", ext, true),
    ];
    let base = compile(&files);
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        "module tip : sim\npatch up on data.Row.fee at #spot { map(v) { v+10 } }\n",
        true,
    ));
    assert_eq!(call(&apply(&base, &mine), "ext::read", &[]), 15);
    for (call_, kept) in [("twice(4)", false), ("inc(4)", true)] {
        let mut upstream = files.clone();
        upstream[1].text =
            ext.replace("#spot inc(4)", &format!("#spot {call_}")) + "fn Row.zero()->i32 { 0 }\n";
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let result = merged(&base, &apply(&base, left), right);
            if kept {
                assert_eq!(call(&result.unwrap(), "ext::read", &[]), 15);
            } else {
                let error = result.err().unwrap();
                assert!(error.contains("tip::up"), "{error}");
            }
        }
    }
}

#[test]
fn a_patch_on_an_indirect_call_keeps_the_function_it_was_written_for() {
    let text = "module calls : sim
fn run(f:escaping fn(i32)->i32,g:escaping fn(i32)->i32,n:i32)->i32 { let source=f; let cb=source; #spot cb(n) }
fn value(n:i32)->i32 { run(fn(x:i32){x*2},fn(x:i32){x+10},n) }
";
    let files = vec![file("calls", text, false)];
    let base = compile(&files);
    let mut mine = files.clone();
    mine.push(file(
        "tip",
        "module tip : sim\npatch up on calls.run at #spot { map(v) { v+1 } }\n",
        true,
    ));
    let three = [json!(3)];
    assert_eq!(call(&apply(&base, &mine), "calls::value", &three), 7);
    let method = "fn i32.zero(self:i32)->i32 { 0 }\n";
    for (from, to, kept) in [("source=f", "source=g", false), ("x*2", "x*4", true)] {
        let upstream = vec![file("calls", &(text.replace(from, to) + method), false)];
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let result = merged(&base, &apply(&base, left), right);
            if kept {
                assert_eq!(call(&result.unwrap(), "calls::value", &three), 13);
            } else {
                let error = result.err().unwrap();
                assert!(error.contains("tip::up"), "{error}");
            }
        }
    }
}

#[test]
fn a_patch_on_a_closure_call_does_not_depend_on_publication_order() {
    let files = vec![file(
        "m",
        "module m : sim\nstruct Row { n:i32=1 }\nfn unit()->i32 { 1 }\n",
        false,
    )];
    let base = compile(&files);
    let mut mine = files.clone();
    mine[0].text += "fn Row.read(self:Row)->i32 { let cb=fn(x:i32){x*2}; let other=fn(x:i32){x*9}; #spot cb(1) }\n";
    mine.push(file(
        "tip",
        "module tip : sim\npatch up on m.Row.read at #spot { map(v) { v+1 } }\n",
        true,
    ));
    let mut upstream = files.clone();
    upstream[0].text = files[0]
        .text
        .replace("fn unit", "fn Row.zero()->i32 { 0 }\nfn unit");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "m::Row.read", &[json!({"n":1})]), 3);
    }
    // 重名的局部变量在两边编号不同。按原文位置对应，仍是补丁选中的那一个。
    for (from, to) in [
        ("#spot cb", "let cb=other; #spot cb"),
        (
            "{ let cb=fn(x:i32){x*2}; let other",
            "{ let cb=self.n; let cb=fn(x:i32){x*cb}; let other",
        ),
        (
            "#spot cb(1)",
            "let run=fn(){ let cb=other; #spot cb(1) }; run()",
        ),
        ("#spot cb(1)", "match (cb,other) { (cb,_) => #spot cb(1) }"),
        // 带标签的匿名函数以标签为键，仍按写下的位置对应，外层函数里的也一样。
        ("let cb=fn", "let cb=#maker fn"),
        (
            "let cb=fn(x:i32){x*2}; let other=fn(x:i32){x*9}; #spot cb(1)",
            "let cb=#maker fn(x:i32){x*2}; let run=fn(){ #spot cb(1) }; run()",
        ),
    ] {
        // 同一模块里有关闭的补丁时，执行图和完整的定义分开存放。
        for idle in ["", "patch idle when false on unit { map(v) { v } }\n"] {
            let with = |files: &[SourceFile]| {
                let mut files = files.to_vec();
                let unit = "fn unit()->i32 { 1 }\n";
                files[0].text = files[0].text.replace(unit, &format!("{unit}{idle}"));
                files
            };
            let mut mine = mine.clone();
            assert_eq!(mine[0].text.matches(from).count(), 1, "{from}");
            mine[0].text = mine[0].text.replace(from, to);
            let [files, upstream, mine] = [&files, &upstream, &mine].map(|files| with(files));
            let base = compile(&files);
            let expected = call(&compile(&mine), "m::Row.read", &[json!({"n":1})]);
            for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
                let next = merged(&base, &apply(&base, left), right).unwrap();
                assert_eq!(
                    call(&next, "m::Row.read", &[json!({"n":1})]),
                    expected,
                    "{to} {idle}"
                );
            }
        }
    }
    // 换成同一函数里的另一个匿名函数，就不再是补丁当初选中的调用。
    let earlier = compile(&mine[..1]);
    let mut upstream = mine[..1].to_vec();
    upstream[0].text =
        mine[0].text.replace("; #spot", "; let cb=other; #spot") + "fn Row.zero()->i32 { 0 }\n";
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let error = merged(&earlier, &apply(&earlier, left), right)
            .err()
            .unwrap();
        assert!(error.contains("tip::up"), "{error}");
    }
}

#[test]
fn a_duplicate_method_is_reported_where_the_draft_repeats_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn Row.rank(self:Row)->i32 { 1 }\n";
    let base = compile(&[file("m", text, false)]);
    let first = text.replace(
        "fn Row.rank",
        "fn m.Row.rank(self:Row)->i32 { 2 }\nfn Row.rank",
    );
    let last = format!("{text}fn m.Row.rank(self:Row)->i32 {{ 2 }}\n");
    for (draft, expected) in [
        (first, "m.fox:4:1: `Row.rank` 声明了两次"),
        (last, "m.fox:4:1: `m.Row.rank` 声明了两次"),
    ] {
        let error = derive(&base, &[file("m", &draft, false)], json!([]))
            .err()
            .unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn a_patch_on_a_missing_registration_keeps_the_entry_its_author_selected() {
    let rules = include_str!("../../examples/evolving/rules/registry.fox");
    let actions = include_str!("../../examples/evolving/rules/choices.fox");
    let bonus = include_str!("../../examples/evolving/rules/bonus.fox");
    let files = vec![file("rules", rules, false), file("actions", actions, false)];
    let base = compile(&files);
    let mut mine = files.clone();
    mine.push(file(
        "note",
        "module note : sim\npatch keep on actions.present at #choice { around() { next() } }\n",
        true,
    ));
    let method = "\nfn rules.Rule.twice(self:rules.Rule, n:i32)->i32 { self.run(n)*2 }\n";
    let mut upstream = files.clone();
    upstream[1].text += method;
    // 两个登记项都不存在，表达式同为 none，选中的仍是不同的登记项。
    let mut changed = upstream.clone();
    changed[1].text = changed[1]
        .text
        .replace("#choice rules.Rules.bonus?", "#choice rules.Rules.other?");
    assert_ne!(changed[1].text, upstream[1].text);
    for (left, right) in [(&changed, &mine), (&mine, &changed)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(error.contains("note::keep"), "{error}");
    }
    // 只是登记项由无到有，补丁照旧。
    upstream.insert(2, file("more", bonus, false));
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        assert_eq!(call(&next, "actions::present", &[]), 1);
    }
}

#[test]
fn a_name_given_by_its_declaration_is_not_taken_over_by_a_merged_local() {
    let row = "module m : sim\nstruct Row { n:i32=1 }\nfn unit()->i32 { 1 }\n\
               fn Row.read<const N:i32>(self:Row)->i32 { let a=1; 10+0 }\n\
               fn run()->i32 { let r=Row{}; r.read::<3>() }\n";
    let tip = "module tip : sim\npatch up on m.unit { around() { let a=1; 10+0 } }\n";
    let files = vec![file("m", row, false), file("tip", tip, true)];
    let base = compile(&files);
    for (at, local, used, name, expected) in [
        (0, "let N=50", "10+N", "m::run", 13),
        (1, "let next=fn(){ 50 }", "10+next()", "m::unit", 11),
    ] {
        let mut mine = files.clone();
        mine[at].text = mine[at].text.replace("10+0", used);
        assert_eq!(call(&apply(&base, &mine), name, &[]), expected);
        let mut upstream = files.clone();
        upstream[0].text += "fn Row.zero()->i32 { 0 }\n";
        let next = merged(&base, &apply(&base, &upstream), &mine).unwrap();
        assert_eq!(call(&next, name, &[]), expected);
        upstream[at].text = upstream[at]
            .text
            .replace("let a=1;", &format!("let a=1; {local};"));
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            assert!(error.contains("合并冲突"), "{error}");
        }
    }
}

#[test]
fn a_stale_position_does_not_hide_the_call_a_new_method_takes_over() {
    let text = TWO_CALLS.to_owned()
        + "interface Score { fn score(self)->i32 }\n\
           impl Score for Row { fn score(self)->i32 { self.n } }\n\
           fn scored()->i32 { let row=Row{n:3}; row.score() }\n";
    let patch = |site: &str| {
        format!("module tip : sim\npatch change on quote.read at {site} {{ replace(n) {{ 9 }} }}\n")
    };
    let first = compile(&[file("quote", &text, false)]);
    let node = &first.inspect("quote::inc").unwrap()["uses"][1]["key"];
    let node = &node.as_str().unwrap()[1..];
    for site in ["@7:11".to_owned(), format!("node {node}")] {
        let files = vec![
            file("quote", &text, false),
            file("tip", &patch(&site), true),
        ];
        let base = apply(&first, &files);
        assert_eq!(call(&base, "quote::read", &[]), 29);
        let mut draft = files.clone();
        draft[0].text = text.replace("fn read", "fn Row.zero()->i32 { 5 }\n\nfn read");
        let next = derive(&base, &draft, json!([])).unwrap();
        assert_eq!(call(&next, "quote::read", &[]), 29);
        // 补丁沿用归档的目标，要确认的只有被新方法接管的调用。
        draft[0].text = draft[0].text.replace("Row.zero()", "Row.score(self:Row)");
        let error = derive(&base, &draft, json!([])).err().unwrap();
        assert!(
            error.contains("quote::Score.score") && error.contains("quote::Row.score"),
            "{error}"
        );
        assert!(!error.contains("tip.fox"), "{error}");
        // 草稿自身的错误仍按草稿中的位置报告。
        draft[0].text = text.replace(
            "fn read",
            "fn quote.Row.zero()->i32 { 5 }\nfn Row.zero()->i32 { 5 }\nfn read",
        );
        let error = derive(&base, &draft, json!([])).err().unwrap();
        assert!(
            error.contains("quote.fox:6:1: `Row.zero` 声明了两次"),
            "{error}"
        );
    }
}

#[test]
fn a_new_patch_is_not_moved_to_an_identical_call_written_beside_its_own() {
    let text = |body: &str, more: &str| {
        let text = "module m : sim\nstruct Row { n:i32 }\nfn inc(n:i32)->i32 { n+1 }\n";
        file(
            "m",
            &format!("{text}fn read()->i32 {{ {body} }}\n{more}"),
            false,
        )
    };
    let method = "fn Row.zero()->i32 { 0 }\n";
    for (body, upstream, site, expected) in [
        // 文字相同的两次调用分不清哪一次是原来的。
        (
            "inc(1)*10+inc(2)",
            "inc(1); inc(1)*10+inc(2)",
            "call inc[1]",
            None,
        ),
        (
            "10*inc(1)+inc(2)",
            "10*inc(1); 10*inc(1)+inc(2)",
            "@4:21",
            None,
        ),
        // 新写的调用不相同，或者选中的一处另有标签，就没有歧义。
        (
            "inc(1)*10+inc(2)",
            "inc(1)*10+inc(2)+inc(1)",
            "call inc[2]",
            Some(31),
        ),
        (
            "#at inc(1)*10+inc(2)",
            "#x inc(1); #at inc(1)*10+inc(2)",
            "#at",
            Some(93),
        ),
    ] {
        let base = compile(&[text(body, "")]);
        let patch =
            format!("module tip : sim\npatch up on m.read at {site} {{ replace(n) {{ 9 }} }}\n");
        let mine = [text(body, ""), file("tip", &patch, true)];
        let theirs = [text(upstream, method)];
        let result = merged(&base, &apply(&base, &theirs), &mine);
        match expected {
            Some(value) => assert_eq!(call(&result.unwrap(), "m::read", &[]), value, "{upstream}"),
            None => {
                let error = result.err().unwrap();
                assert!(error.contains("tip::up 原来选中 m.fox:4"), "{error}");
            }
        }
    }
}

#[test]
fn a_new_patch_keeps_the_origin_of_the_method_its_selector_names() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn read(r:Row)->i32 { r.n }\n";
    let with = |value: &str| {
        let text = text.replace("{ r.n }", "{ #at r.rank() }");
        let text = format!("{text}fn Row.rank(self:Row)->i32 {{ {value} }}\n");
        vec![file("m", &text, false)]
    };
    let [first, fork] = forked(&[file("m", text, false)], with);
    assert_eq!(origin(&first, "m::read"), origin(&fork, "m::read"));
    for (from, into) in [(&first, &fork), (&fork, &first)] {
        for site in ["call m.Row.rank", "#at"] {
            let mut mine = with("5");
            let patch =
                format!("module tip : sim\npatch up on m.read at {site} {{ map(v) {{ v+1 }} }}\n");
            mine.push(file("tip", &patch, true));
            assert_eq!(call(&apply(from, &mine), "m::read", &[json!({"n":1})]), 6);
            let error = into.merge_project(from, &mine).unwrap_err();
            assert!(
                error.contains("tip::up") && error.contains("m::Row.rank"),
                "{error}"
            );
        }
        // 只包住整个函数时没有用到那个方法。
        let mut mine = with("5");
        mine.push(file(
            "tip",
            "module tip : sim\npatch up on m.read { map(v) { v+1 } }\n",
            true,
        ));
        let next = merged(from, into, &mine).unwrap();
        assert_eq!(call(&next, "m::read", &[json!({"n":1})]), 6);
    }
}

/// 从同一份工程分出两支，各自追加同名方法，再修订成同一份原文。两支的修订次数和节点号
/// 都相同，只有方法的来源不同。
fn forked(files: &[SourceFile], with: impl Fn(&str) -> Vec<SourceFile>) -> [Release; 2] {
    let base = compile(files);
    let forks = ["6", "7"].map(|first| apply(&apply(&base, &with(first)), &with("5")));
    let [a, b] = forks.each_ref().map(|fork| fork.project_files().unwrap());
    assert_eq!(a, b);
    forks
}

#[test]
fn a_patch_on_an_indirect_call_keeps_the_origin_of_the_method_it_reaches() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                struct Pair { a:escaping fn(Row)->i32, b:escaping fn(Row)->i32 }\n\
                struct Preset { a:escaping fn(Row)->i32=keep, b:escaping fn(Row)->i32=keep }\n\
                const FIXED:Pair=Pair{a:keep,b:keep}\nvar held:Pair=Pair{a:keep,b:keep}\n\
                fn keep(r:Row)->i32 { r.n+4 }\nfn read(r:Row)->i32 { r.n }\n";
    let patch = "module tip : sim\npatch up on m.read at #at { map(v) { v+1 } }\n";
    let row = [json!({"n":1})];
    for (body, reached) in [
        ("let cb=Row.rank; #at cb(r)", true),
        ("var cb=Row.rank; cb=Row.rank; #at cb(r)", true),
        ("let cb=fn(x:Row){ x.rank() }; #at cb(r)", true),
        ("let cb=Row.rank; let run=fn(){ #at cb(r) }; run()", true),
        ("match (Row.rank,1) { (cb,_) => #at cb(r) }", true),
        ("match (keep,Row.rank) { (_,cb) => #at cb(r) }", true),
        ("let p=Pair{a:keep,b:Row.rank}; #at p.b(r)", true),
        ("var cb=keep; if r.n==2 { cb=Row.rank }; #at cb(r)", true),
        (
            "let cb=if r.n==2 { Row.rank } else { keep }; #at cb(r)",
            true,
        ),
        // 值写在字段默认值、常量或状态初值里。
        ("let p=Preset{}; #at p.a(r)", true),
        ("let p=Preset{a:keep}; #at p.a(r)", false),
        ("let p=Preset{a:Row.rank}; #at p.b(r)", false),
        ("#at FIXED.b(r)", true),
        ("#at FIXED.a(r)", false),
        ("#at held.b(r)", true),
        // 循环里后面的赋值会影响下一轮。
        (
            "var cb=keep; var v=0; for i in 0..2 { v=#at cb(r); cb=Row.rank }; v",
            true,
        ),
        ("var p=Pair{a:keep,b:keep}; p.a=Row.rank; #at p.a(r)", true),
        ("var cb=keep; let v=#at cb(r); cb=Row.rank; v", false),
        ("var cb=keep; let use=cb; cb=Row.rank; #at use(r)", false),
        // 只构造出来、没有取用的分量不算来源。
        ("match (keep,Row.rank) { (cb,_) => #at cb(r) }", false),
        ("let p=Pair{a:keep,b:Row.rank}; #at p.a(r)", false),
        (
            "match (1,Pair{a:keep,b:Row.rank}) { (_,p) => #at p.a(r) }",
            false,
        ),
        ("var cb=keep; r.rank(); cb=keep; #at cb(r)", false),
        // 同一个函数里别处用到它，不影响补丁选中的调用。
        (
            "let other=Row.rank; other(r); let cb=fn(x:Row){ x.n+4 }; #at cb(r)",
            false,
        ),
    ] {
        let with = |value: &str| {
            let text = text.replace("{ r.n }", &format!("{{ {body} }}"));
            let text = text
                .replace(
                    "a:escaping fn(Row)->i32=keep",
                    "a:escaping fn(Row)->i32=Row.rank",
                )
                .replace("a:keep,b:keep", "a:keep,b:Row.rank");
            let text = format!("{text}fn Row.rank(self:Row)->i32 {{ {value} }}\n");
            vec![file("m", &text, false)]
        };
        let [first, fork] = forked(&[file("m", text, false)], with);
        for (from, into) in [(&first, &fork), (&fork, &first)] {
            let mut mine = with("5");
            mine.push(file("tip", patch, true));
            assert_eq!(call(&apply(from, &mine), "m::read", &row), 6, "{body}");
            if reached {
                let error = into.merge_project(from, &mine).err().expect(body);
                assert!(
                    error.contains("tip::up") && error.contains("m::Row.rank"),
                    "{error}"
                );
            } else {
                let next = merged(from, into, &mine).unwrap();
                assert_eq!(call(&next, "m::read", &row), 6);
            }
        }
    }
}

#[test]
fn a_revised_closure_records_the_origin_of_the_methods_it_calls() {
    let data = "module data : sim\nstruct Row { n:i32=1 }\nfn own()->i32 { 0 }\n";
    let files = [
        file("data", data, false),
        file(
            "reader",
            "module reader : sim\nuse data.*\nfn read()->i32 { 0 }\n",
            false,
        ),
    ];
    let with = |value: &str| {
        let mut files = files.to_vec();
        files[0].text += &format!("fn Row.rank(self:Row)->i32 {{ {value} }}\n");
        files
    };
    let [first, fork] = forked(&files, with);
    // 之后新增的模块引用这个方法时，也要区分两支。
    let text = "module fresh : sim\nuse data.*\nfn go()->i32 { Row{}.rank() }\n";
    let [a, b] = [&first, &fork].map(|release| {
        let next = release.edit(&json!([{"add":text}])).unwrap();
        origin(&reopened(&next), "fresh::go")
    });
    assert_ne!(a, b);
    // 所在模块和别的模块里的匿名函数都一样。
    for name in ["reader::read", "data::own"] {
        let closure = |release: &Release, body: &str| {
            let next = reopened(&release.edit(&json!([{"revise":name,"body":body}])).unwrap());
            assert_eq!(origin(&next, name), origin(release, name));
            let id = next.inspect(name).unwrap()["anonymous"][0].clone();
            let id = id.as_str().unwrap().to_owned();
            (origin(&next, &id), call(&next, name, &[]), next, id)
        };
        let body = "{ let f=fn(r:Row){ r.rank() }; f(Row{}) }";
        let [a, b] = [&first, &fork].map(|release| closure(release, body));
        assert_eq!((&a.1, &b.1), (&json!(5), &json!(5)));
        assert_ne!(a.0, b.0, "{name}");
        // 没有用到追加的方法时，两支写下的是同一个匿名函数。
        let body = "{ let f=fn(r:Row){ r.n }; f(Row{}) }";
        let [c, d] = [&first, &fork].map(|release| closure(release, body));
        assert_eq!(c.0, d.0, "{name}");
        // 之后改匿名函数自己的函数体，或再追加别的方法，都不改变它的来源。
        let (kept, _, next, id) = a;
        let edited = next.edit(&json!([{"revise":id,"body":"{ r.rank()+1 }"}]));
        let edited = reopened(&edited.unwrap());
        let mut files = edited.project_files().unwrap();
        files[0].text += "fn Row.more(self:Row)->i32 { 1 }\n";
        let edited = apply(&edited, &files);
        assert_eq!(call(&edited, name, &[]), 6);
        assert_eq!(origin(&edited, &id), kept);
    }
}

#[test]
fn a_patch_left_without_its_parent_is_offered_the_field_and_not_the_new_method() {
    let rates = "module rates : sim\nfn base(n:i32)->i32 { n+1 }\n\
                 struct Line { price:i32=#cost base(4) }\nfn read()->i32 { Line{}.price }\n";
    let wrap = "module growth : sim\nfn scale(n:i32)->i32 { n*2 }\n\
                patch wrap on rates.Line.price at #cost { around(n) { #paid scale(next(n)) } }\n";
    let tip = "module bonus : sim\npatch tip on growth.wrap at #paid { map(v) { v+100 } }\n";
    let direct =
        "module bonus : sim\npatch tip on rates.Line.price at #cost { map(v) { v+100 } }\n";
    let method = "fn Line.price(self:Line)->i32 { #cost base(9) }\n";
    let rates = |more: &str| file("rates", &format!("{rates}{more}"), false);
    for (files, draft, extra) in [
        // 父补丁撤下后，沿链回溯到它选中的字段。
        (
            vec![
                rates(""),
                file("growth", wrap, true),
                file("bonus", tip, true),
            ],
            vec![rates(method), file("bonus", tip, true)],
            json!([]),
        ),
        // 字段所在的模块整个重交，新的一份里也有同名方法。
        (
            vec![rates(""), file("bonus", direct, true)],
            vec![rates(method), file("bonus", direct, true)],
            json!([{"remove":"rates"}]),
        ),
    ] {
        let base = compile(&files);
        let error = derive(&base, &draft, extra.clone()).err().unwrap();
        let report: Value = serde_json::from_str(&error).unwrap();
        let candidates = report["selectors"][0]["candidates"].as_array().unwrap();
        let valid = candidates.iter().filter(|item| item["valid"] == true);
        let valid = valid.collect::<Vec<_>>();
        assert!(!valid.is_empty(), "{error}");
        for item in valid {
            assert_eq!(item["owner"], "rates::Line.#member.price", "{error}");
            let mut edits = extra.as_array().unwrap().clone();
            edits.push(item["operation"].clone());
            let next = reopened(&derive(&base, &draft, json!(edits)).unwrap());
            assert_eq!(item["version"], next.version());
            assert_eq!(call(&next, "rates::read", &[]), 105);
            assert_eq!(call(&next, "rates::Line.price", &[json!({"price":0})]), 10);
        }
    }
}

#[test]
fn a_patch_on_a_writable_function_value_notices_the_assignment_before_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                struct Pair { a:escaping fn(Row)->i32, b:escaping fn(Row)->i32 }\n\
                fn keep(r:Row)->i32 { r.n+4 }\nfn other(r:Row)->i32 { 42 }\n\
                var hook:Pair=Pair{a:keep,b:keep}\n\
                fn run(p:inout Pair,r:Row)->i32 { p.b=keep; p.a=keep; let v=#at p.a(r); p.b=keep; v }\n\
                fn stored(r:Row)->i32 { hook.a=keep; #at hook.a(r) }\n\
                fn local(r:Row)->i32 { var cb=other; cb=keep; #at cb(r) }\n\
                fn go()->i32 { var p=Pair{a:keep,b:keep}; run(&p,Row{}) }\n\
                fn held()->i32 { stored(Row{})+local(Row{}) }\n";
    let base = compile(&[file("m", text, false)]);
    let method = "fn Row.rank(self:Row)->i32 { 42 }\n";
    let patch = |name: &str, more: i32| {
        let text =
            format!("module tip : sim\npatch up on m.{name} at #at {{ map(v) {{ v+{more} }} }}\n");
        file("tip", &text, true)
    };
    let changed = Some("tip::up 选中的 at 含义已变");
    let unconfirmed = Some("tip::up 的对应未确认");
    // 末项依次为宿主改动先发布、补丁先发布时的拒绝原因，None 为允许合并。
    for (name, from, to, refused) in [
        ("run", "p.a=keep", "p.a=Row.rank", [changed; 2]),
        ("stored", "hook.a=keep", "hook.a=Row.rank", [changed; 2]),
        // 补丁先发布时，对这个可写局部的赋值写在调用之前或之后，都要重新确认选中的调用。
        ("local", "cb=keep", "cb=Row.rank", [changed, unconfirmed]),
        (
            "local",
            "#at cb(r) }",
            "let v=#at cb(r); cb=Row.rank; v }",
            [None, unconfirmed],
        ),
        // 对同一分量新增同一句赋值，只有写在调用之前才与这次调用有关。
        (
            "run",
            "let v=#at p.a(r);",
            "p.a=Row.rank; let v=#at p.a(r);",
            [changed; 2],
        ),
        (
            "run",
            "let v=#at p.a(r);",
            "let v=#at p.a(r); p.a=Row.rank;",
            [None; 2],
        ),
        ("run", "p.b=keep; v }", "p.b=Row.rank; v }", [None; 2]),
        // 从引入到读取之间的写入不逐一分析，写旁边的分量也要确认。
        ("run", "{ p.b=keep;", "{ p.b=Row.rank;", [changed; 2]),
        (
            "run",
            "p.a=keep;",
            "p=Pair{a:Row.rank,b:keep};",
            [changed; 2],
        ),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        let upstream = file("m", &(text.replace(from, to) + method), false);
        let mine = [file("m", text, false), patch(name, 1)];
        // held 还加上另一个函数得到的 5。
        let (entry, plain) = if name == "run" {
            ("m::go", 5)
        } else {
            ("m::held", 10)
        };
        assert_eq!(call(&base, entry, &[]), plain);
        assert_eq!(call(&apply(&base, &mine), entry, &[]), plain + 1);
        let host = std::slice::from_ref(&upstream);
        for ((left, right), refused) in [(host, &mine[..]), (&mine[..], host)]
            .into_iter()
            .zip(refused)
        {
            let result = merged(&base, &apply(&base, left), right);
            let Some(reason) = refused else {
                let next = result.unwrap_or_else(|error| panic!("{to}: {error}"));
                assert_eq!(
                    next.project_files().unwrap(),
                    [upstream.clone(), patch(name, 1)]
                );
                assert_eq!(call(&next, entry, &[]), plain + 1, "{to}");
                // 合并后的工程重开过，补丁仍可单独修订。
                let revised = apply(&next, &[upstream.clone(), patch(name, 2)]);
                assert_eq!(call(&revised, entry, &[]), plain + 2, "{to}");
                assert_eq!(origin(&revised, "tip::up"), origin(&next, "tip::up"));
                continue;
            };
            let error = result.err().unwrap_or_else(|| panic!("{to}"));
            assert!(error.contains(reason), "{to}: {error}");
            if refused == changed {
                let (before, after) = error.split_once("合并后引用").unwrap();
                assert!(!before.contains("Row.rank"), "{to}: {error}");
                assert!(after.contains("Row.rank"), "{to}: {error}");
            }
        }
    }
}

#[test]
fn a_removed_method_keeps_its_dispatch_sites_in_the_revision_trace() {
    let text = "module scoring : sim\ninterface Score { fn score(self)->i32 }\n\
                impl<T> Score for T as Generic { fn score(self)->i32 { 3 } }\n\
                struct Row { n:i32=1 }\nfn sample()->i32 { 1 }\n";
    let exact = "module fine : sim\nuse scoring.*\nimpl Score for i32 as Exact { fn score(self)->i32 { 5 } }\n";
    let first = compile(&[file("scoring", text, false)]);
    let added = text.replace("{ 1 }", "{ Row.n(1) }") + "fn Row.n(x:i32)->i32 { x.score() }\n";
    let second = apply(
        &first,
        &[file("scoring", &added, false), file("fine", exact, true)],
    );
    assert_eq!(call(&second, "scoring::sample", &[]), 5);
    let diff = second.revision_locations(&first).unwrap();
    let method = "scoring::#method.Row.n";
    let traces = diff.traces("scoring::sample", method);
    let trace = traces
        .iter()
        .find(|trace| trace["revision"] == "fine::Exact")
        .unwrap_or_else(|| panic!("{traces:?}"));
    assert_eq!(trace["side"], "before");
    let link = trace["links"].as_array().unwrap().last().unwrap();
    assert_eq!(link["owner"], method);
    let site = &link["sites"][0];
    assert_eq!(
        site["dispatch"]["receiver"]["prim"]["name"], "i32",
        "{site}"
    );
    assert_eq!(site["source"]["line"], 6, "{site}");
}

#[test]
fn a_patch_on_a_member_call_ignores_changes_to_the_other_members() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                struct Pair { a:escaping fn(Row)->i32, b:escaping fn(Row)->i32 }\n\
                struct Preset { a:escaping fn(Row)->i32=keep, b:escaping fn(Row)->i32=keep }\n\
                const FIXED:Pair=Pair{a:keep,b:keep}\n\
                fn keep(r:Row)->i32 { r.n+4 }\n\
                fn preset(r:Row)->i32 { let p=Preset{}; #at p.a(r) }\n\
                fn fixed(r:Row)->i32 { #at FIXED.a(r) }\n\
                fn record(r:Row)->i32 { let p=Pair{a:keep,b:keep}; #at p.a(r) }\n\
                fn tuple(r:Row)->i32 { match (keep,keep) { (cb,_) => #at cb(r) } }\n";
    let base = compile(&[file("m", text, false)]);
    let row = [json!({"n":1})];
    for (name, from, to, kept) in [
        (
            "record",
            "let p=Pair{a:keep,b:keep}",
            "let p=Pair{a:keep,b:Row.rank}",
            true,
        ),
        (
            "record",
            "let p=Pair{a:keep,b:keep}",
            "let p=Pair{a:Row.rank,b:keep}",
            false,
        ),
        (
            "record",
            "let p=Pair{a:keep,b:keep}",
            "let p=Pair{b:Row.rank,a:keep}",
            true,
        ),
        (
            "preset",
            "b:escaping fn(Row)->i32=keep",
            "b:escaping fn(Row)->i32=Row.rank",
            true,
        ),
        (
            "preset",
            "a:escaping fn(Row)->i32=keep",
            "a:escaping fn(Row)->i32=Row.rank",
            false,
        ),
        (
            "fixed",
            "FIXED:Pair=Pair{a:keep,b:keep}",
            "FIXED:Pair=Pair{a:keep,b:Row.rank}",
            true,
        ),
        (
            "fixed",
            "FIXED:Pair=Pair{a:keep,b:keep}",
            "FIXED:Pair=Pair{a:Row.rank,b:keep}",
            false,
        ),
        ("tuple", "(keep,keep)", "(keep,Row.rank)", true),
        ("tuple", "(keep,keep)", "(Row.rank,keep)", false),
    ] {
        let method = "fn Row.rank(self:Row)->i32 { 42 }\n";
        let upstream = [file("m", &(text.replace(from, to) + method), false)];
        assert_ne!(upstream[0].text, format!("{text}{method}"));
        let patch =
            format!("module tip : sim\npatch up on m.{name} at #at {{ map(v) {{ v+1 }} }}\n");
        let mine = [file("m", text, false), file("tip", &patch, true)];
        let result = merged(&base, &apply(&base, &upstream), &mine);
        if kept {
            let next = result.unwrap_or_else(|error| panic!("{to}: {error}"));
            assert_eq!(call(&next, &format!("m::{name}"), &row), 6, "{to}");
        } else {
            let error = result.err().expect(to);
            assert!(error.contains("tip::up"), "{error}");
        }
    }
}

#[test]
fn a_method_that_replaces_a_field_is_not_reported_as_the_same_declaration() {
    let store = "module store : sim\nstruct Row { n:i32=1 }\n";
    let method = format!("{store}fn Row.fee(self:Row)->i32 {{ 7 }}\n");
    let feature = "module feature : sim\nuse store.*\nextend Row { fee:i32=2 }\n";
    let reader = |body: &str| {
        let text = format!("module reader : sim\nuse store.*\nfn read()->i32 {{ {body} }}\n");
        file("reader", &text, true)
    };
    let field = compile(&[
        file("store", store, false),
        file("feature", feature, true),
        reader("Row{}.fee"),
    ]);
    let next = [file("store", &method, false), reader("Row{}.fee()")];
    let next = apply(&field, &next);
    assert_eq!(call(&next, "reader::read", &[]), 7);
    let (name, member) = ("store::Row.fee", "store::Row.#member.fee");
    let changes = field.changed_revisions(&next).unwrap();
    assert!(changes[name]["before"].is_null() && changes[name]["after"].is_object());
    assert!(changes[member]["before"].is_object() && changes[member]["after"].is_null());
    let diff = field.revision_locations(&next).unwrap();
    let paths = diff.paths("reader::read");
    for target in [name, member] {
        assert!(
            paths.contains(&vec!["reader::read".into(), target.into()]),
            "{paths:?}"
        );
    }
    let impact = field.impact(&next);
    assert_eq!(impact["members"]["removed"], json!([name]));
    assert_eq!(impact["added"], json!([name]));
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    let changes = next.changed_revisions(&field).unwrap();
    let gone = "store::#method.Row.fee";
    assert!(changes[gone]["before"].is_object() && changes[gone]["after"].is_null());
    assert!(changes[name]["before"].is_null() && changes[name]["after"].is_object());
}

#[test]
fn a_patch_follows_a_default_expression_and_not_only_the_names_it_mentions() {
    let text = |default: &str| {
        let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                    fn Row.rank(self:Row)->i32 { 42 }\nstruct Preset { a:escaping fn(Row)->i32=DEFAULT }\n\
                    const FIXED:Preset=Preset{}\nfn read(r:Row)->i32 { let p=Preset{}; #at p.a(r) }\n\
                    fn fixed(r:Row)->i32 { #at FIXED.a(r) }\n";
        text.replace("DEFAULT", default)
    };
    let row = [json!({"n":1})];
    let named = "if true { keep } else { Row.rank }";
    let literal = "if \"v@1\"==\"v@1\" { keep } else { Row.rank }";
    let closures = "if true { fn(r:Row){ 5 } } else { fn(r:Row){ 42 } }";
    for (default, change, expected) in [
        // 引用的名字不变，互换以后调用的是另一个函数。
        (named, (named, "if true { Row.rank } else { keep }"), None),
        (
            closures,
            (
                closures,
                "if true { fn(r:Row){ 42 } } else { fn(r:Row){ 5 } }",
            ),
            None,
        ),
        // 字面量里的 @ 和数字是内容，不是内部编号。
        (
            literal,
            (literal, "if \"v@1\"==\"v@2\" { keep } else { Row.rank }"),
            None,
        ),
        // 被调函数自己的函数体可以继续修改，无关的新增也不影响。
        (named, ("{ 5 }", "{ 8 }"), Some(9)),
        (
            named,
            ("fn keep", "fn Row.zero()->i32 { 0 }\nfn keep"),
            Some(6),
        ),
        (
            closures,
            ("fn keep", "fn Row.zero()->i32 { 0 }\nfn keep"),
            Some(6),
        ),
    ] {
        let text = text(default);
        let base = compile(&[file("m", &text, false)]);
        let upstream = [file("m", &text.replace(change.0, change.1), false)];
        assert_ne!(upstream[0].text, text);
        for name in ["read", "fixed"] {
            let patch =
                format!("module tip : sim\npatch up on m.{name} at #at {{ map(v) {{ v+1 }} }}\n");
            let mine = [file("m", &text, false), file("tip", &patch, true)];
            assert_eq!(call(&apply(&base, &mine), &format!("m::{name}"), &row), 6);
            for (left, right) in [(&upstream[..], &mine[..]), (&mine[..], &upstream[..])] {
                let result = merged(&base, &apply(&base, left), right);
                if let Some(expected) = expected {
                    assert_eq!(
                        call(&result.unwrap(), &format!("m::{name}"), &row),
                        expected
                    );
                } else {
                    let error = result
                        .err()
                        .unwrap_or_else(|| panic!("{name} {}", change.1));
                    assert!(error.contains("tip::up 选中的 at 含义已变"), "{error}");
                }
            }
        }
    }
}

#[test]
fn a_patch_follows_the_conditions_that_choose_the_function_it_calls() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nenum Kind { A, B }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Preset { a:escaping fn(Row)->i32=keep, b:escaping fn(Row)->i32=keep }\n\
                struct Bits { a:i32=0, b:i32=0 }\n\
                fn fill(x:inout i32,y:inout i32,n:i32) { x=n; y=n }\n\
                fn read(r:Row)->i32 { BODY }\n";
    each(
        &[
            // 赋值本身没有变，是否执行却变了。
            (
                "let cb={ var t=keep; if false { t=Row.rank }; t }; #at cb(r)",
                "false",
                "true",
                false,
            ),
            (
                "let go=false; let cb={ var t=keep; if go { t=Row.rank }; t }; #at cb(r)",
                "false",
                "true",
                false,
            ),
            (
                "let cb={ var t=keep; for i in 0..1 { if true { break }; t=Row.rank }; t }; #at cb(r)",
                "true",
                "false",
                false,
            ),
            (
                "let z=1; let cb={ var t=keep; if false { t=Row.rank }; t }; #at cb(r)",
                "z=1",
                "z=2",
                true,
            ),
            // 整个替换为省略字段的记录，取到的是字段默认值。
            (
                "let f={ var p=Preset{a:keep,b:keep}; p=Preset{}; p }; #at f.a(r)",
                "a:escaping fn(Row)->i32=keep",
                "a:escaping fn(Row)->i32=Row.rank",
                false,
            ),
            (
                "let f={ var p=Preset{a:keep,b:keep}; p=Preset{}; p }; #at f.a(r)",
                "b:escaping fn(Row)->i32=keep",
                "b:escaping fn(Row)->i32=Row.rank",
                // 改写可写局部的语句整句比较，不再区分其中的分量。
                false,
            ),
            (
                "var p=Preset{}; if r.n==2 { p.a=keep }; #at p.a(r)",
                "b:escaping fn(Row)->i32=keep",
                "b:escaping fn(Row)->i32=Row.rank",
                true,
            ),
            // 经由别名、可写参数和条件别名写入，以及互斥分支中的写入。
            (
                "var p=Bits{}; alias u=p.a; fill(&u,&p.b,0); let cb=if p.b==0 { keep } else { Row.rank }; #at cb(r)",
                "&p.b,0)",
                "&p.b,1)",
                false,
            ),
            (
                "var cb=keep; if false { cb=Row.rank; 0 } else { #at cb(r) }",
                "{ cb=Row.rank; 0 } else { #at",
                "{ 0 } else { cb=Row.rank; #at",
                false,
            ),
            (
                "var xs:[i32]=[0]; if alias x=xs[0]? { x=0; let cb=if xs[0]==0 { keep } else { Row.rank }; #at cb(r) } else { 0 }",
                "x=0;",
                "x=1;",
                false,
            ),
            // 循环体改写了后面才遍历到的一项。
            (
                "var xs:[i32]=[0,0]; var v=0; for x in xs { let cb=if x==0 { keep } else { Row.rank }; v=#at cb(r); xs[1]=0 }; v",
                "xs[1]=0",
                "xs[1]=1",
                false,
            ),
            // 只检查有没有值，不看值是多少。
            (
                "let n:i32?=1; let cb=if let _=n { keep } else { Row.rank }; #at cb(r)",
                "i32?=1",
                "i32?=2",
                true,
            ),
            (
                "let n:i32?=1; let cb=if let _=n { keep } else { Row.rank }; #at cb(r)",
                "i32?=1",
                "i32?=none",
                false,
            ),
            // 模式检查到的部分决定选中哪个分支，绑定的名字和 `_` 不参与。
            (
                "let cb=match (keep,keep) { (f,_) => f }; #at cb(r)",
                "(keep,keep)",
                "(keep,Row.rank)",
                true,
            ),
            (
                "let cb=match (keep,keep) { (f,_) => f }; #at cb(r)",
                "(keep,keep)",
                "(Row.rank,keep)",
                false,
            ),
            (
                "let k=Kind.A; let cb=match k { Kind.A => keep, _ => Row.rank }; #at cb(r)",
                "k=Kind.A",
                "k=Kind.B",
                false,
            ),
            (
                "let cb=match (1,2) { (1,_) => keep, _ => Row.rank }; #at cb(r)",
                "(1,2)",
                "(3,2)",
                false,
            ),
            (
                "let cb=match (1,2) { (1,_) => keep, _ => Row.rank }; #at cb(r)",
                "(1,2)",
                "(1,3)",
                true,
            ),
        ],
        |&(body, from, to, kept)| {
            followed(&text.replace("BODY", body), from, to, kept);
        },
    );
}

fn followed(text: &str, from: &str, to: &str, kept: bool) {
    followed_with(text, "read", [""; 2], [from, to], kept);
}

/// 同时运行几条用例。失败的用例会先打印自己的信息。
fn each<T: Sync>(cases: &[T], run: impl Fn(&T) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Relaxed)) {
                    run(case);
                }
            });
        }
    });
}

/// 上游把 from 改为 to 并追加一个方法，另一侧只给 host 中的 #at 加补丁。host 没有写模块时在 m
/// 里。policy 是上游修改前后已安装的另一个模块。只加补丁时得 6，合并后仍须得 6，或者要求重新确认。
fn followed_with(text: &str, host: &str, policy: [&str; 2], [from, to]: [&str; 2], kept: bool) {
    let row = [json!({"n":1})];
    assert_eq!(text.matches(from).count(), 1, "{from}\n{text}");
    let changed = text.replace(from, to) + "fn Row.zero()->i32 { 0 }\n";
    let host = if host.contains('.') {
        host.to_owned()
    } else {
        format!("m.{host}")
    };
    let patch = format!("module tip : sim\npatch up on {host} at #at {{ map(v) {{ v+1 }} }}\n");
    let project = |text: &str, policy: &str, patch: &str| {
        let mut files = vec![file("m", text, false)];
        for (name, text) in [("policy", policy), ("tip", patch)] {
            if !text.is_empty() {
                files.push(file(name, text, true));
            }
        }
        if text.contains("std.game") {
            files = faux::library::complete(files);
        }
        files
    };
    let base = compile(&project(text, policy[0], ""));
    let upstream = project(&changed, policy[1], "");
    let mine = project(text, policy[0], &patch);
    assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{text}");
    let result = merged(&base, &apply(&base, &upstream), &mine);
    if kept {
        let next = result.unwrap_or_else(|error| panic!("{text} {to}: {error}"));
        assert_eq!(call(&next, "m::read", &row), 6, "{text}");
    } else {
        let error = result.err().unwrap_or_else(|| panic!("{text} {to}"));
        let reasons = ["含义已变", "无法核对"].map(|reason| format!("tip::up 选中的 at {reason}"));
        assert!(
            reasons.iter().any(|reason| error.contains(reason)),
            "{error}"
        );
    }
    // 补丁先发布时，派生阶段或合并阶段都可以拒绝，但不能改选。
    if let Ok(next) = merged(&base, &apply(&base, &mine), &upstream) {
        assert!(kept, "{text} {to}");
        assert_eq!(call(&next, "m::read", &row), 6, "{text}");
    }
}

#[test]
fn a_patch_notices_the_writes_that_happen_before_the_value_is_read() {
    let text = "module m : sim\nuse std.game.*\nstruct Row { n:i32=1 }\nenum Kind { A, B }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Preset { a:escaping fn(Row)->i32=keep, b:escaping fn(Row)->i32=keep }\n\
                struct Bits { a:i32=0, b:i32=0 }\nimpl Component for Bits {}\n\
                var hook:Preset=Preset{}\n\
                var slots<T>:Map<i32,T> = Map()\nvar k:i32=0\nfn decide(n:i32)->i32 { k-n }\n\
                fn look(x:ref Bits)->i32 { x.a }\nfn pure(n:i32)->i32 { n }\n\
                action later(n:i32) {}\n\
                fn mark(n:i32)->i32 { set(n); n }\nfn bill(n:i32,extra:i32=mark(n))->i32 { extra }\n\
                action late(n:i32,m:i32=mark(n)) {}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn read(r:Row)->i32 { BODY }\n";
    let choose = "let cb=if VALUE==0 { keep } else { Row.rank }; #at cb(r)";
    let on = |value: &str, before: &str| format!("{before}{}", choose.replace("VALUE", value));
    each(
        &[
        // 前一项条件决定后一项里的赋值是否执行。
        (
            "var cb=keep; if false, { cb=Row.rank; false } { 0 } else { #at cb(r) }".to_owned(),
            "if false,",
            "if true,",
            false,
        ),
        (
            "var cb=keep; let k:i32?=2; if let 1=k, { cb=Row.rank; false } { 0 } else { #at cb(r) }".to_owned(),
            "let 1=k",
            "let 2=k",
            false,
        ),
        // 前面的条件没有写入，调用之后的改动也无关。
        (
            "var cb=keep; if r.n==1, { cb=keep; true } { let v=#at cb(r); let z=1; v } else { 0 }".to_owned(),
            "z=1",
            "z=2",
            true,
        ),
        // 安装和卸下组件也是写入。
        (
            on("e[Bits].a", "let e=spawn(); e.add(Bits{a:0,b:0}); "),
            "a:0,",
            "a:1,",
            false,
        ),
        (
            on("(if e.has::<Bits>() { 0 } else { 1 })", "let e=spawn(Bits{}); if false { e.remove::<Bits>() }; "),
            "if false",
            "if true",
            false,
        ),
        // 求下标时的写入先于读取元素。
        (
            on("xs[{ xs[0]=0; 0 }]", "var xs:[i32]=[0]; "),
            "xs[0]=0",
            "xs[0]=1",
            false,
        ),
        // 写到哪个实体由表达式决定。
        (
            on("x[Bits].a", "let x=spawn(Bits{}); let y=spawn(Bits{}); let dst=if false { x } else { y }; dst[Bits].a=1; "),
            "if false",
            "if true",
            false,
        ),
        // 调用之后才首次写入，以及没有写入的读取，都与被调值无关。
        (
            "var cb=keep; var t=0; t=1; let v=#at cb(r); v+0".to_owned(),
            "v+0",
            "cb=Row.rank; v+0",
            true,
        ),
        (
            "var p=Preset{}; var q=Bits{}; let unused=q.a; #at p.a(r)".to_owned(),
            "q.a",
            "q.b",
            true,
        ),
        (
            "var p=Preset{}; p.b=keep; var t=0; t=1; #at p.a(r)".to_owned(),
            "t=1",
            "t=2",
            true,
        ),
        (
            on("q.b", "var q=Bits{}; q.b=0; let unused=look(&q)+pure(1); "),
            "pure(1)",
            "pure(2)",
            true,
        ),
        // 状态可能由前面的调用改写。
        (
            "set(0); #at hook.a(r)".to_owned(),
            "set(0)",
            "set(1)",
            false,
        ),
        (
            "let f:sim fn(i32)=set; f(0); #at hook.a(r)".to_owned(),
            "f(0)",
            "f(1)",
            false,
        ),
        (
            "let n=pure(1); #at hook.a(r)".to_owned(),
            "pure(1)",
            "pure(2)",
            true,
        ),
        // 泛型状态的每种类型实参各有一份。
        (
            on("slots<i32>[0]", "slots<Text>[0]=\"a\"; slots<i32>[0]=0; "),
            "\"a\"",
            "\"b\"",
            true,
        ),
        (
            on("slots<i32>[0]", "slots<Text>[0]=\"a\"; slots<i32>[0]=0; "),
            "<i32>[0]=0",
            "<i32>[0]=1",
            false,
        ),
        // 建立实体不改写状态。
        (
            "let e=spawn(Bits{a:0}); #at hook.a(r)".to_owned(),
            "a:0",
            "a:1",
            true,
        ),
        // 排队时先算动作的实参，后算延迟。
        (
            "var cb=keep; var v=0; schedule(later({ cb=keep; 1 }),frames:{ v=#at cb(r); v }); v".to_owned(),
            "{ cb=keep",
            "{ cb=Row.rank",
            false,
        ),
        (
            "var cb=keep; var v=0; schedule(later({ v=#at cb(r); v }),frames:{ cb=keep; 1 }); v".to_owned(),
            "{ cb=keep",
            "{ cb=Row.rank",
            true,
        ),
        (
            on("t[\"k\"]", "var t:Map<Text,i32> = Map(); t[\"k\"]=0; "),
            "]=0;",
            "]=1;",
            false,
        ),
        // 省略的实参在调用处求值，也可能改写状态。
        (
            "let z=bill(0); #at hook.a(r)".to_owned(),
            "bill(0)",
            "bill(1)",
            false,
        ),
        (
            "var v=0; schedule(late(0),frames:{ v=#at hook.a(r); 1 }); v".to_owned(),
            "late(0)",
            "late(1)",
            false,
        ),
        // 插入键之前先算出值，值里可以改写同一个表。
        (
            "var t:Map<Text,i32> = Map(); let cb=if t.insert(\"k\",{ t[\"x\"]=1; 0 }) { keep } else { Row.rank }; #at cb(r)".to_owned(),
            "\"x\"",
            "\"k\"",
            false,
        ),
        // 循环自己的下标只有内部编号，前面加入语句后编号会变。
        (
            "for i in 0..1 { pure(i); }; let cb={ var t=keep; for i in 0..1 { t=keep }; t }; #at cb(r)".to_owned(),
            "for i in 0..1 { pure(i); }",
            "let z=1; for i in 0..1 { pure(i); }",
            true,
        ),
        // 没有补丁时，写入移到调用之前或留在实参里没有区别，都在调用之前执行。
        (
            "let f:sim fn(i32)->i32=decide; let z={ pure(1) }; let cb=if f({ k=1; pure(1) })==0 { keep } else { Row.rank }; #at cb(r)".to_owned(),
            "z={ pure(1) }; let cb=if f({ k=1; pure(1) })",
            "z={ k=1; pure(1) }; let cb=if f({ pure(1) })",
            true,
        ),
        // 逐项遍历的变量读取的是数组当时的内容。
        (
            "var xs:[i32]=[0,0]; var v=0; var t=0; for x in xs { let cb=if x==0 { keep } else { Row.rank }; v=#at cb(r); t=1 }; v".to_owned(),
            "t=1",
            "t=2",
            true,
        ),
        (
            "let e=spawn(Bits{}); var v=0; for (_,bits) in query1::<Bits>() { let cb=if bits.a==0 { keep } else { Row.rank }; v=#at cb(r) }; v".to_owned(),
            "spawn(Bits{})",
            "spawn(Bits{a:1})",
            false,
        ),
        ],
        |&(ref body, from, to, kept)| {
        followed(&text.replace("BODY", body), from, to, kept);
        },
    );
}

#[test]
fn a_patch_notices_writes_through_borrowed_places_and_installed_patches() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Preset { a:escaping fn(Row)->i32=keep, b:escaping fn(Row)->i32=keep }\n\
                struct Bits { a:i32=0 }\nvar hook:Preset=Preset{}\n\
                fn pure(n:i32)->i32 { n }\n\
                fn choose(n:i32)->escaping fn(Row)->i32 { if n==0 { keep } else { Row.rank } }\n\
                fn set(n:i32) { hook.a=choose(n) }\nvar k:i32=0\nconst FLAG:bool=true\nconst FIXED:Preset=Preset{a:keep,b:keep}\n\
                fn mark(n:i32)->i32 { set(n); n }\nfn bill(n:i32,extra:i32=mark(n))->i32 { extra }\n\
                fn fixed(n:i32,extra:i32=mark(0))->i32 { extra }\n\
                interface Score { fn score(self:Self)->i32 }\n\
                impl Score for Row { fn score(self:Row)->i32 { self.n } }\n\
                impl Score for Bits { fn score(self:Bits)->i32 { set(1); 0 } }\n\
                fn total<T: Score>(x:T)->i32 { x.score() }\n\
                fn invoke(f:fn()->i32)->i32 { f() }\n\
                struct Gate { test:escaping fn(Row)->i32=fn(r:Row){ if FLAG { 0 } else { 1 } } }\nvar gate:Gate=Gate{}\n\
                fn defaulted(n:i32=k)->i32 { n }\n\
                fn combo(n:i32=0,extra:i32=mark(n))->i32 { extra }\n";
    let read = |body: &str| format!("{text}fn read(r:Row)->i32 {{ {body} }}\n");
    let run = |params: &str, body: &str, args: &str| {
        let calls = format!("var x=Preset{{}}; var y=Bits{{}}; run({args},r)");
        format!(
            "{text}fn run({params},r:Row)->i32 {{ {body} }}\nfn read(r:Row)->i32 {{ {calls} }}\n"
        )
    };
    each(
        &[
            // 借入的位置可能就是模块状态，也可能由前面的调用改写。
            (
                "p:inout Preset",
                "&hook",
                "p.a=keep; hook.a=keep; #at p.a(r)",
                "hook.a=keep",
                "hook.a=Row.rank",
                false,
            ),
            (
                "p:inout Preset",
                "&hook",
                "hook.a=keep; p.a=keep; #at hook.a(r)",
                "p.a=keep",
                "p.a=Row.rank",
                false,
            ),
            (
                "p:ref Preset",
                "&hook",
                "set(0); #at p.a(r)",
                "set(0)",
                "set(1)",
                false,
            ),
            // 同一次调用的两个 inout 实参互不重叠。
            (
                "p:inout Preset,q:inout Bits",
                "&x,&y",
                "p.a=keep; q.a=1; #at p.a(r)",
                "q.a=1",
                "q.a=2",
                true,
            ),
            // 按值传入的形参不会被别处改写。
            (
                "p:Preset",
                "x",
                "set(0); #at p.a(r)",
                "set(0)",
                "set(1)",
                true,
            ),
        ],
        |&(params, args, body, from, to, kept)| {
            let text = run(params, body, args);
            followed_with(&text, "run", [""; 2], [from, to], kept);
        },
    );
    let empty = "module policy : sim\nuse m.*\nfn idle()->i32 { 0 }\n";
    let policy = |site: &str, advice: &str| {
        format!("{empty}patch prepare on m.read at #{site} {{ {advice} }}\n")
    };
    let state = policy("seed", "around(n) { set(n); next(n) }");
    let local = policy("seed", "around(n) { host.cb=choose(n); next(n) }");
    let plain = policy("seed", "around(n) { next(n) }");
    let chosen = policy(
        "pick",
        "around { if host.k==0 { next() } else { Row.rank } }",
    );
    let wrapped = "around { if k==1 { 1 } else { next() } }";
    let moved_write = |advice: &str, site: &str| {
        policy("pick", advice) + &format!("patch ink on m.read at #{site} {{ before {{ k=1 }} }}\n")
    };
    let conditional = |site: &str| {
        moved_write("map(v) { v+1 }", site).replace("patch prepare", "patch prepare when k==1")
    };
    let outer = policy("seed", "before { set(host.k) }");
    let skipped = |n: &str| {
        let text = policy("seed", "replace { let z=0 }").replace("at #seed", "at expr #seed");
        text.replace("patch prepare", &format!("patch prepare when k=={n}"))
    };
    let picked = |name: &str| policy("pick", &format!("map(v) {{ {name} }}"));
    each(
        &[
            // 已安装的补丁在选中处改写状态或宿主的局部变量。
            (
                &*state,
                &*state,
                "let z=#seed pure(0); #at hook.a(r)",
                "pure(0)",
                "pure(1)",
                false,
            ),
            (
                &local,
                &local,
                "var cb=keep; let z=#seed pure(0); #at cb(r)",
                "pure(0)",
                "pure(1)",
                false,
            ),
            (
                &plain,
                &plain,
                "let z=#seed pure(0); #at hook.a(r)",
                "pure(0)",
                "pure(1)",
                true,
            ),
            (
                &state,
                &state,
                "let z=#seed pure(0); let y=1; #at hook.a(r)",
                "y=1",
                "y=2",
                true,
            ),
            // 补丁读取宿主变量来决定选哪个函数。
            (
                &chosen,
                &chosen,
                "var k=0; let cb=#pick keep; #at cb(r)",
                "k=0",
                "k=1",
                false,
            ),
            // 上游新装或修改的补丁改变了被调值。
            (
                empty,
                &local,
                "var cb=Row.rank; cb=keep; let z=#seed pure(1); #at cb(r)",
                "Row.rank;",
                "Row.rank;",
                false,
            ),
            (
                empty,
                &picked("Row.rank"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            (
                &picked("keep"),
                &picked("Row.rank"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            // 补丁自己不写入，但决定宿主的写入是否执行。
            (
                &skipped("0"),
                &skipped("1"),
                "#seed set(1); #at hook.a(r)",
                "#seed set(1)",
                "#seed set(1)",
                false,
            ),
            // 先执行的补丁从初值的写入之前挪到了之后。
            (
                &policy("first", "before { set(1) }"),
                &policy("second", "before { set(1) }"),
                "#first: let x={ hook.a=keep; 0 }; #second: let y=0; #at hook.a(r)",
                "#first",
                "#first",
                false,
            ),
            // 写入的内容没有变，但从语句里面移到了前面，或移到了另一个分支。
            (
                &conditional("inside"),
                &conditional("outside"),
                "#outside pure(0); let n=#pick { #inside pure(0); 0 }; let cb=choose(n); #at cb(r)",
                "#outside",
                "#outside",
                false,
            ),
            (
                &moved_write(wrapped, "inside"),
                &moved_write(wrapped, "outside"),
                "#outside pure(0); let n=#pick { #inside pure(0); 0 }; let cb=choose(n); #at cb(r)",
                "#outside",
                "#outside",
                false,
            ),
            (
                &moved_write("map(v) { v+k }", "cold"),
                &moved_write("map(v) { v+k }", "hot"),
                "let n=#pick if r.n==1 { #hot pure(0); 0 } else { #cold pure(0); 0 }; let cb=choose(n); #at cb(r)",
                "#hot",
                "#hot",
                false,
            ),
            // 补丁选中引入局部变量的语句，或包住这次调用的语句。
            (
                empty,
                &format!("{empty}patch prepare on m.read at init cb {{ map(v) {{ Row.rank }} }}\n"),
                "let cb=keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            (
                &outer,
                &outer,
                "let k=0; #seed { let v=#at hook.a(r); v }",
                "k=0",
                "k=1",
                false,
            ),
            // 新装的补丁与被调值无关。
            (
                empty,
                &plain,
                "let z=#seed pure(0); #at hook.a(r)",
                "pure(0)",
                "pure(0)",
                true,
            ),
        ],
        |&(before, after, body, from, to, kept)| {
            followed_with(&read(body), "read", [before, after], [from, to], kept);
        },
    );
    let outer = |advice: &str| policy("seed", advice);
    let moved = |advice: &str| policy("moved", advice);
    // 补丁和省略的实参写在别处，却在宿主里执行。它们的内容、次序和读到的状态都算在内。
    let world = policy("seed", "before { set(k) }");
    let flagged = policy("pick", "map(v) { if FLAG { keep } else { Row.rank } }");
    let fixed = policy("pick", "map(v) { FIXED.a }");
    let layers = |order: &str| {
        policy("pick", &format!("{order} map(v) {{ keep }}"))
            + "patch second on m.read at #pick { map(v) { Row.rank } }\n"
    };
    let whole = |n: &str| {
        let text = policy("seed", &format!("before {{ set({n}) }}"));
        text.replace("at #seed", "at expr #seed")
    };
    let guarded = |n: &str| {
        let text = policy("seed", "before { set(0) }, after { set(0) }");
        text.replace("patch prepare", "patch prepare when #ask pure(0)==0")
            + &format!("patch inner on prepare at #ask {{ map(v) {{ v+{n} }} }}\n")
    };
    let nested = |name: &str| {
        policy("pick", "map(v) { #choice keep }")
            + &format!("patch adjust on prepare at #choice {{ map(v) {{ {name} }} }}\n")
    };
    // 补丁体的入口、条件和其中的匿名函数上还可以再装补丁，或用到别的声明。
    let adjusted = |name: &str| {
        policy("pick", "map(v) { keep }")
            + &format!("patch adjust on prepare {{ map(v) {{ {name} }} }}\n")
    };
    let swapped = policy("pick", "map(v) { Preset{a:v.b} }");
    let replaced = policy("pick", "map(v) { FIXED }");
    let twice = policy(
        "seed",
        "around { if true { next() } else { next(); next() } }",
    );
    let flipped = |value: &str| {
        format!(
            "{twice}patch flip on prepare at body > if > cond > lit true {{ replace {{ {value} }} }}\n"
        )
    };
    let shared = |n: &str| {
        let text = policy("seed", "after { set(0) }, before { set(0) }");
        text.replace("patch prepare", "patch prepare when #ask pure(0)==0")
            + &format!("patch inner on prepare at #ask {{ map(v) {{ v+{n} }} }}\n")
    };
    let closure = policy(
        "pick",
        "map(v) { let enabled=fn(){ FLAG }; if enabled() { keep } else { Row.rank } }",
    );
    let stacked = policy("pick", "map(v) { Preset{a:v.b} }, map(v) { FIXED }");
    let host = policy(
        "pick",
        "map(v) { if host.enabled() { keep } else { Row.rank } }",
    );
    let value = policy("pick", "map(v) { if v() { v } else { fn(){ false } } }");
    let called = policy("pick", "map(v) { choose(v(Row{})) }");
    let tested = policy("pick", "after(v) { set(v.test(Row{})) }");
    let entered = |k: &str| {
        let body = format!("map(v) {{ Preset{{a:keep,b:{k}}} }}");
        policy("pick", &body)
    };
    let gate =
        format!("{empty}patch prepare on m.Gate.test {{ map(v) {{ choose(v(Row{{}})) }} }}\n");
    let beside = |n: &str| {
        let write = policy("write", "before { set(0) }");
        write + &format!("patch quiet on m.read at #seed {{ map(v) {{ v+{n} }} }}\n")
    };
    let returned = |name: &str| {
        let pad = "let pad=[0,1,2,3,4,5,6,7,8,9];";
        let body = format!("{pad} loop {{ if k==1 {{ break }}; return {name} }}; Row.rank");
        policy("pick", &format!("map(v) {{ {body} }}"))
    };
    let written = |advice: &str, n: &str| {
        policy("write", &format!("{advice} {{ set(k) }}"))
            + &format!("patch quiet on m.read at #seed {{ map(v) {{ v+{n} }} }}\n")
    };
    let captured = |n: &str| {
        policy("write", "after(v) { let z=0 }")
            + "patch prime on prepare { before { set(host.v) } }\n"
            + &format!("patch quiet on m.read at #seed {{ map(v) {{ v+{n} }} }}\n")
    };
    let conditional = |n: &str| {
        let text = policy("write", "after { host.cb=Row.rank }");
        text.replace("patch prepare", "patch prepare when k==1")
            + &format!("patch quiet on m.read at #seed {{ map(v) {{ v+{n} }} }}\n")
    };
    let quiet = |n: &str| policy("seed", &format!("map(v) {{ v+{n} }}"));
    let primed =
        |n: &str| format!("{empty}patch prime on m.defaulted {{ before {{ set({n}) }} }}\n");
    let guarded_after = |n: &str| {
        let text = policy("seed", &format!("after {{ set({n}) }}"));
        text.replace("patch prepare", "patch prepare when k==0")
    };
    let constant = |name: &str| {
        format!("{empty}patch prepare on m.FIXED {{ map(v) {{ Preset{{a:{name}}} }} }}\n")
    };
    let field =
        |name: &str| format!("{empty}patch prepare on m.Preset.a {{ map(v) {{ {name} }} }}\n");
    each(
        &[
            (
                &*adjusted("keep"),
                &*adjusted("Row.rank"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            (
                &constant("keep"),
                &constant("Row.rank"),
                "#at FIXED.a(r)",
                "#at FIXED",
                "#at FIXED",
                false,
            ),
            (
                &field("keep"),
                &field("Row.rank"),
                "let p=Preset{}; #at p.a(r)",
                "Preset{}; #at",
                "Preset{}; #at",
                false,
            ),
            // 补丁把另一个字段换到了取用的位置上。
            (
                &swapped,
                &swapped,
                "let p=#pick FIXED; #at p.a(r)",
                "b:keep}",
                "b:Row.rank}",
                false,
            ),
            (
                &replaced,
                &replaced,
                "let p=#pick Preset{}; #at p.a(r)",
                "b:keep}",
                "b:Row.rank}",
                true,
            ),
            // 里层补丁改变了条件，next 可能执行两次。
            (
                &flipped("false"),
                &flipped("false"),
                "#seed { let v=#at hook.a(r); set(0); v }",
                "set(0)",
                "set(1)",
                false,
            ),
            (
                &twice,
                &twice,
                "#seed { let v=#at hook.a(r); set(0); v }",
                "set(0)",
                "set(1)",
                true,
            ),
            // 同组通知共用首条通知的条件。
            (
                &shared("0"),
                &shared("1"),
                "hook.a=Row.rank; #seed { let v=#at hook.a(r); v }",
                "Row.rank; #seed",
                "Row.rank; #seed",
                false,
            ),
            (
                &closure,
                &closure,
                "let cb=#pick keep; #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            // 宿主里当场调用的匿名函数，或交给被调函数的匿名函数。
            (
                empty,
                empty,
                "let pick=fn(){ 0 }; let cb=choose(pick()); #at cb(r)",
                "fn(){ 0 }",
                "fn(){ 1 }",
                false,
            ),
            (
                empty,
                empty,
                "let cb=choose(invoke(fn(){ 0 })); #at cb(r)",
                "fn(){ 0 }",
                "fn(){ 1 }",
                false,
            ),
            (
                empty,
                empty,
                "let other=fn(){ 0 }; let cb=choose(0); #at cb(r)",
                "fn(){ 0 }",
                "fn(){ 1 }",
                true,
            ),
            // 几层补丁都改变值时，外层取用的是里层的结果。
            (
                &stacked,
                &stacked,
                "let p=#pick Preset{}; #at p.a(r)",
                "b:keep}",
                "b:Row.rank}",
                false,
            ),
            // 会执行的匿名函数可以写在字段默认值里，存进状态，或由补丁从宿主取用。
            (
                empty,
                empty,
                "let g=Gate{}; let cb=choose(g.test(r)); #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            (
                empty,
                empty,
                "gate.test=fn(x:Row){ 0 }; let cb=choose(gate.test(r)); #at cb(r)",
                "fn(x:Row){ 0 }",
                "fn(x:Row){ 1 }",
                false,
            ),
            (
                &host,
                &host,
                "let enabled=fn(){ FLAG }; let cb=#pick keep; #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            (
                &value,
                &value,
                "let on=#pick fn(){ FLAG }; let cb=if on() { keep } else { Row.rank }; #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            // 有条件的通知只有条件先算出，后执行的通知体影响不了前面的调用。
            (
                &guarded_after("0"),
                &guarded_after("1"),
                "#seed { let v=#at hook.a(r); v }",
                "#seed {",
                "#seed {",
                true,
            ),
            // 经别名读取时，也只算补丁执行之前的写入。
            (
                &outer("before { set(host.u) }"),
                &outer("before { set(host.u) }"),
                "var t=0; alias u=t; #seed { let v=#at hook.a(r); t=0; v }",
                "; t=0; v",
                "; t=1; v",
                true,
            ),
            (
                &outer("before { set(host.u) }"),
                &outer("before { set(host.u) }"),
                "var t=0; alias u=t; t=0; #seed { let v=#at hook.a(r); v }",
                "; t=0; #seed",
                "; t=1; #seed",
                false,
            ),
            // 匿名函数里读取的状态，由装在外层语句上的补丁在调用之前改写。
            (
                &outer("around(n) { set(0); next(n) }"),
                &outer("around(n) { set(1); next(n) }"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; let z=#seed pure(0); f()",
                "pure(0)",
                "pure(0)",
                false,
            ),
            // 补丁直接调用选中的匿名函数，或选中的记录里省略的那个。
            (
                &called,
                &called,
                "let cb=#pick fn(x:Row){ if FLAG { 0 } else { 1 } }; #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            (
                &tested,
                &tested,
                "let g=#pick Gate{}; #at hook.a(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            // 隔着一层匿名函数，写入仍在最外层。
            (
                &outer("around(n) { set(0); next(n) }"),
                &outer("around(n) { set(1); next(n) }"),
                "let make=fn(){ let f:escaping sim fn()->i32=fn(){ #at hook.a(Row{}) }; f }; let g=make(); let z=#seed pure(0); g()",
                "pure(0)",
                "pure(0)",
                false,
            ),
            // 外层声明里只比较可能写入的语句。
            (
                &quiet("0"),
                &quiet("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; set(0); let z=#seed pure(0); f()",
                "pure(0)",
                "pure(0)",
                true,
            ),
            (
                &beside("0"),
                &beside("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; #write: let t=0; let z=#seed pure(0); f()",
                "pure(0)",
                "pure(0)",
                true,
            ),
            // 先执行的补丁读不到它选中的语句里面的改动。
            (
                &written("before", "0"),
                &written("before", "1"),
                "#write: let t={ k=#seed pure(0); 0 }; #at hook.a(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                true,
            ),
            (
                &written("before", "0"),
                &written("before", "1"),
                "var t=0; #write: t={ k=#seed pure(0); 0 }; #at hook.a(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                true,
            ),
            (
                &written("after", "0"),
                &written("after", "1"),
                "var t=0; #write: t={ k=#seed pure(0); 0 }; #at hook.a(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                false,
            ),
            // 后执行的补丁读到语句留下的状态，状态由分支条件、嵌套补丁或选中的值决定。
            (
                &written("after", "0"),
                &written("after", "1"),
                "let t=#write if #seed pure(0)==0 { k=0; 0 } else { k=1; 0 }; #at hook.a(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                false,
            ),
            (
                &captured("0"),
                &captured("1"),
                "let t=#write (#seed pure(0)+0); #at hook.a(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                false,
            ),
            // 条件虽然在语句之前算出，但补丁体内部不分先后，保守地要求确认。
            (
                &conditional("0"),
                &conditional("1"),
                "var cb=keep; #write: let t={ k=#seed pure(0); 0 }; #at cb(r)",
                "#seed pure(0)",
                "#seed pure(0)",
                false,
            ),
            // 解构、守卫和延迟语句把后面的语句放在自己里面，后面的纯补丁仍与写入无关。守卫的条件例外。
            (
                &quiet("0"),
                &quiet("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; let (a,b)=(0,1); set(0); let z=#seed pure(0); f()",
                "#seed pure(0)",
                "#seed pure(0)",
                true,
            ),
            (
                &quiet("0"),
                &quiet("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; guard k==0 else { return 0 }; set(0); let z=#seed pure(0); f()",
                "#seed pure(0)",
                "#seed pure(0)",
                true,
            ),
            (
                &quiet("0"),
                &quiet("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; guard #seed pure(0)==0 else { return f() }; hook.a=keep; f()",
                "#seed pure(0)",
                "#seed pure(0)",
                false,
            ),
            (
                &quiet("0"),
                &quiet("1"),
                "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; defer { set(0) }; let z=#seed pure(0); f()",
                "#seed pure(0)",
                "#seed pure(0)",
                true,
            ),
            // 循环里既有跳转也有提前返回，返回的值就是补丁的结果。
            (
                &returned("keep"),
                &returned("Row.rank"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            // 装在字段默认值入口上的补丁调用了那里的匿名函数。
            (
                &gate,
                &gate,
                "let g=Gate{}; #at g.test(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            // 补丁多了一次无关的调用，取用的分量没有变。
            (
                &entered("keep"),
                &entered("choose(0)"),
                "let p=#pick Preset{}; #at p.a(r)",
                "Preset{}; #at",
                "Preset{}; #at",
                true,
            ),
            // 省略的实参先于函数入口上的补丁算出。
            (
                &primed("0"),
                &primed("1"),
                "let cb=choose(defaulted()); #at cb(r)",
                "defaulted())",
                "defaulted())",
                true,
            ),
            // 写出的实参用不到自己的默认值。
            (
                empty,
                empty,
                "let z=combo(0); #at hook.a(r)",
                "combo(n:i32=0",
                "combo(n:i32=1",
                true,
            ),
            // 选中引入语句的补丁在宿主改动后总要重新确认，这里连同标签一起改选。补丁先于初值执行，
            // 读不到初值里面的改动。
            (
                &outer("before { set(k) }"),
                &moved("before { set(k) }"),
                "k=0; #seed: let v={ let t=#at hook.a(r); k=0; t }; v",
                "#seed: let v={ let t=#at hook.a(r); k=0;",
                "#moved: let v={ let t=#at hook.a(r); k=1;",
                true,
            ),
            (
                &outer("before { set(k) }"),
                &moved("before { set(k) }"),
                "k=0; #seed: let v={ let t=#at hook.a(r); k=0; t }; v",
                "k=0; #seed: let",
                "k=1; #moved: let",
                false,
            ),
            (
                &outer("after { set(k) }"),
                &moved("after { set(k) }"),
                "k=0; #seed: let v={ k=pure(0); k }; #at hook.a(r)",
                "#seed: let v={ k=pure(0)",
                "#moved: let v={ k=pure(1)",
                false,
            ),
            (
                empty,
                empty,
                "let z=fixed(0); #at hook.a(r)",
                "extra:i32=mark(0)",
                "extra:i32=mark(1)",
                false,
            ),
            (
                &*world,
                &*world,
                "k=0; #seed { let v=#at hook.a(r); v }",
                "k=0",
                "k=1",
                false,
            ),
            (
                &world,
                &world,
                "k=0; #seed { let v=#at hook.a(r); k=1; v }",
                "k=1",
                "k=2",
                true,
            ),
            (
                &layers(""),
                &layers("order after second\n"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            (
                &flagged,
                &flagged,
                "let cb=#pick keep; #at cb(r)",
                "FLAG:bool=true",
                "FLAG:bool=false",
                false,
            ),
            (
                &nested("keep"),
                &nested("Row.rank"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                false,
            ),
            // 写出了实参就用不到默认值。
            (
                empty,
                empty,
                "let z=fixed(0,0); #at hook.a(r)",
                "extra:i32=mark(0)",
                "extra:i32=mark(1)",
                true,
            ),
            // 外层补丁先于语句执行，读不到后面的改动。后执行的通知影响不了前面的调用。
            (
                &outer("before { set(host.k) }"),
                &outer("before { set(host.k) }"),
                "var k=0; #seed { let v=#at hook.a(r); k=0; v }",
                "; k=0;",
                "; k=1;",
                true,
            ),
            (
                &outer("after { set(host.k) }"),
                &outer("after { set(host.k) }"),
                "var k=0; #seed { let v=#at hook.a(r); v }",
                "k=0;",
                "k=1;",
                true,
            ),
            // 只加入别处的补丁，不改变这里的次序。
            (
                &layers(""),
                &(layers("") + "patch third on m.pure { map(v) { v } }\n"),
                "let cb=#pick keep; #at cb(r)",
                "keep;",
                "keep;",
                true,
            ),
            // 补丁只取常量的一个字段。
            (
                &fixed,
                &fixed,
                "let cb=#pick keep; #at cb(r)",
                "b:keep}",
                "b:Row.rank}",
                true,
            ),
            (
                &fixed,
                &fixed,
                "let cb=#pick keep; #at cb(r)",
                "Preset{a:keep",
                "Preset{a:Row.rank",
                false,
            ),
            // 多条通知共用一个条件，条件里还可以再装补丁。
            (
                &guarded("0"),
                &guarded("1"),
                "hook.a=Row.rank; let z=#seed pure(0); #at hook.a(r)",
                "Row.rank; let",
                "Row.rank; let",
                false,
            ),
            // 调用上的补丁在实参算完之后执行，整个调用表达式上的补丁在之前执行。
            (
                &outer("before { set(0) }"),
                &outer("before { set(1) }"),
                "#seed pure(#at hook.a(r))",
                "pure(#at",
                "pure(#at",
                true,
            ),
            (
                &whole("0"),
                &whole("1"),
                "#seed pure(#at hook.a(r))",
                "pure(#at",
                "pure(#at",
                false,
            ),
            // 补丁两次进入同一段代码，前一次后面的写入影响后一次。
            (
                &outer("around { next(); next() }"),
                &outer("around { next(); next() }"),
                "#seed { let v=#at hook.a(r); set(0); v }",
                "set(0)",
                "set(1)",
                false,
            ),
            (
                &outer("around { next() }"),
                &outer("around { next() }"),
                "#seed { let v=#at hook.a(r); set(0); v }",
                "set(0)",
                "set(1)",
                true,
            ),
            // 接口调用按接收者的类型找到实现。
            (
                empty,
                empty,
                "let z=Row{n:0}.score(); #at hook.a(r)",
                "n:0",
                "n:1",
                true,
            ),
            (
                empty,
                empty,
                "let z=total(Row{n:0}); let y=Bits{a:0}.score(); hook.a=keep; #at hook.a(r)",
                "a:0",
                "a:1",
                false,
            ),
            // 省略的实参在写出的实参之后求值，改变不了前面已经读到的函数。
            (
                empty,
                empty,
                "bill(#at hook.a(r))",
                "bill(#at",
                "pure(#at",
                true,
            ),
            // 引入处的类型是后面整块的类型，与这个局部变量无关。
            (
                empty,
                empty,
                "var v=0; let unused={ let cb=keep; v=#at cb(r); 0 }; v+0",
                "cb(r); 0 }",
                "cb(r); false }",
                true,
            ),
        ],
        |&(before, after, body, from, to, kept)| {
            followed_with(&read(body), "read", [before, after], [from, to], kept);
        },
    );
}

#[test]
fn a_patch_inside_a_default_argument_notices_the_defaults_before_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn mark(n:i32)->i32 { hook.a=if n==0 { keep } else { Row.rank }; n }\n\
                fn bill(r:Row,a:i32=mark(0),b:i32=#at hook.a(r),c:i32=mark(0))->i32 { b }\n\
                fn pass(r:Row,cb:escaping fn(Row)->i32=keep)->i32 { #at cb(r) }\n\
                fn inner(r:Row,cb:escaping fn(Row)->i32=keep) -> i32 { let run=fn(){ #at cb(r) }; run() }\n\
                fn given(r:Row,a:i32=mark(1),b:i32=0,c:i32=#at hook.a(r))->i32 { c }\n\
                fn plain(r:Row,a:i32=mark(1))->i32 { #at hook.a(r) }\n\
                fn make(a:i32=#alpha { hook.a=keep; 0 },b:i32=#middle { hook.a=keep; 0 })->escaping sim fn()->i32 { fn(){ #at hook.a(Row{}) } }\n\
                fn read(r:Row)->i32 { BODY }\n";
    for (host, body, from, to, kept) in [
        ("bill", "bill(r)", "a:i32=mark(0)", "a:i32=mark(1)", false),
        ("bill", "bill(r)", "c:i32=mark(0)", "c:i32=mark(1)", true),
        // 省略时取用的默认值也写在这条声明里。
        (
            "pass",
            "pass(r)",
            "->i32=keep)->",
            "->i32=Row.rank)->",
            false,
        ),
        (
            "inner",
            "inner(r)",
            "->i32=keep) ->",
            "->i32=Row.rank) ->",
            false,
        ),
        // 写出了 a 而省略了 b。写入移到 b 的默认值里，或移到正文里，才会执行。
        (
            "given",
            "given(r,0)",
            "a:i32=mark(1),b:i32=0",
            "a:i32=0,b:i32=mark(1)",
            false,
        ),
        (
            "plain",
            "plain(r,0)",
            "a:i32=mark(1))->i32 { ",
            "a:i32=0)->i32 { mark(1); ",
            false,
        ),
        // 默认值按形参的次序执行，与标签的名字无关。
        ("make", "let f=make(); f()", "#alpha", "#zulu", true),
    ] {
        let text = text.replace("BODY", body);
        followed_with(&text, host, [""; 2], [from, to], kept);
    }
}

#[test]
fn a_patch_inside_another_patch_notices_what_wraps_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                var k:i32=0\n\
                fn pure(n:i32)->i32 { n }\nfn read(r:Row)->i32 { #forward pure(0) }\n";
    let relay =
        "patch relay on m.read at #forward { around(n) { #send next(#at hook.a(Row{})) } }\n";
    let guard = "patch relay when #at hook.a(Row{})==6 on m.read at #forward { map(v) { 6 } }\n";
    let row = [json!({"n":1})];
    let patch = "module tip : sim\npatch up on policy.relay at #at { map(v) { v+1 } }\n";
    for (relay, prime, kept) in [
        // 装在 next 上，或装在整条补丁的入口上。
        (
            relay,
            "patch prime on relay at #send { before { set(N) } }",
            false,
        ),
        (relay, "patch prime on relay { before { set(N) } }", false),
        (relay, "patch prime on relay { after { set(N) } }", true),
        // 两次进入时，前一次后执行的补丁影响后一次。
        (
            relay,
            "patch prime on relay { around { next(); next() }, after { set(N) } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { around { next() }, after { set(N) } }",
            true,
        ),
        // 只重复通知体里无关的表达式，或只在 next 返回之后写入，实际影响不到前面的调用。补丁体
        // 内部不分先后，保守地要求确认。
        (
            relay,
            "patch prime on relay { around { let z=#setup (0+0); next() }, after { set(N) } }\n\
             patch twice on prime at #setup { around { next(); next() } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { around { let z=next(); set(N); z } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { around { set(N); next() } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { around { #setup pure(next()) }, after { set(N) } }\n\
             patch twice on prime at #setup { around(n) { next(n); next(n) } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { before { set(0) }, around { let z=next(); set(N); z } }",
            false,
        ),
        (
            relay,
            "patch prime on relay { around { return { let z=next(); set(N); z } } }",
            false,
        ),
        // 只有一条路径提前返回，另一条路径在 next 之前写入。
        (
            relay,
            "patch prime on relay { around { if k==1 { return next() }; set(N); next() } }",
            false,
        ),
        // 执行到原来的调用时，代替它的通知体没有执行。
        (
            relay,
            "patch prime when k==1 on relay { replace { set(N); 0 } }",
            true,
        ),
        // 条件先于入口上的补丁算出。
        (guard, "patch prime on relay { before { set(N) } }", true),
    ] {
        let project = |n: &str| {
            let prime = prime.replace('N', n);
            let policy = format!("module policy : sim\nuse m.*\n{relay}{prime}\n");
            vec![file("m", text, false), file("policy", &policy, true)]
        };
        let [before, after] = ["0", "1"].map(project);
        let base = compile(&before);
        let mut mine = before.clone();
        mine.push(file("tip", patch, true));
        assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{prime}");
        let upstream = apply(&base, &after);
        match merged(&base, &upstream, &mine) {
            Ok(next) => {
                assert!(kept, "{prime}");
                assert_eq!(call(&next, "m::read", &row), 6, "{prime}");
            }
            Err(error) => {
                let expected = error.contains("tip::up 选中的 at 含义已变");
                assert!(!kept && expected, "{prime}: {error}");
            }
        }
        if let Ok(next) = merged(&base, &apply(&base, &mine), &after) {
            assert_eq!(call(&next, "m::read", &row), 6, "{prime}");
        }
    }
}

/// 装在函数入口上的补丁沿用函数的签名，但函数的默认值不是补丁自己的代码。两边各自编号，标签也
/// 可以相同。
#[test]
fn a_patch_does_not_take_the_defaults_of_its_target_for_its_own_code() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nPLAIN\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn read(r:Row)->i32 { READ }\n";
    let entry = "patch relay on m.plain { map(v) { #at hook.a(Row{}) } }\n\
                 patch prime on relay { before { set(0) } }";
    let block = "fn plain(r:Row,n:i32={ 0 })->i32 { 5 }";
    let made = "fn plain(n:i32=#seed 0)->escaping sim fn()->i32 { fn(){ 5 } }";
    let made_by = "patch relay on m.plain { map(v) { #seed: hook.a=keep; \
                   let f:escaping sim fn()->i32=fn(){ #at hook.a(Row{}) }; f } }"
        .to_owned();
    // 匿名函数写在同组的第二条通知里，外层是这一条，不是首条。
    let second = |body: &str| {
        let first = "before { let unused=1 }, map(v)";
        made_by
            .replace("map(v)", first)
            .replace("Row{}) }; f", body)
    };
    let captured = second("r) }; f").replace("let f:", "let r=#row Row{}; let f:");
    let read_before = second("Row{}) }; f").replace("let f:", "let cb=hook.a; let f:");
    let read_before = read_before.replace("#at hook.a", "#at cb");
    let written = "patch prime on relay at #seed { after { set(0) } }";
    let always = |label: &str| {
        format!(
            "patch relay when true on m.plain {{ map(v) {{ \
             let cb:escaping fn(Row)->i32=#{label} keep; #at cb(Row{{}}) }} }}"
        )
    };
    for (plain, read, relay, [from, to], kept) in [
        // 默认值和补丁体的自动编号相同时，仍要比较补丁入口上的补丁。
        (
            block,
            "plain(r,0)",
            entry.to_owned(),
            ["set(0)", "set(1)"],
            false,
        ),
        (
            "fn plain(r:Row,n:i32=0)->i32 { 5 }",
            "plain(r,0)",
            entry.to_owned(),
            ["set(0)", "set(1)"],
            false,
        ),
        // 补丁体里的标签与默认值相同时，那条语句仍只执行一次。改写补丁体会重新引入其中的匿名
        // 函数，因此选中匿名函数里的调用时，只改默认值的标签。
        (
            made,
            "let f=plain(0); f()",
            made_by.clone(),
            ["=#seed", "=#other"],
            true,
        ),
        (
            made,
            "let f=plain(0); f()",
            format!("{made_by}\n{written}"),
            ["set(0)", "set(1)"],
            false,
        ),
        (
            made,
            "let f=plain(0); f()",
            format!("{}\n{written}", second("Row{}) }; f")),
            ["set(0)", "set(1)"],
            false,
        ),
        (
            made,
            "let f=plain(0); f()",
            format!("{read_before}\n{written}"),
            ["set(0)", "set(1)"],
            false,
        ),
        (
            made,
            "let f=plain(0); f()",
            captured.clone(),
            ["=#seed", "=#other"],
            true,
        ),
        (
            made,
            "let f=plain(0); f()",
            captured,
            ["use m.*\n", "use m.*\nfn extra()->i32 { 0 }\n"],
            true,
        ),
        (
            "fn plain(r:Row,n:i32=#seed 0)->i32 { 5 }",
            "plain(r,0)",
            "patch relay on m.plain { map(v) { #seed: hook.a=keep; #at hook.a(Row{}) } }"
                .to_owned(),
            ["#seed:", "#other:"],
            true,
        ),
        // 恒真的条件不执行，它自动编的键也可以和正文的标签相同。true 是文件里的第一个表达式。
        (
            "fn plain()->i32 { 5 }",
            "plain()",
            always("e1"),
            ["#e1 keep", "#e1 Row.rank"],
            false,
        ),
        (
            "fn plain()->i32 { 5 }",
            "plain()",
            always("pick"),
            ["#pick keep", "#pick Row.rank"],
            false,
        ),
        (
            "fn plain()->i32 { 5 }",
            "plain()",
            always("e1"),
            ["#e1 keep", "#pick keep"],
            true,
        ),
        // 条件内部的键也可以重复。or 从左边结合，第一个 or 是第三个表达式。
        (
            "fn plain()->i32 { 5 }",
            "plain()",
            always("e1").replace("when true", "when true or false or #e3 false"),
            ["#e1 keep", "#e1 Row.rank"],
            false,
        ),
        (
            "fn plain()->i32 { 5 }",
            "plain()",
            always("e1").replace("when true", "when true or false or #e3 false"),
            ["#e1 keep", "#pick keep"],
            true,
        ),
    ] {
        let text = text.replace("PLAIN", plain).replace("READ", read);
        let policy = format!("module policy : sim\nuse m.*\n{relay}\n");
        let changed = policy.replace(from, to);
        assert_eq!(changed == policy, text.contains(from), "{text}{policy}");
        if plain == block {
            let base = compile(&[file("m", &text, false), file("policy", &policy, true)]);
            let [host, installed] = ["m", "policy"].map(|name| {
                let mut modules = base.modules().iter();
                modules.find(|module| module.pkg == name).unwrap()
            });
            let plain = host.decls.iter().find(|decl| decl.id.name == "plain");
            let relay = installed
                .patches
                .iter()
                .find(|patch| patch.id.name == "relay");
            let root = &relay.unwrap().body.as_ref().unwrap().root;
            let slot = &plain.unwrap().api.params[1];
            assert_eq!(slot.default_root.as_ref(), Some(root), "两处编号应当相同");
        }
        let pair = if text.contains(from) {
            [from, to]
        } else {
            ["struct Held"; 2]
        };
        followed_with(&text, "policy.relay", [&policy, &changed], pair, kept);
    }
}

/// 匿名函数的派生身份只记通知组、类型或扩展的名字。比较来源时要回到真正写出它的那一段代码。
#[test]
fn a_function_value_is_compared_inside_the_code_that_wrote_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nPLAIN\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn read(r:Row)->i32 { READ }\n";
    let made = "fn plain(n:i32=0)->escaping sim fn()->i32 { fn(){ 5 } }";
    // cb 取自 #pick，经匿名函数捕获后才调用。
    let captured = "let cb:escaping fn(Row)->i32=#pick keep; let f=fn(){ #at cb(ROW) }; f()";
    let captured = |row: &str| captured.replace("ROW", row);
    let picked = |target: &str| format!("patch prime on {target} at #pick {{ map(x) {{ CB }} }}");
    let second = "patch relay on m.plain { before { let unused=1 }, map(v) { \
                  let f:escaping sim fn()->i32=fn(){ #at hook.a(Row{}) }; f } }";
    let cases = [
        // 只包装第二条通知的补丁。
        (
            made.to_owned(),
            "let f=plain(0); f()",
            "policy.relay",
            format!("{second}\npatch prime on relay at clause 2 {{ before {{ SET }} }}"),
        ),
        (
            made.to_owned(),
            "let f=plain(0); f()",
            "policy.relay",
            format!("{second}\npatch prime on relay at clause 2 {{ after {{ SET }} }}"),
        ),
        // 那条补丁自己又有两条通知和共用的条件。
        (
            made.to_owned(),
            "let f=plain(0); f()",
            "policy.relay",
            format!(
                "{second}\npatch prime when #gate true on relay at clause 2 {{ \
                 before {{ let unused=2 }}, after {{ set(1) }} }}\n\
                 patch toggle on prime at #gate {{ map(x) {{ GATE }} }}"
            ),
        ),
        // 逐层捕获第二条通知的局部变量。
        (
            "fn plain()->i32 { 0 }".to_owned(),
            "plain()",
            "policy.relay",
            format!(
                "patch relay on m.plain {{ before {{ let unused=1 }}, map(v) {{ \
                 let cb:escaping fn(Row)->i32=#pick keep; \
                 let outer=fn(){{ let inner=fn(){{ #at cb(Row{{}}) }}; inner() }}; outer() }} }}\n{}",
                picked("relay")
            ),
        ),
        // 两条通知共用条件，第二次求条件时才执行到匿名函数。
        (
            "var gate:i32=0\nfn plain()->i32 { 43 }".to_owned(),
            "plain()",
            "policy.relay",
            format!(
                "patch relay when gate==0 or {{ {}==6 }} on m.plain {{ \
                 before {{ gate=1 }}, map(v) {{ 6 }} }}\n{}",
                captured("Row{}"),
                picked("relay")
            ),
        ),
        // 字段的默认值，写在类型里或扩展里。
        (
            format!("struct Bill {{ fee:i32=({{ {} }}) }}", captured("Row{}")),
            "Bill{}.fee",
            "m.Bill.fee",
            picked("m.Bill.fee"),
        ),
        (
            "struct Bill { n:i32=0 }\nfn plain()->i32 { 0 }".to_owned(),
            "plain()",
            "m.Bill.fee",
            format!(
                "extend Bill {{ fee:i32=({{ {} }}) }}\n\
                 patch show on m.plain {{ map(v) {{ Bill{{}}.fee }} }}\n{}",
                captured("Row{}"),
                picked("m.Bill.fee")
            ),
        ),
        // 变体的回退体，同时捕获负载。
        (
            "enum Kind { Value(i32) }\nfn plain()->Kind { Kind.Value(0) }".to_owned(),
            "match plain() { Kind.Value(n) => n }",
            "m.Kind.Extra",
            format!(
                "extend Kind {{ Extra(n:i32) else {{ {} }} }}\n\
                 patch give on m.plain {{ replace {{ Kind.Extra(1) }} }}\n{}",
                captured("Row{n:n}").replace("; f()", "; Kind.Value(f())"),
                picked("m.Kind.Extra")
            ),
        ),
        // 形参的默认值。
        (
            format!("fn plain(n:i32={{ {} }})->i32 {{ n }}", captured("Row{}")),
            "plain()",
            "m.plain",
            picked("m.plain"),
        ),
    ];
    each(&cases, |(plain, read, host, policy)| {
        let text = text.replace("PLAIN", plain).replace("READ", read);
        let policy = format!("module policy : sim\nuse m.*\n{policy}\n");
        let version = |set: &str, gate: &str, cb: &str| {
            let policy = policy.replace("SET", set).replace("GATE", gate);
            policy.replace("CB", cb)
        };
        let before = version("set(0)", "false", "keep");
        let changed = version("set(1)", "true", "Row.rank");
        let same = ["struct Held", "struct Held"];
        followed_with(&text, host, [&before, &before], same, true);
        followed_with(&text, host, [&before, &changed], same, false);
    });
}

/// 静态关闭的补丁不在执行图里，但仍可以编辑，以后也可能重新启用。
#[test]
fn a_disabled_patch_is_compared_like_an_enabled_one() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn plain()->i32 { 0 }\n\
                fn read(r:Row)->i32 { plain() }\n";
    let row = [json!({"n":1})];
    for enabled in [true, false] {
        let policy = format!(
            "module policy : sim\nuse m.*\npatch relay when {enabled} on m.plain {{ \
             before {{ let unused=1 }}, map(v) {{ v }} }}\nfn spare()->i32 {{ 0 }}\n"
        );
        let files = [file("m", text, false), file("policy", &policy, true)];
        let base = compile(&files);
        let mut upstream = files.to_vec();
        upstream[1].text += "fn Row.zero(self:Row)->i32 { 0 }\n";
        let mut mine = files.to_vec();
        mine[1].text = policy.replace(
            "map(v) { v }",
            "map(v) { let cb=#maker fn(x:i32){ x+4 }; let run=fn(){ #at cb(1) }; run() }",
        );
        let tip = "module tip : sim\npatch up on policy.relay at #at { map(v) { v+1 } }\n";
        mine.push(file("tip", tip, true));
        let next = merged(&base, &apply(&base, &upstream), &mine)
            .unwrap_or_else(|error| panic!("{enabled}: {error}"));
        let expected = if enabled { 6 } else { 0 };
        assert_eq!(call(&next, "m::read", &row), expected, "{enabled}");
        // 重新启用之后，两侧的改动都在。
        let mut files = mine;
        files[1].text += "fn Row.zero(self:Row)->i32 { 0 }\n";
        files[1].text = files[1].text.replace("when false", "when true");
        let next = apply(&next, &files);
        assert_eq!(call(&next, "m::read", &row), 6, "{enabled}");
    }
}

/// 静态关闭的补丁不执行，只比较里面写出的来源，不追踪其中的调用和装在它上面的补丁。选中的调用
/// 只在一侧执行时，两侧无从比较，一律要求确认。
#[test]
fn a_disabled_patch_compares_only_the_sources_written_in_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                fn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                var k:i32=1\nfn pick()->escaping fn(Row)->i32 { if k==0 { keep } else { Row.rank } }\n\
                struct Two { a:escaping fn(Row)->i32=keep, b:i32=0 }\nvar two:Two=Two{}\n\
                fn put(n:i32) { two.a=if n==0 { keep } else { Row.rank } }\n\
                fn plain()->i32 { 6 }\nfn read(r:Row)->i32 { plain() }\n";
    let called = "set(0); #at hook.a(Row{})";
    let direct = "hook.a=keep; #at hook.a(Row{})";
    let local = "let cb:escaping fn(Row)->i32=#pick FROM; #at cb(Row{})";
    let picked = "\npatch prime on relay at #pick { map(x) { FROM } }";
    let seeded = "#seed: hook.a=keep; #at hook.a(Row{})";
    let after = "\npatch prime on relay at #seed { after { set(0) } }";
    let kept_local = local.replace("FROM", "keep");
    let numbered = kept_local.replace("#pick", "#e1");
    let prime = |to: &str| picked.replace("FROM", to);
    // relay 改装在一条关闭的补丁上。
    const GATE: &str = "gate";
    let cases = [
        // 两侧都关闭。写出的来源变了要确认，经调用或补丁才有的变化不影响执行结果。
        (
            "false",
            direct,
            "",
            ["hook.a=keep", "hook.a=Row.rank"],
            false,
        ),
        (
            "false",
            &kept_local,
            "",
            ["#pick keep", "#pick Row.rank"],
            false,
        ),
        ("false", called, "", ["set(0)", "set(1)"], true),
        ("false", seeded, after, ["set(0)", "set(1)"], true),
        (
            "false",
            &kept_local,
            &prime("keep"),
            ["{ keep }", "{ Row.rank }"],
            true,
        ),
        // 没有链接时，标签可以和自动编的键相同，这时分不清引用的是哪一个，保守地要求确认。
        // false 是文件里的第一个表达式，Row.rank 是第十个。
        ("false", &numbered, "", ["#e1 keep", "#e1 Row.rank"], false),
        ("false", &numbered, "", ["#e1 keep", "#pick keep"], false),
        (
            "false",
            "let cb=#e10 keep; let spare=Row.rank; #at cb(Row{})",
            "",
            ["#e10 keep", "#pick Row.rank"],
            false,
        ),
        // 宿主关闭时，动态的条件也不链接。1 是文件里的第六个表达式。
        (
            "1==1",
            "let cb:escaping fn(Row)->i32=#e6 keep; #at cb(Row{})",
            GATE,
            ["#e6 keep", "#e6 Row.rank"],
            false,
        ),
        (
            "1==1",
            "let cb:escaping fn(Row)->i32=#pick keep; #at cb(Row{})",
            GATE,
            ["#pick keep", "#pick Row.rank"],
            false,
        ),
        // 正文上的补丁与条件里的匿名函数无关，键相同也不混淆。
        (
            "true or { let cb=keep; let f=fn(){ #at cb(Row{})==6 }; f() }",
            "let unused=#e4 0; 6",
            "\npatch prime on relay at #e4 { add 1 }",
            ["add 1", "add 2"],
            true,
        ),
        // 改了开关。关闭的一侧删去的语句没有留下任何效果，不能凭两侧列出的内容相同就放行。
        ("false", &kept_local, "", ["when false", "when true"], false),
        ("true", called, "", ["when true", "when false"], false),
        (
            "false",
            "k=0; let cb=pick(); #at cb(Row{})",
            "",
            [
                "false on m.plain { map(v) { k=0;",
                "true on m.plain { map(v) {",
            ],
            false,
        ),
        (
            "false",
            "let z={ put(1); two.b=0; 0 }; put(0); #at two.a(Row{})",
            "",
            [
                "false on m.plain { map(v) { let z={ put(1); two.b=0; 0 }; put(0);",
                "true on m.plain { map(v) { let z={ put(1); two.b=0; 0 };",
            ],
            false,
        ),
        // 条件恒真时后半部分不求值，其中的匿名函数也不参与执行。直接选中条件里的调用则使条件不能
        // 提前算出，常量只决定它执不执行，被调函数没有变。
        (
            "OFF or { let cb=pick(); let f=fn(){ #at cb(Row{})==6 }; f() }",
            "6",
            "\nconst OFF:bool=true",
            ["bool=true", "bool=false"],
            false,
        ),
        (
            "OFF or { let cb=pick(); #at cb(Row{})==6 }",
            "6",
            "\nconst OFF:bool=true",
            ["bool=true", "bool=false"],
            true,
        ),
    ];
    each(&cases, |&(on, body, prime, [from, to], kept)| {
        let (gate, target, prime) = match prime {
            GATE => (
                "patch gate when false on m.plain { map(v) { v } }\n",
                GATE,
                "",
            ),
            _ => ("", "m.plain", prime),
        };
        let relay = format!("patch relay when {on} on {target} {{ map(v) {{ {body} }} }}{prime}");
        let policy = format!("module policy : sim\nuse m.*\n{gate}{relay}\n");
        assert_eq!(policy.matches(from).count(), 1, "{policy}");
        let changed = policy.replace(from, to);
        let same = ["struct Held", "struct Held"];
        followed_with(text, "policy.relay", [&policy, &changed], same, kept);
    });
}

/// 没有链接的代码里，标签可以和自动编的键相同，引用的是哪一个无从分辨。合并时要求确认，单线编辑
/// 没有改动这段代码时照常继续。
#[test]
fn a_label_that_repeats_a_generated_key_is_not_guessed_at() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                fn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\nvar k:i32=0\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn plain()->i32 { 6 }\nfn read(r:Row)->i32 { plain() }\n";
    let row = [json!({"n":1})];
    let project = |text: &str, relay: &str, label: Option<&str>| {
        let policy = format!("module policy : sim\nuse m.*\n{relay}\n");
        let mut files = vec![file("m", text, false), file("policy", &policy, true)];
        if let Some(label) = label {
            let tip = format!(
                "module tip : sim\npatch up on policy.relay at {} {{ map(v) {{ v+1 }} }}\n",
                label
                    .strip_prefix("expr ")
                    .map_or(format!("#{label}"), |label| format!("expr #{label}"))
            );
            files.push(file("tip", &tip, true));
        }
        files
    };
    let zero = format!("{text}fn Row.zero()->i32 {{ 0 }}\n");
    let ranked = zero.replace(
        "struct Held { a:escaping fn(Row)->i32=keep",
        "struct Held { a:escaping fn(Row)->i32=Row.rank",
    );
    assert_ne!(zero, ranked);
    for (relay, label, upstream) in [
        // 选中的键本身就有两个。
        (
            "patch relay when false on m.plain { map(v) { let spare=0; #e5 hook.a(Row{}) } }",
            "e5",
            &ranked,
        ),
        // 整个表达式外面另有一层，里面的键仍有两个。
        (
            "patch relay when false on m.plain { map(v) { let spare=0; #e5 hook.a(Row{}) } }",
            "expr e5",
            &ranked,
        ),
        // 标签与自己里面的节点相同，按键相连会成环。
        (
            "patch relay when false on m.plain { map(v) { #e4 (0 + #at hook.a(Row{})) } }",
            "at",
            &zero,
        ),
        (
            "patch relay when false and #e2 (0+k+0==0) on m.plain { \
             map(v) { #b: let cb=#e3 keep; #at cb(Row{}) } }",
            "at",
            &zero,
        ),
    ] {
        let base = compile(&project(text, relay, None));
        let mine = project(text, relay, Some(label));
        let upstream = project(upstream, relay, None);
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            let error = merged(&base, &apply(&base, left), right).err().unwrap();
            let unclear = error.contains("tip::up 选中的") && error.contains("请换用其他标签");
            assert!(unclear, "{relay}: {error}");
        }
        // 已经装好的补丁，不受别处的改动影响。
        let base = reopened(&compile(&mine));
        for text in [&zero, &text.replace("{ plain() }", "{ plain()+0 }")] {
            let next = apply(&base, &project(text, relay, Some(label)));
            assert_eq!(call(&next, "m::read", &row), 6, "{relay}");
        }
        let early = format!("fn early()->i32 {{ 3 }}\n{relay}");
        let next = apply(&base, &project(text, &early, Some(label)));
        assert_eq!(call(&next, "m::read", &row), 6, "{relay}");
    }
    // 选中的操作换成了另一种，两版里先出现的同键节点却恰好一样。
    let relay = "patch relay when false on m.plain { map(v) { let spare=42; #e5 hook.a(Row{}) } }";
    let base = reopened(&compile(&project(text, relay, Some("e5"))));
    let changed = "patch relay when true on m.plain { map(v) { #e5 42 } }";
    let error = derive(&base, &project(&zero, changed, Some("e5")), json!([]));
    let error = error.err().unwrap();
    assert!(error.contains("tip::up 的对应未确认"), "{error}");
    // 两支各自追加同名方法后，不知道选中的调用引用了哪一个。来源都相同时可以继续修改补丁。
    let closed =
        |body: String| format!("patch relay when false on m.plain {{ map(v) {{ {body} }} }}");
    let direct = |label| closed(format!("let spare=#{label} 0; #at hook.a(Row{{}})"));
    // 键在匿名函数里重复，那里的调用者不受影响，但沿返回值追踪时要经过它。
    let returned = |label| {
        closed(format!(
            "let f:sim fn()->Held=fn(){{ let x=0; let y=#{label} 1; hook }}; let p=f(); #at p.a(Row{{}})"
        ))
    };
    let forkable = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                struct Held { a:escaping fn(Row)->i32 }\nvar hook:Held=Held{a:keep}\n\
                fn used(r:Row)->i32 { hook.a(r) }\nfn plain()->i32 { 6 }\nfn read(r:Row)->i32 { plain() }\n";
    for relay in [
        direct("e1"),
        direct("spare"),
        returned("e8"),
        returned("spare"),
    ] {
        let files = project(forkable, &relay, Some("at"));
        let [from, into] = forked(&files, |value| {
            let mut files = files.clone();
            files[0].text = forkable.replace("Held{a:keep}", "Held{a:Row.rank}");
            files[0].text += &format!("fn Row.rank(self:Row)->i32 {{ {value} }}\n");
            files
        });
        let mut mine = from.project_files().unwrap();
        let tip = mine.iter_mut().find(|file| file.path == "tip.fox").unwrap();
        tip.text = tip.text.replace("v+1", "v+2");
        let error = merged(&from, &into, &mine).err().unwrap();
        assert!(error.contains("tip::up 选中的"), "{relay}: {error}");
        let mut other = from.project_files().unwrap();
        other[0].text += "fn Row.zero()->i32 { 0 }\n";
        let next = merged(&from, &apply(&from, &other), &mine).unwrap();
        assert_eq!(call(&next, "m::read", &row), 6, "{relay}");
    }
    // 别的补丁选中同一条补丁里的另一处，会使那里的类型图多出一层，原文没有改动。
    let relay = closed("let first=0; let spare=#e5 0; let unused=#part Row{}.n; #at 5".to_owned());
    let base = reopened(&compile(&project(text, &relay, Some("at"))));
    let mut files = project(&zero, &relay, Some("at"));
    let extra = "module extra : sim\npatch more on policy.relay at #part { map(v) { v+1 } }\n";
    files.push(file("extra", extra, true));
    assert_eq!(call(&apply(&base, &files), "m::read", &row), 6);
    // 同组的另一条通知有自己的身份，改写它不影响这一条。
    let relay = |last: &str| {
        let first = "let first=0; let spare=#e5 0; #at 5";
        format!("patch relay when false on m.plain {{ map(v) {{ {first} }}, map(v) {{ {last} }} }}")
    };
    let base = reopened(&compile(&project(text, &relay("v+1"), Some("at"))));
    let next = apply(&base, &project(&zero, &relay("v+2"), Some("at")));
    assert_eq!(call(&next, "m::read", &row), 6);
    // 开关写在别处。启用时正文没有改动可以继续，换掉了函数值则要确认。
    let relay = |on: &str, value: &str| {
        format!(
            "patch relay when ON or false and {{ let spare=Row.rank; true }} on m.plain {{ \
             map(v) {{ let cb=#e6 {value}; #at cb(Row{{}}) }} }}\nconst ON:bool={on}"
        )
    };
    let base = compile(&project(text, &relay("false", "keep"), Some("at")));
    let base = reopened(&base);
    let next = apply(&base, &project(&zero, &relay("true", "keep"), Some("at")));
    assert_eq!(call(&next, "m::read", &row), 6);
    let changed = project(&zero, &relay("true", "Row.rank"), Some("at"));
    let error = derive(&base, &changed, json!([])).err().unwrap();
    assert!(error.contains("tip::up 的对应未确认"), "{error}");
}

/// 标签可以叠用。选中整个调用时，也要核对里面的调用。
#[test]
fn a_whole_call_with_two_labels_is_still_compared_by_its_callee() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                fn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn used(r:Row)->i32 { hook.a(r) }\nfn plain()->i32 { 5 }\nfn read(r:Row)->i32 { plain() }\n";
    let ranked = text.replace("i32=keep", "i32=Row.rank") + "fn Row.zero()->i32 { 0 }\n";
    let row = [json!({"n":1})];
    for (labels, site, kept) in [
        ("#at #pick hook.a(Row{})", "expr #at", false),
        ("#at #pick hook.a(Row{})", "#pick", false),
        ("#at #mid #pick hook.a(Row{})", "expr #at", false),
        ("#at hook.a(Row{})", "expr #at", false),
        // 按编号选中时，标签同样会给外层的块改名。调用是 policy 里的第七个表达式。
        ("#at hook.a(Row{})", "expr node 7", false),
        // 作者写的块按块比较，里面可以改写。
        ("#at { #pick keep(Row{}) }", "#at", true),
    ] {
        let relay = format!(
            "module policy : sim\nuse m.*\npatch relay on m.plain {{ map(v) {{ {labels} }} }}\n"
        );
        let files = [file("m", text, false), file("policy", &relay, true)];
        let base = compile(&files);
        let mut mine = files.to_vec();
        let tip = format!(
            "module tip : sim\npatch up on policy.relay at {site} {{ map(v) {{ v+1 }} }}\n"
        );
        mine.push(file("tip", &tip, true));
        assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{labels}");
        let mut upstream = files.to_vec();
        upstream[0].text = ranked.clone();
        for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
            match merged(&base, &apply(&base, left), right) {
                Ok(next) => {
                    assert!(kept, "{labels} {site}");
                    assert_eq!(call(&next, "m::read", &row), 6, "{labels}");
                }
                Err(error) => assert!(!kept && error.contains("tip::up"), "{labels}: {error}"),
            }
        }
    }
}

/// 去掉里层的标签后，外层标签从选中整个调用变成只选中调用阶段。排队的调用同样要核对目标。
#[test]
fn removing_an_inner_label_or_changing_a_queued_task_needs_confirmation() {
    let whole = "module m : sim\nstruct Row { n:i32=1 }\nvar k:i32=5\nfn one()->i32 { 1 }\n\
                 fn choose()->escaping fn()->i32 { k=42; one }\n\
                 fn read(r:Row)->i32 { let z=#at #pick choose()(); k }\n";
    let queued = "module m : sim\nstruct Row { n:i32=1 }\nvar k:i32=0\ntask first() { k=5 }\n\
                  task other() { k=6 }\nfn enqueue() nosuspend { START #at #pick first() }\n";
    let now = queued.replace("START", "start");
    let later = now.replace(
        "start #at #pick first()",
        "schedule(#at #pick first(),frames:1)",
    );
    let later = later.replace("task ", "action ");
    let task = "task Row.later() { k=42 }\n";
    for (text, target, patch, [from, to], added) in [
        (
            whole,
            "m.read at #at",
            "replace { 7 }",
            ["#at #pick", "#at"],
            "",
        ),
        (
            &now,
            "m.enqueue at expr #at",
            "before { let unused=1 }",
            ["pick first()", "pick Row.later()"],
            task,
        ),
        (
            &now,
            "m.enqueue at expr #at",
            "before { let unused=1 }",
            ["pick first()", "pick other()"],
            "",
        ),
        (
            &later,
            "m.enqueue at expr #at",
            "before { let unused=1 }",
            ["pick first()", "pick other()"],
            "",
        ),
    ] {
        let tip = format!("module tip : sim\npatch up on {target} {{ {patch} }}\n");
        let mut files = [file("m", text, false), file("tip", &tip, true)];
        let base = reopened(&compile(&files));
        // 只加方法时照常继续。
        files[0].text += "fn Row.zero()->i32 { 0 }\n";
        let next = apply(&base, &files);
        if text == whole {
            assert_eq!(call(&next, "m::read", &[json!({"n":1})]), 5);
        }
        assert_eq!(files[0].text.matches(from).count(), 1, "{from}");
        files[0].text = files[0].text.replace(from, to) + added;
        let error = derive(&base, &files, json!([])).err().unwrap();
        assert!(error.contains("tip::up 的对应未确认"), "{to}: {error}");
    }
    // 空的 with 不产生节点，标签落在里面的调用上。
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn first()->Row { Row{n:5} }\n\
                fn read()->i32 { let x=#at #pick (first() with {}); x.n }\n";
    let tip =
        "module tip : sim\npatch up on m.read at expr #at { map(v) { v with { n:v.n+1 } } }\n";
    let mut files = [file("m", text, false), file("tip", tip, true)];
    let base = reopened(&compile(&files));
    let other = "fn Row.other()->Row { Row{n:42} }\n";
    files[0].text = text.replace("(first() with {})", "first()") + other;
    assert_eq!(call(&apply(&base, &files), "m::read", &[]), 6);
    files[0].text = text.replace("(first() with {})", "(Row.other() with {})") + other;
    let error = derive(&base, &files, json!([])).err().unwrap();
    assert!(error.contains("tip::up 的对应未确认"), "{error}");
}

/// 外层的块是作者写的还是编译器补的，以原文为准。补丁会让编译器多补出一层，不改变作者写的块。
#[test]
fn a_block_around_one_call_is_told_apart_by_its_source() {
    let host = |body: &str| {
        format!(
            "module m : sim\nstruct Row {{ n:i32=1 }}\nvar k:i32=0\naction first() {{ k=5 }}\n\
             fn tick()->i32 {{ k+=1; 1 }}\nfn enqueue() nosuspend {{ {body} }}\n\
             fn read()->i32 {{ enqueue(); k }}\n"
        )
    };
    let zero = "fn Row.zero()->i32 { 0 }\n";
    let tip = |site: &str, advice: &str| {
        let text = format!("module tip : sim\npatch up on m.enqueue at {site} {{ {advice} }}\n");
        file("tip", &text, true)
    };
    let block = host("#at { #pick schedule(first(),frames:1) }");
    let mut files = vec![
        file("m", &block, false),
        tip("#at", "before { let unused=1 }"),
    ];
    let base = reopened(&compile(&files));
    files[0].text += zero;
    let more = "module extra : sim\npatch more on m.enqueue at #pick { before { let unused=2 } }\n";
    files.push(file("extra", more, true));
    apply(&base, &files);
    // 内建操作也产生只含一个调用的块，里面的调用不是选中的操作。
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn pack()->[i32] { [7] }\n\
                fn read()->i32 { let xs=#at pack().clone(); xs[0] }\n";
    let site = "module tip : sim\npatch up on m.read at #at { before { let unused=1 } }\n";
    let mut files = [file("m", text, false), file("tip", site, true)];
    let base = reopened(&compile(&files));
    files[0].text = text.replace("#at pack()", "#at ({ pack() })") + zero;
    assert_eq!(call(&apply(&base, &files), "m::read", &[]), 7);
    // 选中整个调用的补丁跳过延迟的求值，只选中调用阶段的不跳过。候选不能悄悄换掉这一点。
    let before = host("schedule(#spot first(),frames:tick())");
    let files = [file("m", &before, false), tip("expr #spot", "replace {}")];
    let base = reopened(&compile(&files));
    assert_eq!(call(&base, "m::read", &[]), 0);
    for (body, stage) in [
        ("#fresh #mid schedule(first(),frames:tick())", false),
        ("schedule(#fresh #mid first(),frames:tick())", true),
    ] {
        let edit = json!([{"revise":"m::enqueue","body":format!("{{ {body} }}")}]);
        let report = base.preview_report(&edit, "m::read").err().unwrap();
        let found = report["selectors"][0]["candidates"].as_array().unwrap();
        let fresh = found
            .iter()
            .find(|choice| choice["key"] == "fresh")
            .unwrap();
        assert_eq!(fresh["valid"], stage, "{body}: {fresh}");
        if stage {
            let mut edit = edit;
            edit[0]["targets"] = json!({"tip::up":"fresh"});
            assert_eq!(call(&base.edit(&edit).unwrap(), "m::read", &[]), 0);
        } else {
            let reason = fresh["error"].as_str().unwrap();
            assert!(reason.contains("求值阶段"), "{reason}");
        }
    }
    // 只给外面的 schedule 换标签，新标签仍是有效的候选。
    let files = [
        file("m", &host("#spot schedule(first(),frames:tick())"), false),
        tip("#spot", "replace {}"),
    ];
    let base = reopened(&compile(&files));
    let edit = json!([{"revise":"m::enqueue","body":"{ #fresh schedule(first(),frames:tick()) }"}]);
    let [valid, next] = chosen(&base, edit, "fresh");
    assert_eq!((valid, next), (json!(true), json!(0)));
    // 换到里面的动作上时，只有选中整个调用才同样跳过延迟的求值。标签叠用时以最外面的为键。
    for (labels, key, expected) in [
        ("#fresh", "fresh", [json!(false), json!(1)]),
        ("#fresh", "fresh$expr", [json!(true), json!(0)]),
        ("#fresh #mid", "fresh", [json!(true), json!(0)]),
    ] {
        let body = format!("{{ schedule({labels} first(),frames:tick()) }}");
        let edit = json!([{"revise":"m::enqueue","body":body}]);
        assert_eq!(chosen(&base, edit, key), expected, "{labels} {key}");
    }
    // 内建转换只有整个表达式，没有单独的调用阶段。
    let text = "module m : sim\nvar k:i32=5\nfn one()->i32 { 1 }\n\
                fn choose()->escaping fn()->i32 { k=42; one }\n\
                fn read()->i32 { let z=#at choose()(); k }\n";
    let site = "module tip : sim\npatch up on m.read at #at { replace { 7 } }\n";
    let base = reopened(&compile(&[file("m", text, false), file("tip", site, true)]));
    let edit = json!([{"revise":"m::read","body":"{ let z=#fresh i32(choose()()); k }"}]);
    let [valid, _] = chosen(&base, edit, "fresh");
    assert_eq!(valid, json!(false));
    // 反过来由转换换成普通调用，对应的也是整个调用。
    let text = text.replace("#at choose()()", "#at i32(choose()())");
    let base = reopened(&compile(&[
        file("m", &text, false),
        file("tip", site, true),
    ]));
    let edit = json!([{"revise":"m::read","body":"{ let z=#fresh choose()(); k }"}]);
    assert_eq!(
        chosen(&base, edit.clone(), "fresh$expr"),
        [json!(true), json!(5)]
    );
    assert_eq!(chosen(&base, edit, "fresh"), [json!(false), json!(42)]);
    // 空的 with 夹在标签之间，外面的标签仍是整个调用的键。
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn first()->Row { Row{n:5} }\n\
                fn read()->i32 { let x=#at ((#pick first()) with {}); x.n }\n";
    let site = "module tip : sim\npatch up on m.read at #at { map(v) { v with { n:v.n+1 } } }\n";
    let base = reopened(&compile(&[file("m", text, false), file("tip", site, true)]));
    let body = "{ let x=#fresh ((#pick first()) with {}); x.n }";
    let edit = json!([{"revise":"m::read","body":body}]);
    assert_eq!(chosen(&base, edit, "fresh"), [json!(true), json!(6)]);
    // 移交一个集合时，move 和里面的变量各有节点，两处的标签互不相干。
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn Row.take()->i32 { var xs:[i32]=[7]; let ys=#outer move #at xs; ys[0] }\n\
                fn read()->i32 { Row.take() }\n";
    let site = "module tip : sim\npatch up on m.Row.take at #at { before { let unused=1 } }\n";
    let base = reopened(&compile(&[file("m", text, false), file("tip", site, true)]));
    let body = "{ var xs:[i32]=[7]; let ys=#outer move #fresh xs; ys[0] }";
    let edit = json!([{"revise":"m::Row.take","body":body}]);
    assert_eq!(chosen(&base, edit, "fresh"), [json!(true), json!(7)]);
}

/// 预检报告是否认为这个候选有效，以及提交它之后 read 的结果。
fn chosen(base: &Release, mut edit: Value, key: &str) -> [Value; 2] {
    let report = base.preview_report(&edit, "m::read").err().unwrap();
    let found = report["selectors"][0]["candidates"].as_array().unwrap();
    let choice = found.iter().find(|choice| choice["key"] == key).unwrap();
    edit[0]["targets"] = json!({"tip::up":key});
    let next = base.edit(&edit).unwrap();
    [choice["valid"].clone(), call(&next, "m::read", &[])]
}

/// 选中通知体里的调用时，只看这一条通知。先执行的其他通知属于进入它之前的事，不追踪。
#[test]
fn a_patch_inside_a_notice_does_not_follow_the_notices_before_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { 5 }\n\
                fn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn plain()->i32 { 5 }\nfn read(r:Row)->i32 { plain() }\n";
    let made = "let f:sim fn()->i32=fn(){ #at hook.a(Row{}) }; f()";
    for policy in [
        format!("patch relay on m.plain {{ before {{ set(N) }}, map(v) {{ {made} }} }}"),
        format!(
            "patch relay on m.plain {{ before {{ let unused=1 }}, map(v) {{ {made} }} }}\n\
             patch prime on relay {{ before {{ set(N) }} }}"
        ),
        "patch relay on m.plain { before { set(N) }, map(v) { #at hook.a(Row{}) } }".to_owned(),
        "patch relay on m.plain { map(v) { #at hook.a(Row{}) } }\n\
         patch prime on m.plain { before { set(N) } }"
            .to_owned(),
    ] {
        let project = |n: &str| {
            let policy = format!("module policy : sim\nuse m.*\n{policy}\n").replace('N', n);
            vec![file("m", text, false), file("policy", &policy, true)]
        };
        let base = compile(&project("0"));
        let mut mine = project("0");
        let tip = "module tip : sim\npatch up on policy.relay at #at { map(v) { v+1 } }\n";
        mine.push(file("tip", tip, true));
        let row = [json!({"n":1})];
        assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{policy}");
        let next = merged(&base, &apply(&base, &project("1")), &mine).unwrap();
        assert_eq!(call(&next, "m::read", &row), 43, "{policy}");
    }
}

#[test]
fn a_method_reached_through_installed_code_keeps_its_origin() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nfn keep(r:Row)->i32 { r.n+4 }\n\
                fn read(r:Row)->i32 { r.n }\n";
    let patch = "module tip : sim\npatch up on m.read at #at { map(v) { v+1 } }\n";
    let idle = "module policy : sim\nuse m.*\nfn idle()->i32 { 0 }\n";
    let row = [json!({"n":1})];
    for (body, extra, policy) in [
        (
            "let cb=same(); #at cb(r)",
            "fn same(f:escaping fn(Row)->i32=Row.rank)->escaping fn(Row)->i32 { f }\n",
            "",
        ),
        (
            "let cb=#pick keep; #at cb(r)",
            "",
            "patch prepare on m.read at #pick { map(v) { Row.rank } }\n",
        ),
    ] {
        let with = |first: &str| {
            let method = format!("fn Row.rank(self:Row)->i32 {{ {first} }}\n");
            let text = text.replace("{ r.n }", &format!("{{ {body} }}"));
            vec![
                file("m", &(text + &method + extra), false),
                file("policy", &(idle.to_owned() + policy), true),
            ]
        };
        let base = [file("m", text, false), file("policy", idle, true)];
        let [left, right] = forked(&base, with);
        for (from, into) in [(&left, &right), (&right, &left)] {
            let mut mine = with("5");
            mine.push(file("tip", patch, true));
            assert_eq!(call(&apply(from, &mine), "m::read", &row), 6, "{body}");
            let error = merged(from, into, &mine).err().expect(body);
            assert!(
                error.contains("tip::up") && error.contains("m::Row.rank"),
                "{error}"
            );
        }
    }
}

#[test]
fn a_patch_in_deferred_code_notices_which_branch_wrote_before_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                var k:i32=0\nvar answer:i32=0\nfn read(r:Row)->i32 { run(r); answer }\n\
                fn run(r:Row) { defer { answer=#at hook.a(r) }; let z=1; BODY }\n";
    for (body, from, to, kept) in [
        (
            "if k==1 { hook.a=Row.rank } else {}",
            "{ hook.a=Row.rank } else {}",
            "{} else { hook.a=Row.rank }",
            false,
        ),
        // 前一项条件不成立时，后一项里的写入不执行。
        (
            "if { false }, { hook.a=Row.rank; false } {}",
            "{ false }, { hook.a=Row.rank; false }",
            "{ hook.a=Row.rank; false }, { false }",
            false,
        ),
        // 提前返回之后仍会执行清理代码，但没有执行到后面的写入。
        ("if k==0 { return }; hook.a=Row.rank", "k==0", "k==1", false),
        ("if k==1 { hook.a=Row.rank } else {}", "z=1", "z=2", true),
    ] {
        let text = text.replace("BODY", body);
        followed_with(&text, "run", [""; 2], [from, to], kept);
    }
    // 补丁从一条引入语句挪到另一条，与初值里的提前返回或写入的先后改变了。
    let promote = "fn promote() { hook.a=Row.rank }\n";
    let early = "#first: let x=0; #second: let y={ if r.n==1 { return }; 0 }; hook.a=keep";
    let written = "#first: let x={ hook.a=keep; 0 }; #second: let y=0;";
    for (body, advice, from, to) in [
        (early, "after", "second", "first"),
        (written, "before", "first", "second"),
    ] {
        let text = text.replace("BODY", body) + promote;
        let policy = |site: &str| {
            format!(
                "module policy : sim\nuse m.*\npatch prime on m.run at #{site} {{ {advice} {{ promote() }} }}\n"
            )
        };
        let [before, after] = [policy(from), policy(to)];
        let same = ["#first", "#first"];
        followed_with(&text, "run", [&before, &after], same, false);
    }
}

#[test]
fn a_patch_inside_a_returned_function_notices_what_ran_around_it() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\nvar k:i32=0\n\
                fn set(n:i32) { hook.a=if n==0 { keep } else { Row.rank } }\n\
                fn pure(n:i32)->i32 { n }\n\
                fn plain()->escaping sim fn()->i32 { fn(){ 5 } }\n\
                struct Saved { f:escaping sim fn()->i32=fn(){ 5 } }\nvar saved:Saved=Saved{}\n\
                fn make()->escaping sim fn()->i32 { BODY }\n\
                fn read(r:Row)->i32 { let f=#forward FROM(); f() }\n";
    let inner = "let f:escaping sim fn()->i32=fn(){ #at hook.a(Row{}) };";
    let relay = format!("patch relay on m.read at #forward {{ map(v) {{ {inner} f }} }}");
    // 装在通知体入口上的补丁后执行，读取通知体留下的状态。
    let wrapped = |when: &str, body: &str| {
        format!(
            "patch relay {when}on m.read at #forward {{ map(v) {{ {body} }} }}\n\
             patch prime on relay {{ after {{ set(k) }} }}\n\
             patch adjust on relay at #seed {{ map(v) {{ v+0 }} }}"
        )
    };
    let row = [json!({"n":1})];
    for (host, body, policy, to, kept) in [
        // 补丁决定里面的写入是否执行。
        (
            "m.make",
            format!("let z=#seed {{ hook.a=Row.rank; 0 }}; {inner} f"),
            "patch prepare when k==0 on m.make at #seed { replace { 0 } }".to_owned(),
            ["k==0", "k==1"],
            false,
        ),
        // 提前返回时，后面的写入不执行。
        (
            "m.make",
            format!("{inner} if #seed pure(0)==0 {{ return f }}; hook.a=Row.rank; f"),
            "patch prepare on m.make at #seed { map(v) { v+0 } }".to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 外层是补丁时，它的入口上还有补丁。
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            format!("{relay}\npatch prime on relay {{ before {{ set(0) }} }}"),
            ["set(0)", "set(1)"],
            false,
        ),
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            format!("{relay}\npatch prime on relay {{ after {{ set(0) }} }}"),
            ["set(0)", "set(1)"],
            false,
        ),
        // 外层补丁先改写状态，入口上后执行的补丁再读取它。
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            format!(
                "{}\npatch prime on relay {{ after {{ set(k) }} }}\n\
                 patch adjust on relay at #seed {{ map(v) {{ v+0 }} }}",
                relay.replace("map(v) { let", "map(v) { k=#seed pure(0); let")
            ),
            ["v+0", "v+1"],
            false,
        ),
        // 写入之后才提前返回，两条路径没有区别。
        (
            "m.make",
            format!("{inner} hook.a=keep; if #seed pure(0)==0 {{ return f }}; f"),
            "patch prepare on m.make at #seed { map(v) { v+0 } }".to_owned(),
            ["v+0", "v+1"],
            true,
        ),
        // 引入语句总是恰好执行一次，包住它的补丁与后面的写入无关。
        (
            "m.make",
            format!("{inner} #write: let t=0; hook.a=keep; f"),
            "patch prepare on m.make at #write { around { let z=0; next() } }".to_owned(),
            ["z=0", "z=1"],
            true,
        ),
        // 解构得到的分量没有用来判断。
        (
            "m.make",
            format!("{inner} let (a,b)=(#seed pure(0),1); hook.a=keep; f"),
            "patch prepare on m.make at #seed { map(v) { v+0 } }".to_owned(),
            ["v+0", "v+1"],
            true,
        ),
        // 先执行的补丁读不到初值里面的改动，后执行的可以。
        (
            "m.make",
            format!("{inner} #write: let t={{ k=#seed pure(0); 0 }}; f"),
            "patch prepare on m.make at #write { before { set(k) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            true,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ k=#seed pure(0); 0 }}; f"),
            "patch prepare on m.make at #write { after { set(k) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 初值提前返回时，后执行的补丁不会执行。
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { after { set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { before { set(0) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            true,
        ),
        // 入口上后执行的补丁读到通知体执行完的结果，与条件的名字无关。
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            wrapped("when #a (k==0) ", &format!("k=#seed pure(0); {inner} f")),
            ["v+0", "v+1"],
            false,
        ),
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            wrapped("when #z (k==0) ", &format!("k=#seed pure(0); {inner} f")),
            ["v+0", "v+1"],
            false,
        ),
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            wrapped(
                "",
                &format!(
                    "saved.f=fn(){{ #at hook.a(Row{{}}) }}; if #seed pure(0)==0 {{ return saved.f }}; k=1; saved.f"
                ),
            ),
            ["v+0", "v+1"],
            false,
        ),
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            wrapped("", &format!("let unused=#seed pure(0); k=0; {inner} f")),
            ["v+0", "v+1"],
            true,
        ),
        // 实参提前返回时，调用上的补丁不会执行。整个调用表达式上的补丁先执行。
        (
            "m.make",
            format!("{inner} let t=#write pure({{ if #seed pure(0)==0 {{ return f }}; 0 }}); f"),
            "patch prepare on m.make at #write { before { set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} let t=#write pure({{ if #seed pure(0)==0 {{ return f }}; 0 }}); f"),
            "patch prepare on m.make at expr #write { before { set(0) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            true,
        ),
        // 调用自己写入的变量，由后执行的补丁读取。
        (
            "m.make",
            format!(
                "{inner} var t=0; let put:fn(inout i32,i32)->i32=fn(x:inout i32,n:i32){{ x=n; n }}; let z=#write put(&t,#seed pure(0)); f"
            ),
            "patch prepare on m.make at #write { after { set(host.t) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // around 不分 next 之前和之后，只在之前写入时也保守地要求确认。
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { set(0); next() } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { next(); set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 入口上的补丁用到通知体的返回值。
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            "patch relay on m.read at #direct { map(v) {\n\
             saved.f=fn(){ #at hook.a(Row{}) }; #seed pure(0) } }\n\
             patch prime on relay { after(x) { set(x) } }\n\
             patch adjust on relay at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 写入来自装在 next 上，或装在整条补丁入口上的补丁。最后一例写入在前，属于保守拒绝。
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { #pass next() } }\n\
             patch tail on prepare at #pass { after { set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { #pass next() } }\n\
             patch tail on prepare { after { set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { #pass next() } }\n\
             patch tail on prepare at #pass { before { set(0) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 不细分补丁有没有用到通知体的返回值，保守地要求确认。
        (
            "policy.relay",
            "fn(){ 5 }".to_owned(),
            "patch relay on m.read at #direct { map(v) {\n\
             saved.f=fn(){ #at hook.a(Row{}) }; #seed pure(0) } }\n\
             patch prime on relay { after { let z=#inside pure(0); set(0) } }\n\
             patch child on prime at #inside { map(n) { n } }\n\
             patch adjust on relay at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { if k==0 { #pass next() } else { next() } } }\n\
             patch tail on prepare at #pass { after { set(1) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
        // 补丁体内部不分先后，这里的写入虽然早于 next，也保守地要求确认。
        (
            "m.make",
            format!("{inner} #write: let t={{ if #seed pure(0)==0 {{ return f }}; 0 }}; f"),
            "patch prepare on m.make at #write { around { #setup: let z=0; next() } }\n\
             patch tail on prepare at #setup { after { set(0) } }\n\
             patch quiet on m.make at #seed { map(v) { v+0 } }"
                .to_owned(),
            ["v+0", "v+1"],
            false,
        ),
    ] {
        let from = if host == "m.make" { "make" } else { "plain" };
        let mut text = text.replace("BODY", &body).replace("FROM", from);
        if policy.contains("#direct") {
            text = text.replace(
                "let f=#forward plain(); f()",
                "let z=#direct pure(0); saved.f()",
            );
        }
        let project = |policy: &str| {
            let policy = format!("module policy : sim\nuse m.*\n{policy}\n");
            vec![file("m", &text, false), file("policy", &policy, true)]
        };
        assert_eq!(policy.matches(to[0]).count(), 1, "{policy}");
        let [before, after] = [policy.clone(), policy.replace(to[0], to[1])].map(|x| project(&x));
        let patch = format!("module tip : sim\npatch up on {host} at #at {{ map(v) {{ v+1 }} }}\n");
        let base = compile(&before);
        let mut mine = before.clone();
        mine.push(file("tip", &patch, true));
        assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{policy}");
        match merged(&base, &apply(&base, &after), &mine) {
            Ok(next) => {
                assert!(kept, "{policy}");
                assert_eq!(call(&next, "m::read", &row), 6, "{policy}");
            }
            Err(error) => {
                let expected = error.contains("tip::up 选中的 at 含义已变");
                assert!(!kept && expected, "{policy}: {error}");
            }
        }
        if let Ok(next) = merged(&base, &apply(&base, &mine), &after) {
            assert_eq!(call(&next, "m::read", &row), 6, "{policy}");
        }
    }
}

/// 上游的改动有没有真的换掉被调函数。两种都要求确认，Cautious 是约定的保守判断。
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Changed,
    Cautious,
}

#[test]
fn a_patch_condition_that_calls_outside_changes_later_calls() {
    use Outcome::{Cautious, Changed};
    let text = "module m : sim\nstruct Row { n:i32=1 }\nextern fn pulse(n:i32)->i32\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                struct Held { a:escaping fn(Row)->i32=keep }\nvar hook:Held=Held{}\n\
                enum Price { Free }\n\
                fn pure(n:i32)->i32 { n }\nvar answer:i32=0\n\
                fn choose(n:i32)->escaping fn(Row)->i32 { if n==0 { keep } else { Row.rank } }\n\
                fn set(n:i32) { hook.a=choose(n) }\nfn run(r:Row) { RUN }\n\
                fn read(r:Row)->i32 { READ }\n";
    // 每次外调返回上一次的实参。
    let call = |release: &Release| {
        let last = std::sync::atomic::AtomicI64::new(0);
        let mut instance = release.instantiate().unwrap();
        instance.set_extern_handler(Some(std::sync::Arc::new(move |_, args| {
            Some(Ok(json!(last.swap(args[0].as_i64()?, Relaxed))))
        })));
        instance.invoke("m::read", &[json!({"n":1})]).unwrap()
    };
    let around = "#seed { let cb=choose(pulse(0)); #at cb(r) }";
    let before = "let z=#seed pure(0); let cb=choose(pulse(0)); #at cb(r)";
    let deferred = "defer { let cb=choose(pulse(0)); answer=#at cb(r) }; \
                    #write: let t={ if #seed pure(0)==0 { return }; 0 };";
    let prepare =
        |advice: &str| format!("patch prepare when pulse(0)==0 on m.read at #seed {{ {advice} }}");
    let relay = "patch relay on m.read at #seed { around(n) { next(#at hook.a(Row{})) } }";
    each(
        &[
            (
                "m.read",
                before,
                prepare("before { let q=0 }"),
                ["pulse(0)", "pulse(1)"],
                Changed,
            ),
            (
                "m.read",
                before,
                prepare("after { let q=0 }"),
                ["pulse(0)", "pulse(1)"],
                Changed,
            ),
            // 通知体后执行，条件仍先算出。
            (
                "m.read",
                around,
                prepare("after { let q=0 }"),
                ["pulse(0)", "pulse(1)"],
                Changed,
            ),
            // 选中的调用在补丁里面，补丁自己的条件先算出。
            (
                "policy.relay",
                "#forward pure(0)",
                "patch relay when pulse(#seed pure(0))==0 on m.read at #forward {\n\
                 map(v) { let cb=choose(pulse(0)); #at cb(Row{}) } }\n\
                 patch adjust on relay at #seed { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
            // 以下几例实际没有换掉函数。条件会外调时整组补丁一起比较，保守地要求确认。
            (
                "policy.relay",
                "#seed pure(0)",
                format!("{relay}\npatch prime when pulse(0)==0 on relay {{ after {{ set(0) }} }}"),
                ["set(0)", "set(1)"],
                Cautious,
            ),
            (
                "m.run",
                "run(r); answer",
                "patch prepare when pulse(0)==0 on m.run at #write { after { let q=0 } }\n\
                 patch quiet on m.run at #seed { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Cautious,
            ),
            // 数值调整和新增的匹配分支先算出原值或匹配输入，再判断条件。
            (
                "m.run",
                "run(r); answer",
                "patch prepare on m.run at #write { around { let z=#meter { next(); 0 }; } }\n\
                 patch tail when pulse(1)==0 on prepare at #meter { add 1 }\n\
                 patch quiet on m.run at #seed { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
            (
                "m.run",
                "run(r); answer",
                "extend Price { Extra else Price.Free }\n\
                 patch prepare on m.run at #write { around {\n\
                 let z=match ({ next(); Price.Extra }) { Price.Free=>0 }; } }\n\
                 patch tail when pulse(1)==0 on prepare at match Price { case Price.Extra { 1 } }\n\
                 patch quiet on m.run at #seed { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
            (
                "policy.relay",
                "let z=#seed pure(0); saved.f()",
                "patch relay on m.read at #seed { map(v) {\n\
                 saved.f=fn(){ let cb=choose(pulse(0)); #at cb(Row{}) };\n\
                 answer=#inside pure(0); 0 } }\n\
                 patch prime when pulse(answer)==0 on relay { add 1 }\n\
                 patch adjust on relay at #inside { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
            (
                "m.read",
                around,
                "patch prepare when pulse(0)==1 on m.read at #seed { add 1 }".to_owned(),
                ["pulse(0)", "pulse(1)"],
                Cautious,
            ),
            (
                "m.read",
                around,
                format!(
                    "{}\npatch prime on prepare {{ before {{ set(0) }} }}",
                    prepare("after { let q=0 }")
                ),
                ["set(0)", "set(1)"],
                Cautious,
            ),
            (
                "policy.relay",
                "#seed pure(0)",
                format!(
                    "{relay}\npatch prime when pulse(0)==0 on relay {{ after {{ set(0) }} }}\n\
                     patch twice on prime {{ around {{ next(); next() }} }}"
                ),
                ["set(0)", "set(1)"],
                Cautious,
            ),
            // 新增分支的条件不成立时，退回原有分支继续匹配，条件已经算过。
            (
                "policy.relay",
                "#seed pure(0)",
                "extend Price { Extra else Price.Free }\n\
                 patch relay on m.read at #seed { map(v) { match (Price.Extra) {\n\
                 Price.Free=>{ let cb=choose(pulse(0)); #at cb(Row{}) } } } }\n\
                 patch tail when pulse(0)==1 on relay at match Price { case Price.Extra { 0 } }"
                    .to_owned(),
                ["pulse(0)==1", "pulse(1)==1"],
                Changed,
            ),
            (
                "policy.relay",
                "let z=#seed pure(0); saved.f()",
                "patch relay on m.read at #seed { map(v) {\n\
                 saved.f=fn(){ let cb=choose(pulse(0)); #at cb(Row{}) }; #inside pure(0) } }\n\
                 patch prime when pulse(0)==0 on relay { add 1 }\n\
                 patch adjust on relay at #inside { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Cautious,
            ),
            // around 里的匹配先试过新增分支的条件，再退回原有分支进入 next。
            (
                "policy.relay",
                "#seed pure(0)",
                "extend Price { Extra else Price.Free }\n\
                 patch relay on m.read at #seed { map(v) { let cb=choose(pulse(0)); #at cb(Row{}) } }\n\
                 patch prime on relay { around { match (Price.Extra) { Price.Free=>next() } } }\n\
                 patch tail when pulse(0)==1 on prime at match Price { case Price.Extra { 0 } }"
                    .to_owned(),
                ["pulse(0)==1", "pulse(1)==1"],
                Changed,
            ),
            // 匹配输入写下条件要读的状态，或决定条件有没有算过。
            (
                "policy.relay",
                "#seed pure(0)",
                "extend Price { Extra else Price.Free }\n\
                 patch relay on m.read at #seed { map(v) {\n\
                 match ({ answer=#inside pure(0); Price.Extra }) {\n\
                 Price.Free=>{ let cb=choose(pulse(0)); #at cb(Row{}) } } } }\n\
                 patch tail when pulse(answer)==1 on relay at match Price { case Price.Extra { 0 } }\n\
                 patch adjust on relay at #inside { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
            (
                "policy.relay",
                "#seed pure(0)",
                "extend Price { Extra else Price.Free }\n\
                 patch relay on m.read at #seed { map(v) {\n\
                 match (if #inside pure(0)==0 { Price.Free } else { Price.Extra }) {\n\
                 Price.Free=>{ let cb=choose(pulse(0)); #at cb(Row{}) } } } }\n\
                 patch tail when pulse(1)==1 on relay at match Price { case Price.Extra { 0 } }\n\
                 patch adjust on relay at #inside { map(v) { v+0 } }"
                    .to_owned(),
                ["v+0", "v+1"],
                Changed,
            ),
        ],
        |&(host, body, ref policy, to, expected)| {
            let run = if host == "m.run" { deferred } else { "" };
            let mut text = text.replace("RUN", run).replace("READ", body);
            if policy.contains("saved") {
                text += "struct Saved { f:escaping sim fn()->i32=fn(){ 5 } }\nvar saved:Saved=Saved{}\n";
            }
            assert_eq!(policy.matches(to[0]).count(), 1, "{policy}");
            let project = |policy: &str| {
                let policy = format!("module policy : sim\nuse m.*\n{policy}\n");
                vec![file("m", &text, false), file("policy", &policy, true)]
            };
            let [before, after] =
                [policy.clone(), policy.replace(to[0], to[1])].map(|policy| project(&policy));
            let tip =
                format!("module tip : sim\npatch up on {host} at #at {{ map(v) {{ v+1 }} }}\n");
            let base = compile(&before);
            let mut mine = before.clone();
            mine.push(file("tip", &tip, true));
            assert_eq!(call(&apply(&base, &mine)), 6, "{policy}");
            let upstream = apply(&base, &after);
            let alone = if expected == Changed { 42 } else { 5 };
            assert_eq!(call(&upstream), alone, "{policy}");
            let error = merged(&base, &upstream, &mine).err().expect(policy);
            assert!(error.contains("tip::up 选中的 at 含义已变"), "{policy}: {error}");
            if let Ok(next) = merged(&base, &apply(&base, &mine), &after) {
                assert_eq!(call(&next), 6, "{policy}");
            }
        },
    );
}

#[test]
fn a_patch_notices_what_an_added_branch_reads_from_the_input() {
    let text = "module m : sim\nstruct Row { n:i32=1 }\nenum Price { Free }\n\
                fn keep(r:Row)->i32 { 5 }\nfn Row.rank(self:Row)->i32 { 42 }\n\
                fn pure(n:i32)->i32 { n }\n\
                fn choose(n:i32)->escaping fn(Row)->i32 { if n==0 { keep } else { Row.rank } }\n\
                fn read(r:Row)->i32 { #forward pure(0) }\n";
    let row = [json!({"n":1})];
    // 新增的分支使用负载，或按负载决定是否命中。
    for branch in [
        "case Price.Extra(n) { choose(n) }",
        "case Price.Extra(1) { choose(1) }",
    ] {
        let project = |n: i32| {
            let policy = format!(
                "module policy : sim\nuse m.*\nextend Price {{ Extra(n:i32) else Price.Free }}\n\
                 patch relay on m.read at #forward {{ map(v) {{\n\
                 let cb=match (Price.Extra(#inside pure(0))) {{ Price.Free=>choose(0) }};\n\
                 #at cb(Row{{}}) }} }}\n\
                 patch tail on relay at match Price {{ {branch} }}\n\
                 patch adjust on relay at #inside {{ map(v) {{ v+{n} }} }}\n"
            );
            vec![file("m", text, false), file("policy", &policy, true)]
        };
        let tip = "module tip : sim\npatch up on policy.relay at #at { map(v) { v+1 } }\n";
        let base = compile(&project(0));
        let mut mine = project(0);
        mine.push(file("tip", tip, true));
        assert_eq!(call(&apply(&base, &mine), "m::read", &row), 6, "{branch}");
        let upstream = apply(&base, &project(1));
        assert_eq!(call(&upstream, "m::read", &row), 42, "{branch}");
        let error = merged(&base, &upstream, &mine).err().expect(branch);
        assert!(error.contains("tip::up 选中的 at 含义已变"), "{error}");
        if let Ok(next) = merged(&base, &apply(&base, &mine), &project(1)) {
            assert_eq!(call(&next, "m::read", &row), 6, "{branch}");
        }
    }
}
