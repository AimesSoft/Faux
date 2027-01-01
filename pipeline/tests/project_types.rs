//! 在已有模块里新增结构和枚举，不改变原有声明的引入身份、绑定和活动状态。
//! 每次派生后都从归档重开，确认记录足以继续编辑。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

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

fn names(release: &Release) -> Vec<String> {
    let all = release.inspect("").unwrap();
    ["definitions", "packages", "members"]
        .iter()
        .flat_map(|field| all[field].as_array().unwrap().clone())
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
}

/// 基础版的每个定义都仍在，来源和补丁位置逐项不变。
fn retained(base: &Release, next: &Release) {
    for name in names(base) {
        let (old, new) = (base.inspect(&name).unwrap(), next.inspect(&name).unwrap());
        assert_eq!(old["origin"], new["origin"], "{name}");
        for field in ["editableTarget", "introducedTarget", "editableTargetOrigin"] {
            assert_eq!(old[field], new[field], "{name} {field}");
        }
    }
    let impact = base.impact(next);
    for field in ["reintroduced", "removed"] {
        assert_eq!(impact[field], json!([]), "{impact}");
    }
    assert_eq!(impact["members"]["removed"], json!([]), "{impact}");
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

fn written(release: &Release, text: &str, name: &str) -> String {
    let info = release.inspect(name).unwrap();
    let range: std::ops::Range<usize> =
        serde_json::from_value(info["projectSource"]["range"].clone()).unwrap();
    text[range].to_owned()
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

const LEVEL: &str = "enum Level { Low, High(Band) }";
const BAND: &str = "struct Band { floor: i32 = 7, next: [Level] = [] }";

#[test]
fn a_type_at_any_position_keeps_the_running_state() {
    let base = compile(&layered());
    let both = format!("{LEVEL}\n{BAND}");
    let texts = insertions(SERVICE, &both);
    let crlf = SERVICE.replace('\n', "\r\n") + "\r\n// 说明\r\n" + &both.replace('\n', "\r\n");
    for text in texts.into_iter().chain([crlf]) {
        let mut files = layered();
        files[0].text = text.clone();
        let next = apply(&base, &files);
        retained(&base, &next);
        assert_eq!(
            base.impact(&next)["members"]["added"],
            json!([
                "service::Band.floor",
                "service::Band.next",
                "service::Level.High",
                "service::Level.Low"
            ])
        );
        assert_eq!(written(&next, &text, "service::Level"), LEVEL);
        assert_eq!(written(&next, &text, "service::Band"), BAND);
        assert_eq!(
            written(&next, &text, "service::Band.floor"),
            "floor: i32 = 7"
        );
        for name in [
            "service::Band",
            "service::Band.floor",
            "service::Level.High",
        ] {
            assert!(origin(&next, name)["addition"].is_string(), "{name}");
        }
        let mut live = base.instantiate().unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 10);
    }
}

const SHAPES: &str = r#"module shapes : sim
interface Score { fn score(self)->i32 }
struct Row { n:i32=1 }
enum Grade { Low, High(i32) }
registry Rows:Row
form entry for Rows { count:n }
impl Score for Row { fn score(self)->i32 { self.n + 10 } }
extend Row { margin:i32=({ let f = fn(x:i32) { x + 2 }; f(3) }) }
entry first count 3
define Rows.second = Row { n:4 }
extend Grade { Top(x:i32) else Grade.High(x+1) }
var tally<T: Score>:i32 = 0
fn total<T: Score>(row:T)->i32 { row.score() }
fn read()->i32 { total(Row{}) + Row{}.margin }
fn rows()->i32 { Rows[Rows.first].n * 10 + Rows[Rows.second].n }
fn grade(g:Grade)->i32 { match g { Grade.Low => 1, Grade.High(n) => n, Grade.Top(n) => n * 100 } }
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
    let base = compile(&source(SHAPES));
    let probes = ["read", "rows", "slot"].map(|name| format!("shapes::{name}"));
    let results = probes.each_ref().map(|name| call(&base, name, &[]));
    assert_eq!(results, [json!(1116), json!(34), json!(1)]);
    // 新类型自己也有默认值中的匿名函数、变体回退和同批加入的方法。
    let added = "struct Item { cost:i32=({ let f = fn(x:i32) { x * 2 }; f(4) }), row:Row=Row{} }\n\
                 enum Pick { One, Many(n:i32) else Pick.One }\n\
                 fn Item.price(self:Item)->i32 { self.cost + self.row.score() }";
    for text in insertions(SHAPES, added) {
        let next = apply(&base, &source(&text));
        retained(&base, &next);
        for (name, expected) in probes.iter().zip(&results) {
            assert_eq!(&call(&next, name, &[]), expected, "{name}\n{text}");
        }
        let used = text.replace("{ tally<Row> += 1; tally<Row> }", "{ Item{}.price() }");
        let last = apply(&next, &source(&used));
        retained(&next, &last);
        assert_eq!(call(&last, "shapes::slot", &[]), 19);
    }
}

#[test]
fn defaults_and_fallbacks_of_an_added_type_can_be_revised_later() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!(
        "{SERVICE}struct Band {{ floor: i32 = 7, ceiling: i32 = ({{ let f = fn(x: i32) {{ x + 1 }}; f(8) }}) }}\n\
         enum Pick {{ One, Many(n: i32) else Pick.One }}\n\
         fn Band.width(self: Band) -> i32 {{ self.ceiling - self.floor }}\n\
         fn width() -> i32 {{ Band {{}}.width() }}\n"
    );
    let first = apply(&base, &files);
    retained(&base, &first);
    assert_eq!(call(&first, "service::width", &[]), 2);
    let floor = "service::Band.floor";
    let ceiling = "service::Band.ceiling";
    let introduced = first.inspect(floor).unwrap()["introducedBody"].clone();
    assert_eq!(introduced, first.inspect(floor).unwrap()["editableBody"]);
    let lambda = first.inspect(ceiling).unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    // 改文本、改结构化的体、给默认值加补丁，都不改变类型的来源。
    files[0].text = files[0].text.replace("= 7", "= 3");
    let second = apply(&first, &files);
    retained(&first, &second);
    assert_eq!(call(&second, "service::width", &[]), 6);
    let third = second
        .edit(&json!([
            {"revise":lambda,"body":"{ x + 2 }"},
            {"patch":"rule::raised","target":ceiling,"op":"add","value":10}
        ]))
        .unwrap();
    let third = reopened(&third);
    retained(&second, &third);
    assert_eq!(call(&third, "service::width", &[]), 17);
    let text = third.project_files().unwrap();
    assert_eq!(text[0].text, files[0].text.replace("x + 1", "x + 2"));
    // 再插入另一个类型和函数，已有的追加记录和补丁都沿用。
    let mut files = text;
    files[0].text = files[0].text.replace(
        "struct Band",
        "enum Side { Left, Right }\nfn side() -> Side { Side.Left }\nstruct Band",
    );
    let fourth = apply(&third, &files);
    retained(&third, &fourth);
    assert_eq!(call(&fourth, "service::width", &[]), 17);
    let info = fourth.inspect(floor).unwrap();
    assert_eq!(info["introducedBody"], introduced);
    assert_ne!(info["editableBody"], introduced);
    assert_eq!(
        fourth.inspect("rule::raised").unwrap()["editableTarget"]["owner"],
        ceiling
    );
}

#[test]
fn a_type_and_a_method_named_like_its_field_can_be_added_together() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!(
        "{SERVICE}fn Band.floor(self: Band) -> i32 {{ self.floor * 2 }}\n\
         struct Band {{ floor: i32 = 7 }}\nfn both() -> i32 {{ Band {{}}.floor * 100 + Band {{}}.floor() }}\n"
    );
    let next = apply(&base, &files);
    retained(&base, &next);
    assert_eq!(call(&next, "service::both", &[]), 714);
    let member = "service::Band.#member.floor";
    let method = "service::Band.floor";
    assert_ne!(origin(&next, member), origin(&next, method));
    let edits = json!([
        {"patch":"rule::field","target":member,"op":"add","value":1},
        {"patch":"rule::method","target":method,"op":"add","value":5}
    ]);
    let layered = reopened(&next.edit(&edits).unwrap());
    assert_eq!(call(&layered, "service::both", &[]), 821);
    for (patch, target) in [("rule::field", member), ("rule::method", method)] {
        let info = layered.inspect(patch).unwrap();
        assert_eq!(info["editableTarget"]["owner"], target);
        assert_eq!(info["introducedTarget"]["owner"], target);
    }
    // 目标互换后仍各自记得最初选中的是字段还是方法。
    let moved = json!([
        {"retarget":"rule::field","target":method,"key":"$entry"},
        {"retarget":"rule::method","target":member,"key":"$entry"}
    ]);
    let moved = reopened(&layered.edit(&moved).unwrap());
    assert_eq!(call(&moved, "service::both", &[]), 1225);
    for (patch, target) in [("rule::field", member), ("rule::method", method)] {
        let info = moved.inspect(patch).unwrap();
        assert_eq!(info["introducedTarget"]["owner"], target);
        assert_eq!(origin(&moved, patch), origin(&layered, patch));
    }
}

#[test]
fn moving_a_patch_off_an_added_type_keeps_the_identity_of_the_patch() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!(
        "{SERVICE}fn level(n: i32) -> i32 {{ n }}\nstruct Band {{ floor: i32 = 7 }}\n\
         enum Pick {{ One(i32), Many(n: i32) else Pick.One(#a level(n) + #b level(1)) }}\n"
    );
    let added = apply(&base, &files);
    files.push(file(
        "layer",
        "module layer : sim\npatch floor on service.Band.floor { map(v) { v + 1 } }\n\
         patch many on service.Pick.Many at #a { map(v) { v + 2 } }\n\
         patch outer on layer.many { map(v) { v + 3 } }\n",
        true,
    ));
    let first = apply(&added, &files);
    // 目标的来源记在引入记录里，移走以后补丁自己的来源不变，包着它的子句也不变。
    for (patch, owner, target, key) in [
        (
            "layer::floor",
            "service::Band.floor",
            "service::decode",
            "$entry",
        ),
        (
            "layer::many",
            "service::Pick.Many",
            "service::Pick.Many",
            "b",
        ),
        ("layer::outer", "layer::many", "layer::floor", "$entry"),
    ] {
        assert_eq!(
            first.inspect(patch).unwrap()["editableTarget"]["owner"],
            owner
        );
        let moved = json!([{"retarget":patch,"target":target,"key":key}]);
        let moved = reopened(&first.edit(&moved).unwrap());
        for name in ["layer::floor", "layer::many", "layer::outer"] {
            assert_eq!(origin(&moved, name), origin(&first, name), "{patch} {name}");
        }
        assert_eq!(
            moved.inspect(patch).unwrap()["introducedTargetOrigin"],
            origin(&first, owner)
        );
    }
}

#[test]
fn withdrawing_renaming_or_reshaping_a_type_still_creates_a_new_identity() {
    let base = compile(&layered());
    let with = |types: &str| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}{types}\n");
        files
    };
    let band = "struct Band { floor: i32 = 7 }";
    let added = apply(&base, &with(band));
    let mut live = added.instantiate().unwrap();
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 5);
    let retarget = json!([{"retarget":"rule::double","target":"service::decode","key":"$entry"}]);
    for types in [
        "",
        "struct Range { floor: i32 = 7 }",
        "struct Band { floor: i32 = 7, top: i32 = 9 }",
        "struct Band { base: i32 = 7 }",
        "unique struct Band { floor: i32 = 7 }",
        "enum Band { floor(i32) }",
        "private struct Band { floor: i32 = 7 }",
        "struct Range { floor: i32 = 7 }\nstruct Side { n: i32 }",
    ] {
        assert!(derive(&added, &with(types), json!([])).is_err(), "{types}");
        let next = reopened(&derive(&added, &with(types), retarget.clone()).unwrap());
        assert_ne!(origin(&next, RECEIVE), origin(&added, RECEIVE), "{types}");
        let blocked = live.prepare_project(&added, &next, Default::default());
        let error = blocked.map(|_| ()).unwrap_err().to_string();
        assert!(
            error.contains("service::connection") && error.contains("同名异源"),
            "{error}"
        );
    }
    assert_eq!(live.invoke(RECEIVE, &[json!("two")]).unwrap(), 10);
}

#[test]
fn a_recreated_type_does_not_take_over_values_of_the_old_one() {
    // 类型的值存放在另一个模块的状态里。host 自己没有状态。
    let host = "module host : sim\nfn unit()->i32 { 1 }\n";
    let band = "struct Band { floor:i32=7 }\n";
    let store = "module store : sim\nvar kept:host.Band=default\nfn bump()->i32 { kept.floor += 1; kept.floor }\n";
    let base = compile(&[file("host", host, false)]);
    let with = |types: &str, store: &str| {
        vec![
            file("host", &format!("{host}{types}"), false),
            file("store", store, true),
        ]
    };
    let added = apply(&base, &with(band, store));
    retained(&base, &added);
    let mut live = added.instantiate().unwrap();
    assert_eq!(live.invoke("store::bump", &[]).unwrap(), 8);
    // 与另一个类型同批加入不影响已有的值。
    let wider = apply(
        &added,
        &with(&format!("struct Other {{ n:i32 }}\n{band}"), store),
    );
    retained(&added, &wider);
    let plan = live
        .prepare_project(&added, &wider, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("store::bump", &[]).unwrap(), 9);

    // 先删除，再写回逐字相同的类型。
    let gone = "module store : sim\nfn bump()->i32 { 0 }\n";
    let removed = apply(&added, &with("", gone));
    let again = apply(&removed, &with(band, store));
    assert_eq!(
        again.project_files().unwrap(),
        added.project_files().unwrap()
    );
    for name in ["host::Band", "host::Band.floor", "store::kept"] {
        assert_ne!(origin(&again, name), origin(&added, name), "{name}");
    }
    let mut live = added.instantiate().unwrap();
    assert_eq!(live.invoke("store::bump", &[]).unwrap(), 8);
    let error = live
        .prepare_release(&again, Default::default())
        .map(|_| ())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("store::kept") && error.contains("同名异源"),
        "{error}"
    );
}

#[test]
fn types_from_two_branches_keep_apart_every_module_that_uses_them() {
    let base = compile(&layered());
    let branches = ["7", "8"].map(|floor| {
        let mut files = layered();
        let types = format!(
            "struct Band {{ floor: i32 = {floor}, top: i32 = ({{ let f = fn(x: i32) {{ x }}; f(1) }}) }}\n\
             enum Pick {{ One, Many(n: i32) else Pick.One }}\n"
        );
        files[0].text = format!("{SERVICE}{types}");
        let next = apply(&base, &files);
        // 随后改成同样的内容，来源仍然不同。
        files[0].text = files[0].text.replace("= 8", "= 7");
        match floor {
            "8" => apply(&next, &files),
            _ => next,
        }
    });
    assert_eq!(
        branches[0].project_files().unwrap(),
        branches[1].project_files().unwrap()
    );
    let users = json!([
        {"path":"a.fox","add":"module a : sim\nfn read() -> i32 { service.Band{}.floor }"},
        {"path":"b.fox","add":"module b : sim\nfn same(x: service.Pick) -> i32 { 1 }"},
        {"path":"c.fox","add":"module c : sim\nextend service.Band { extra: i32 = 1 }"},
        {"path":"d.fox","add":"module d : sim\nextend service.Pick { Few else service.Pick.One }"},
        {"path":"e.fox","add":"module e : sim\npatch up on service.Band.floor { map(v) { v + 1 } }"},
        {"path":"f.fox","add":"module f : sim\nvar kept: service.Band = default"},
        {"path":"g.fox","add":"module g : sim\nfn unit() -> i32 { 1 }"},
        {"path":"h.fox","add":"module h : sim\nfn service.Band.lift() -> i32 { 1 }"},
        {"path":"i.fox","add":"module i : sim\nfn service.Connection.lift() -> i32 { 1 }"}
    ]);
    // 没有工程历史可以区分，只能依靠引入记录。
    let [left, right] = branches.each_ref().map(|release| {
        let next = release.without_project().edit(&users).unwrap();
        Release::decode(&next.encode().unwrap()).unwrap()
    });
    for name in [
        "service::Band",
        "service::Band.floor",
        "service::Band.top",
        "service::$default.Band.top",
        "service::Pick",
        "service::Pick.Many",
        "a::read",
        "b::same",
        "service::Band.extra",
        "service::Pick.Few",
        "e::up",
        "f::kept",
        "h::service.Band.lift",
    ] {
        assert_ne!(origin(&left, name), origin(&right, name), "{name}");
    }
    let lambda = |release: &Release| {
        let info = release.inspect("service::Band.top").unwrap();
        origin(release, info["anonymous"][0].as_str().unwrap())
    };
    assert_ne!(lambda(&left), lambda(&right));
    for name in [
        "service::Connection",
        "service::receive",
        "g::unit",
        "i::service.Connection.lift",
    ] {
        assert_eq!(origin(&left, name), origin(&right, name), "{name}");
    }
}

#[test]
fn a_recorded_receiver_must_be_the_added_type_the_method_is_written_on() {
    let base = compile(&layered());
    let users = json!([
        {"path":"h.fox","add":"module h : sim\nfn service.Band.lift() -> i32 { 1 }"},
        {"path":"i.fox","add":"module i : sim\nfn service.Band.low() -> i32 { 1 }\nfn old(x: service.Connection) -> i32 { 1 }"},
        {"path":"j.fox","add":"module j : sim\nextend service.Band { extra: i32 = 1 }"},
        {"path":"e.fox","add":"module e : sim\nextend service.Band {}"},
        {"path":"p.fox","add":"module p : sim\nfn down(n: i32) -> i32 { if n == 0 { 0 } else { q.down(n - 1) } }"},
        {"path":"q.fox","add":"module q : sim\nfn down(n: i32) -> i32 { p.down(n) }\nfn service.Band.drop() -> i32 { 1 }"}
    ]);
    let mut users = users.as_array().unwrap().clone();
    // 签名、函数体和补丁目标中写到的类型同样须有记录。
    for (at, item) in [
        "fn same(x: service.Band) -> i32 { 1 }",
        "fn maybe() -> [service.Band]? { none }",
        "struct Holder { band: service.Band? }",
        "enum Choice { None, Some(service.Band) }",
        "var kept: service.Band = default",
        "fn body() -> i32 { service.Band {}.floor }",
        "patch up on service.Band.floor { map(v) { v + 1 } }",
    ]
    .iter()
    .enumerate()
    {
        let text = format!("module s{at} : sim\n{item}\n");
        users.push(json!({"path":format!("s{at}.fox"),"add":text}));
    }
    let users = Value::Array(users);
    let archives = ["7", "8"].map(|floor| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = {floor} }}\n");
        let next = apply(&base, &files).without_project().edit(&users).unwrap();
        serde_json::from_str::<Value>(&next.encode().unwrap()).unwrap()
    });
    let band = "service::Band";
    let recorded = |archive: &Value, module: &str, owner: &str| {
        let group = archive["introductions"][module]["group"]
            .as_array()
            .unwrap();
        let at = group.iter().position(|m| m["module"] == owner).unwrap();
        (at, group[at]["additions"][band].clone())
    };
    let (_, other) = recorded(&archives[1], "h", "h");
    let open = |archive: &Value| Release::decode(&archive.to_string());
    open(&archives[0]).unwrap();
    // 互引的两个模块各存一份同组记录，分别改动其中一份。
    let single = (0..7).map(|at| format!("s{at}"));
    let single = single.chain(["e", "h", "i", "j"].map(str::to_owned));
    let single = single.collect::<Vec<_>>();
    for module in &single {
        // 整个引入记录或其中的组被删掉。
        let mut archive = archives[0].clone();
        archive["introductions"][module]["group"] = Value::Null;
        assert!(open(&archive).is_err(), "{module}");
        let mut archive = archives[0].clone();
        let records = archive["introductions"].as_object_mut().unwrap();
        assert!(records.remove(module).is_some());
        assert!(open(&archive).is_err(), "{module}");
    }
    let single = single.iter().map(|module| (module.as_str(), module.as_str()));
    for (module, owner) in single.chain([("p", "q"), ("q", "q")]) {
        let (at, own) = recorded(&archives[0], module, owner);
        assert!(own.is_string() && own != other);
        for (name, batch) in [
            (band, &other),
            ("bogus::Band", &own),
            ("service::Connection", &own),
        ] {
            let mut archive = archives[0].clone();
            archive["introductions"][module]["group"][at]["additions"] = json!({name: batch});
            assert!(open(&archive).is_err(), "{module} {owner} {name}");
        }
        // 少记了这一项，或另外记上原有的声明。
        let mut archive = archives[0].clone();
        archive["introductions"][module]["group"][at]["additions"] = json!({});
        assert!(open(&archive).is_err(), "{module} {owner}");
        archive["introductions"][module]["group"][at]["additions"] =
            json!({band: own, "service::Connection": own});
        assert!(open(&archive).is_err(), "{module} {owner}");
    }
    // p 自己没有写到追加的类型。q 从未修订，仍调用 p，说明 p 也没有重新引入过。
    let removed = |archive: &mut Value| {
        let records = archive["introductions"].as_object_mut().unwrap();
        records.remove("p").unwrap();
    };
    for tamper in [
        &(|archive: &mut Value| archive["introductions"]["p"]["group"] = Value::Null)
            as &dyn Fn(&mut Value),
        &removed,
    ] {
        let mut archive = archives[0].clone();
        tamper(&mut archive);
        assert!(open(&archive).is_err());
    }
    // 确实撤下后重新引入时，q 必须修订过，归档照常打开。
    let whole = open(&archives[0]).unwrap();
    let apart = json!([{"revise":"q::down","body":"{ 0 }"},{"revise":"p::down","body":"{ 0 }"}]);
    let apart = open_edit(&whole, apart);
    let without = open_edit(&apart, json!([{"remove":"p"}]));
    let add = "module p : sim\nfn down(n: i32) -> i32 { 1 }";
    let again = open_edit(&without, json!([{"path":"p.fox","add":add}]));
    let again = open_edit(&again, json!([{"revise":"q::down","body":"{ p.down(n) }"}]));
    assert_ne!(origin(&again, "p::down"), origin(&whole, "p::down"));
    assert_eq!(origin(&again, "q::down"), origin(&whole, "q::down"));
    // 同组的两份记录一起清空，仍与 q 中的方法不符。
    let mut archive = archives[0].clone();
    for module in ["p", "q"] {
        let (at, _) = recorded(&archive, module, "q");
        archive["introductions"][module]["group"][at]["additions"] = json!({});
    }
    assert!(open(&archive).is_err());
}

#[test]
fn records_of_a_group_are_needed_while_a_declaration_head_names_the_other_module() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = 7 }}\n");
    let added = apply(&base, &files).without_project();
    let data = "module data : sim\nstruct Cell { n:i32=0 }\nregistry Cells:Cell\n\
                enum Kind { Base(i32) }\n\
                fn read(k:Kind)->i32 { match k { Kind.Base(n)=>n } }";
    let added = open_edit(&added, json!([{"path":"data.fox","add":data}]));
    let rows = "struct Row { n:i32=0 }\nregistry Rows:Row\nform row for Rows { count:n }\n\
                row first count 1\n";
    let p = "module p : sim\nextend data.Cell { fee:i32=5 }\n\
             extend data.Cell { bins:[i32]=[] }\n\
             extend data.Kind { Extra(x:i32) else data.Kind.Base(x) }\nstruct Item { n:i32=1 }\nregistry Items:Item\nstage front\nvar hint:i32=2\n\
             fn value()->i32 { 0 }\n\
             interface Score { fn score(self)->i32 }\nfn down(n:i32)->i32 { q.down(n) }";
    for head in [
        "stage back after p.front",
        "use p.Items\nform item for Items { count:n }",
        // 字段和变体属于别的模块的类型，由 p 提供。
        "use data.Cells\nform cell for Cells { count:fee }",
        "patch arm on data.read at match data.Kind { case data.Kind.Extra(x) { x } }",
        "struct Count {}\nvar table:data.Cell=default\nimpl TypeIndex<Count> for i32 {\n\
         type Store = [i32]\nalias store = table.bins\n}",
        // 前面有登记时，展开后的声明多出一条。
        &format!("{rows}stage back after p.front"),
        &format!("{rows}fn quiet()->i32 touches p.hint {{ 0 }}"),
        "fn quiet()->i32 touches p.hint { 0 }",
        "extend p.Item {}",
        "fn takes(x:p.Item)->i32 { 1 }",
        "fn best<T: p.Score>(x:T)->i32 { x.score() }",
        "struct Mine { n:i32=1 }\nimpl p.Score for Mine { fn score(self)->i32 { 1 } }",
    ] {
        let q = format!(
            "module q : sim\n{head}\nfn down(n:i32)->i32 {{ p.value() }}\n\
             fn service.Band.drop()->i32 {{ 1 }}"
        );
        let users = json!([{"path":"p.fox","add":p},{"path":"q.fox","add":q}]);
        let first = open_edit(&added, users);
        // 修订函数体不影响声明头里的引用。
        let revised = open_edit(&first, json!([{"revise":"q::down","body":"{ 1 }"}]));
        for release in [&first, &revised] {
            let whole: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
            assert_eq!(
                whole["introductions"]["p"]["group"],
                whole["introductions"]["q"]["group"]
            );
            let mut archive = whole.clone();
            archive["introductions"]["p"]["group"] = Value::Null;
            assert!(Release::decode(&archive.to_string()).is_err(), "{head}");
            let mut archive = whole;
            let records = archive["introductions"].as_object_mut().unwrap();
            records.remove("p").unwrap();
            assert!(Release::decode(&archive.to_string()).is_err(), "{head}");
        }
    }
}

#[test]
fn a_new_type_cannot_take_over_a_name_written_in_a_selector() {
    let library = "module d : sim\nenum E { A, B }\n";
    let host = "module m : sim\nuse d.*\nfn read()->i32 { let x=E.A; #pick match x { _=>3 } }\n";
    for site in ["match E", "body > match E", "body > match E > body > lit 3"] {
        let tip = format!("module tip : sim\npatch up on m.read at {site} {{ map(v) {{ v+1 }} }}\n");
        let with = |host: &str, tip: &str| {
            [
                file("d", library, false),
                file("m", host, false),
                file("tip", tip, true),
            ]
        };
        let base = compile(&with(host, &tip));
        assert_eq!(call(&base, "m::read", &[]), 4);
        // 选择器按宿主的作用域解析，宿主新增的同名枚举会使它改指。
        let next = host.replace("E.A", "E.B") + "enum E { A, B }\n";
        let error = derive(&base, &with(&next, &tip), json!([])).err().expect(site);
        assert!(error.contains("d::E") && error.contains("m::E"), "{error}");
        // 名字不同时不受影响。写明模块名的选择器也仍指原来的枚举。
        let other = host.to_owned() + "enum F { A, B }\n";
        retained(&base, &apply(&base, &with(&other, &tip)));
        let qualified = tip.replace("match E", "match d.E");
        let host = host.replace("E.A", "d.E.A");
        let base = compile(&with(&host, &qualified));
        let next = host + "enum E { A, B }\n";
        retained(&base, &apply(&base, &with(&next, &qualified)));
    }
}

#[test]
fn a_type_named_like_a_declaration_form_does_not_change_its_registrations() {
    let catalog = "module catalog : sim\nstruct Entry { stock:i32=0 }\nregistry Items:Entry\n\
                   form item for Items { count:stock }\n";
    let client = "module client : sim\nuse catalog.item\nitem regular count 7\n\
                  fn stock()->i32 { catalog.Items[catalog.Items.regular].stock }\n";
    let mut files = vec![file("catalog", catalog, false), file("client", client, true)];
    let base = compile(&files);
    assert_eq!(call(&base, "client::stock", &[]), 7);
    files[0].text += "struct item { n:i32=1 }\n";
    let next = apply(&base, &files);
    retained(&base, &next);
    assert_eq!(call(&next, "client::stock", &[]), 7);
}

#[test]
fn a_method_written_where_a_registration_stood_is_still_an_addition() {
    let text = "module m : sim\nstruct Action { apply:sim fn(i32)->i32 }\nregistry Actions:Action\n\
                form actionrow for Actions { body:apply }\n";
    let row = "actionrow record(n:i32)->i32 { n+1 }\n";
    let base = compile(&[file("m", &format!("{text}{row}"), false)]);
    // 登记展开出的回调与新方法的行列相同。
    let added = "fn T.get()->i32 { 1 }\nstruct T { n:i32=1 }\n";
    for text in [format!("{text}{added}{row}"), format!("{text}{row}{added}")] {
        let next = apply(&base, &[file("m", &text, false)]);
        retained(&base, &next);
        let more = text + "fn more()->i32 { T.get()+T{}.n }\n";
        let last = apply(&next, &[file("m", &more, false)]);
        retained(&next, &last);
        assert_eq!(call(&last, "m::more", &[]), 2);
    }
}

#[test]
fn an_order_target_is_named_by_what_it_resolves_to() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = 7 }}\n");
    let added = apply(&base, &files).without_project();
    // q 写的 p.front 经 use 指 lib.p，与另一个模块 p 无关。
    let users = [
        ("lib", "module lib.p : sim\nstage front"),
        ("p", "module p : sim\nfn value()->i32 { 0 }\nfn down()->i32 { q.down() }"),
        (
            "q",
            "module q : sim\nuse lib.p\nstage back after p.front\nfn down()->i32 { r.value() }\n\
             fn service.Band.drop()->i32 { 1 }",
        ),
        ("r", "module r : sim\nfn value()->i32 { 0 }\nfn down()->i32 { p.value() }"),
    ];
    let users = users.map(|(name, text)| json!({"path":format!("{name}.fox"),"add":text}));
    let first = open_edit(&added, json!(users));
    let archive: Value = serde_json::from_str(&first.encode().unwrap()).unwrap();
    let group = archive["introductions"]["q"]["group"].as_array().unwrap();
    assert_eq!(group.len(), 3);
    let revised = open_edit(&first, json!([{"revise":"r::down","body":"{ 0 }"}]));
    let without = open_edit(&revised, json!([{"remove":"p"}]));
    assert_eq!(origin(&without, "q::down"), origin(&first, "q::down"));
}

#[test]
fn references_that_were_never_revised_stay_in_the_records() {
    let base = compile(&layered());
    let down = json!([{"revise":"q::down","body":"{ 1 }"}]);
    let cases = [
        // 声明头里不能修订的部分。
        (
            "patch wrap on factory.make { around()->service.Band { next() } }",
            down.clone(),
        ),
        (
            "extend service.Mode { Extra else service.Mode.On }\n\
             patch arm on factory.pick at match service.Mode { case service.Mode.Extra { 3 } }",
            down.clone(),
        ),
        ("fn same(x:service.Band)->i32 { 1 }", down.clone()),
        ("extend service.Band {}", down.clone()),
        ("fn service.Band.lift()->i32 { 1 }", down.clone()),
        ("struct Holder { band:service.Band? }", down.clone()),
        (
            "use factory.Bands\nform band for Bands { count:floor }",
            down.clone(),
        ),
        (
            "struct Count {}\nvar bins<A>:[i32]=[]\nimpl TypeIndex<Count> for i32 {\n\
             type Store = [i32]\nalias store = bins<service.Band>\n}",
            down.clone(),
        ),
        // 登记的内容由声明形式决定，回调里写出的名字照常核对。
        ("use factory.band\nband regular count 7", down.clone()),
        (
            "struct Action { apply:sim fn(i32)->i32 }\nregistry Actions:Action\n\
             form actionrow for Actions { body:apply }\n\
             actionrow record(n:i32)->i32 { n+service.Band{}.floor }",
            down.clone(),
        ),
        // 没有修订过的函数体、初值和默认值。
        ("fn body()->i32 { service.Band{}.floor }", down.clone()),
        ("const fixed:i32=service.Band{floor:3}.floor", down.clone()),
        ("var kept:i32=service.Band{floor:3}.floor", down.clone()),
        (
            "fn bill(n:i32=service.Band{}.floor)->i32 { n }",
            json!([{"revise":"q::bill","body":"{ n+1 }"}]),
        ),
        (
            "struct Holder { a:i32=service.Band{}.floor, b:i32=0 }",
            json!([{"revise":"q::Holder.b","body":"{ 1 }"}]),
        ),
        (
            "patch two on service.receive { before { service.Band{}; }, map(v) { v } }",
            json!([{"revise":"q::two@2","body":"{ v+1 }"}]),
        ),
        // 选择器里写的类型，以及完整写出的方法所属的类型。
        (
            "patch up on factory.pick at match service.Mode { map(v) { v+1 } }",
            down.clone(),
        ),
        (
            "patch up on factory.pick at body > match service.Mode { map(v) { v+1 } }",
            down.clone(),
        ),
        (
            "patch up on service.Band.size { map(v) { v+1 } }",
            down.clone(),
        ),
        (
            "patch up on service.Band.fee { map(v) { v+1 } }",
            down.clone(),
        ),
        ("fn read()->i32 { service.Band.size() }", down.clone()),
        ("use service.Band\nfn read()->i32 { Band.size() }", down.clone()),
        // 补丁的目标没有改选过。
        (
            "patch up on service.Band.floor { map(v) { v } }",
            json!([{"revise":"q::up","body":"{ v+1 }"}]),
        ),
    ];
    let added = ["7", "8"].map(|floor| {
        let mut files = layered();
        files[0].text = format!(
            "{SERVICE}struct Band {{ floor: i32 = {floor} }}\nenum Mode {{ Off, On }}\n\
             fn Band.size() -> i32 {{ 1 }}\n\
             fn mode(n: i32) -> Mode {{ if n == {floor} {{ Mode.Off }} else {{ Mode.On }} }}\n"
        );
        let factory = "module factory : sim\nfn make()->service.Band { service.Band{} }\n\
                       registry Bands:service.Band\nform band for Bands { count:floor }\n\
                       fn pick(n:i32)->i32 { match service.mode(n) { service.Mode.Off=>1, service.Mode.On=>2 } }";
        let extra = "module extra : sim\nextend service.Band { fee:i32=5 }";
        let factory = json!([{"path":"factory.fox","add":factory},{"path":"extra.fox","add":extra}]);
        open_edit(&apply(&base, &files).without_project(), factory)
    });
    for (head, revision) in cases {
        let text = format!("module q : sim\n{head}\nfn down()->i32 {{ 0 }}");
        let add = json!([{"path":"q.fox","add":text}]);
        let archives = added.each_ref().map(|added| {
            let revised = open_edit(&open_edit(added, add.clone()), revision.clone());
            serde_json::from_str::<Value>(&revised.encode().unwrap()).unwrap()
        });
        let records = |archive: &Value| {
            let group = archive["introductions"]["q"]["group"].as_array().unwrap();
            let at = group.iter().position(|member| member["module"] == "q");
            (at.unwrap(), group[at.unwrap()]["additions"].clone())
        };
        let [(at, own), (_, other)] = archives.each_ref().map(records);
        assert!(!own.as_object().unwrap().is_empty() && own != other, "{head}");
        for records in [json!({}), other] {
            let mut archive = archives[0].clone();
            archive["introductions"]["q"]["group"][at]["additions"] = records;
            assert!(Release::decode(&archive.to_string()).is_err(), "{head}");
        }
    }
    // 撤掉折叠成字面量的初值，不留下导入，也不增加节点。
    let data = "module data : sim\nstruct Pair { t:service.Band }";
    let added_data = open_edit(&added[0], json!([{"path":"data.fox","add":data}]));
    for (item, revise, body) in [
        (
            "var kept:data.Pair=data.Pair{t:service.Band{floor:3}}",
            "q::kept",
            json!({"default":true}),
        ),
        (
            "struct Holder { a:data.Pair=data.Pair{t:service.Band{floor:3}} }",
            "q::Holder.a",
            json!({"required":true}),
        ),
    ] {
        let add = json!([{"path":"q.fox","add":format!("module q : sim\n{item}")}]);
        let first = open_edit(&added_data, add);
        let archive: Value = serde_json::from_str(&first.encode().unwrap()).unwrap();
        let records = &archive["introductions"]["q"]["group"][0]["additions"];
        assert!(records["service::Band"].is_string(), "{records}");
        open_edit(&first, json!([{"revise":revise,"body":body}]));
    }
    // 改选目标、单独修订匿名函数，都会改变保留下来的表达式的类型，那不是最初的引用。
    let up = "module q : sim\npatch up on factory.pick { map(v) { v } }";
    let first = open_edit(&added[0], json!([{"path":"q.fox","add":up}]));
    let moved = json!([{"retarget":"q::up","target":"factory::make","key":"$entry"}]);
    let moved = open_edit(&first, moved);
    assert_eq!(origin(&moved, "q::up"), origin(&first, "q::up"));
    let read = "module q : sim\nfn read()->i32 { let f=fn(){ true }; let unused=f(); 5 }";
    let first = open_edit(&added[0], json!([{"path":"q.fox","add":read}]));
    let lambda = first.inspect("q::read").unwrap()["anonymous"][0].clone();
    let revised = json!([{"revise":lambda,"body":"{ service.Band{floor:3} }"}]);
    let revised = open_edit(&first, revised);
    assert_eq!(call(&revised, "q::read", &[]), 5);
    // 内层补丁改选目标，也会改变外层补丁里没有写出的类型。
    let outer = "module r : sim\npatch outer on q.up { map(v) { v } }";
    let add = json!([{"path":"q.fox","add":up},{"path":"r.fox","add":outer}]);
    let first = open_edit(&added[0], add);
    let moved = json!([{"retarget":"q::up","target":"factory::make","key":"$entry"}]);
    let moved = open_edit(&first, moved);
    assert_eq!(origin(&moved, "q::up"), origin(&first, "q::up"));
    // 没有写出的类型与函数一样，只登记，不强制核对。
    for item in [
        "fn read()->i32 { factory.make().floor }",
        "fn bill(n:i32=factory.make().floor)->i32 { n }",
    ] {
        let add = json!([{"path":"q.fox","add":format!("module q : sim\n{item}")}]);
        let first = open_edit(&added[0], add);
        let mut archive: Value = serde_json::from_str(&first.encode().unwrap()).unwrap();
        let group = &mut archive["introductions"]["q"]["group"][0];
        assert!(group["additions"]["service::Band"].is_string(), "{item}");
        group["additions"] = json!({});
        Release::decode(&archive.to_string()).unwrap();
        // factory 的签名明确写出了这个类型。
        let group = &mut archive["introductions"]["factory"]["group"][0];
        assert!(group["additions"]["service::Band"].is_string(), "{item}");
        group["additions"] = json!({});
        assert!(Release::decode(&archive.to_string()).is_err(), "{item}");
    }
    // 空数组的类型也是推断的，折叠以后没有导入。
    let data = "module data : sim\nstruct Pair { t:[service.Band] }";
    let q = "module q : sim\nvar kept:data.Pair=data.Pair{t:[]}";
    let first = open_edit(&added[0], json!([{"path":"data.fox","add":data}]));
    let first = open_edit(&first, json!([{"path":"q.fox","add":q}]));
    open_edit(&first, json!([{"revise":"q::kept","body":{"default":true}}]));
    // 修订掉的引用无从核对，按合法的历史接受。
    let body = json!([{"path":"q.fox","add":"module q : sim\nfn down()->i32 { service.Band{}.floor }"}]);
    let revised = open_edit(&open_edit(&added[0], body), down);
    let mut archive: Value = serde_json::from_str(&revised.encode().unwrap()).unwrap();
    archive["introductions"]["q"]["group"][0]["additions"] = json!({});
    Release::decode(&archive.to_string()).unwrap();
}

#[test]
fn an_optional_order_does_not_keep_a_withdrawn_module_in_the_records() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = 7 }}\n");
    let added = apply(&base, &files).without_project();
    let users = |order: &str| {
        let p = "module p : sim\nfn down(n:i32)->i32 { q.down(n) }\n\
                 patch first on service.receive { map(v) { v+1 } }";
        let q = format!(
            "module q : sim\nfn down(n:i32)->i32 {{ 0 }}\nfn service.Band.drop()->i32 {{ 1 }}\n\
             patch last on service.receive {{\norder after {order}p.first\nmap(v) {{ v+1 }}\n}}"
        );
        json!([{"path":"p.fox","add":p},{"path":"q.fox","add":q}])
    };
    let first = open_edit(&added, users("optional "));
    let records = |release: &Release| {
        let archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
        archive["introductions"].clone()
    };
    let group = records(&first)["q"]["group"].clone();
    assert_eq!(group.as_array().unwrap().len(), 2);
    let without = open_edit(&first, json!([{"remove":"p"}]));
    assert_eq!(records(&without)["q"]["group"], group);
    assert_eq!(origin(&without, "q::last"), origin(&first, "q::last"));
    // 必需的排序不能修订，p 不可能撤下过。
    let first = open_edit(&added, users(""));
    let revised = open_edit(&first, json!([{"revise":"q::down","body":"{ 1 }"}]));
    for release in [&first, &revised] {
        let mut archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
        archive["introductions"]["p"]["group"] = Value::Null;
        assert!(Release::decode(&archive.to_string()).is_err());
        let records = archive["introductions"].as_object_mut().unwrap();
        records.remove("p").unwrap();
        assert!(Release::decode(&archive.to_string()).is_err());
    }
}

fn open_edit(base: &Release, edits: Value) -> Release {
    Release::decode(&base.edit(&edits).unwrap().encode().unwrap()).unwrap()
}

#[test]
fn records_of_a_patch_moved_away_outlive_the_type_it_first_selected() {
    let host = "module host : sim\nfn unit()->i32 { 1 }\n";
    let band = "struct Band { floor:i32=7 }\n";
    let with = |types: &str, target: &str| {
        vec![
            file("base", "module base : sim\nfn one()->i32 { 1 }\n", false),
            file("host", &format!("{host}{types}"), false),
            file(
                "layer",
                &format!("module layer : sim\npatch up on {target} {{ map(v) {{ v+1 }} }}\n"),
                true,
            ),
        ]
    };
    let mut files = with(band, "host.Band.floor");
    let tip = files.pop().unwrap();
    let base = compile(&[files[0].clone(), file("host", host, false)]);
    let added = apply(&base, &files);
    files.push(tip);
    let patched = apply(&added, &files);
    let moved = json!([{"retarget":"layer::up","target":"base::one","key":"$entry"}]);
    let moved = reopened(&patched.edit(&moved).unwrap());
    assert_eq!(moved.project_files().unwrap(), with(band, "base.one"));
    // 撤下类型会重新引入 host。写回的类型来自另一次追加，补丁的记录仍指原来那一次。
    let without = apply(&moved, &with("", "base.one"));
    let again = apply(&without, &with(band, "base.one"));
    assert_ne!(origin(&again, "host::Band"), origin(&moved, "host::Band"));
    for next in [&without, &again] {
        assert_eq!(origin(next, "layer::up"), origin(&patched, "layer::up"));
        assert_eq!(call(next, "base::one", &[]), 2);
    }
}

#[test]
fn a_new_type_cannot_capture_an_existing_name() {
    let files = [
        file("a", "module a : sim\nstruct Other { n:i32=1 }\n", false),
        file(
            "b",
            "module b : sim\nstruct Rate { n:i32=2 }\nenum Kind { Low, High(i32) }\ninterface Name { fn name(self)->i32 }\nimpl Name for Rate { fn name(self)->i32 { self.n } }\nvar count<T: Name>:i32=3\n",
            false,
        ),
        file("reader", "module reader : sim\nuse a.*\nuse b.*\n", false),
    ];
    // 改指以后类型对不上的写法先由类型检查指出位置，其余由绑定检查列出两个声明。
    let mut mistyped = vec![];
    for (used, name, old) in [
        ("fn take(x:Rate)->i32 { x.n }", "Rate", "b::Rate"),
        ("fn give()->Rate { b.Rate{} }", "Rate", "b::Rate"),
        ("fn make()->i32 { Rate{}.n }", "Rate", "b::Rate"),
        ("fn slot()->i32 { b.count<Rate> }", "Rate", "b::Rate"),
        ("fn list()->i32 { let xs:[Rate]=[]; 0 }", "Rate", "b::Rate"),
        ("var kept:Rate=default", "Rate", "b::Rate"),
        ("struct Holder { rate:Rate? }", "Rate", "b::Rate"),
        ("enum Maybe { Some(Rate) }", "Rate", "b::Rate"),
        ("extend Rate { extra:i32=1 }", "Rate", "b::Rate"),
        ("fn Rate.make()->i32 { 4 }", "Rate", "b::Rate"),
        (
            "fn pick(k:b.Kind)->i32 { match k { Kind.Low => 1, _ => 2 } }",
            "Kind",
            "b::Kind",
        ),
    ] {
        let mut files = files.to_vec();
        files[2].text += used;
        files[2].text += "\n";
        let base = compile(&files);
        let ty = match name {
            "Rate" => "struct Rate { n:i32=9 }\n",
            _ => "enum Kind { Low, High(i32) }\n",
        };
        for (at, new) in [(0, "a"), (2, "reader")] {
            let mut draft = files.clone();
            draft[at].text += ty;
            let error = derive(&base, &draft, json!([])).err().expect(used);
            if error.contains(old) {
                let new = format!("{new}::{name}");
                assert!(error.contains(&new), "{used}: {error}");
            } else {
                assert!(error.contains("reader.fox:4:"), "{used}: {error}");
                mistyped.push(used.split(['(', ' ']).nth(1).unwrap());
            }
        }
        // 名字不冲突时同一位置可以新增。
        let mut draft = files.clone();
        draft[2].text += "struct Spare { n:i32=9 }\n";
        retained(&base, &apply(&base, &draft));
    }
    assert_eq!(mistyped, ["give", "give", "slot", "slot", "pick", "pick"]);
}

#[test]
fn a_new_type_does_not_take_over_a_module_or_local_name() {
    let library = "module b : sim\nfn count()->i32 { 3 }\nstruct Row { n:i32=2 }\n";
    for (text, ty, expected) in [
        // 模块名改指类型后，经它写出的旧引用不再成立。
        ("fn go()->i32 { b.count() }", "struct b { n:i32=1 }", None),
        ("fn go()->i32 { b.Row{}.n }", "struct b { n:i32=1 }", None),
        ("fn go()->i32 { b.count() }", "enum b { count }", None),
        // 局部变量、形参、类型形参和字段仍先于模块中的类型。
        (
            "fn go()->i32 { let x=b.Row{}; x.n }",
            "struct x { n:i32=9 }",
            Some(2),
        ),
        (
            "fn read(row:b.Row)->i32 { row.n }\nfn go()->i32 { read(b.Row{}) }",
            "struct row { n:i32=9 }",
            Some(2),
        ),
        (
            "fn id<T>(x:T)->T { x }\nfn go()->i32 { id(4) }",
            "struct T { n:i32=9 }",
            Some(4),
        ),
        (
            "struct S { inner:b.Row=b.Row{} }\nfn go()->i32 { S{}.inner.n }",
            "struct inner { n:i32=9 }",
            Some(2),
        ),
    ] {
        let mut files = vec![
            file("b", library, false),
            file("r", &format!("module r : sim\n{text}\n"), false),
        ];
        let base = compile(&files);
        let before = call(&base, "r::go", &[]);
        files[1].text += ty;
        files[1].text += "\n";
        let Some(expected) = expected else {
            let error = derive(&base, &files, json!([])).err().expect(text);
            assert!(error.contains("r.fox:2:"), "{text}: {error}");
            continue;
        };
        let next = apply(&base, &files);
        retained(&base, &next);
        assert_eq!([before, call(&next, "r::go", &[])], [expected, expected]);
    }
}

#[test]
fn declarations_with_an_older_identity_or_a_host_role_keep_their_existing_rules() {
    let base = compile(&layered());
    let retarget = json!([{"retarget":"rule::double","target":"service::decode","key":"$entry"}]);
    let with = |types: &str| {
        let mut files = layered();
        files[0].text = format!("{SERVICE}{types}\n");
        files
    };
    for types in [
        "extern struct Handle",
        "was Link struct Band { floor: i32 = 7 }",
        "struct Band { floor was low: i32 = 7 }",
        "interface Shape { fn area(self) -> i32 }",
        "struct Band { floor: i32 = 7 }\nregistry Bands: Band",
        "struct Band { floor: i32 = 7 }\nvar band: Band = default",
    ] {
        faux::parse_with_ranges(&with(types)[0].text).expect(types);
        assert!(derive(&base, &with(types), json!([])).is_err(), "{types}");
        let next = derive(&base, &with(types), retarget.clone()).unwrap();
        assert_ne!(origin(&next, RECEIVE), origin(&base, RECEIVE), "{types}");
    }
    for (types, why) in [
        (
            "struct Band { n: i32 }\nstruct Band { n: i32 }",
            "声明了两次",
        ),
        (
            "struct Band { n: i32 }\nfn Band() -> i32 { 1 }",
            "声明了两次",
        ),
        ("struct Band { n: Missing }", "找不到类型 `Missing`"),
        ("struct Text { n: i32 }", "内建的名字"),
    ] {
        let error = derive(&base, &with(types), json!([])).err().unwrap();
        assert!(error.contains(why), "{error}");
    }
    // 私有类型和不可复制的结构同样可以单独加入。
    let next = apply(
        &base,
        &with(
            "private enum Side { Left, Right }\nunique struct Lease { n: i32 }\n\
             fn take(lease: own Lease) -> i32 { lease.n }\n\
             fn spend() -> i32 { let lease = Lease { n: 4 }; take(move lease) }",
        ),
    );
    retained(&base, &next);
    assert_eq!(call(&next, "service::spend", &[]), 4);
    let live = next.instantiate().unwrap();
    assert!(live.register_entry("service::take").is_err());
}

#[test]
fn changed_addition_records_are_rejected_when_reopened() {
    let base = compile(&layered());
    let mut files = layered();
    files[0].text = format!("{SERVICE}struct Band {{ floor: i32 = 7 }}\n");
    let next = apply(&base, &files);
    type Tamper = fn(&mut Value);
    let changes: [(&str, Tamper); 7] = [
        ("缺少记录", |all| *all = json!([])),
        ("批次无效", |all| all[0]["batch"] = json!("0")),
        ("多出目标", |all| {
            all[0]["owner"] = json!("service::Connection")
        }),
        ("改名", |all| {
            all[0]["decl"]["kind"]["Record"]["name"] = json!("Connection")
        }),
        ("改成组件", |all| {
            all[0]["decl"]["kind"]["Record"]["flavor"] = json!("Component")
        }),
        ("承接旧名", |all| {
            all[0]["decl"]["was"] = json!(["Connection"])
        }),
        ("字段改名", |all| {
            all[0]["decl"]["kind"]["Record"]["fields"][0]["name"] = json!("total")
        }),
    ];
    let source: Value = serde_json::from_str(&next.encode_project().unwrap()).unwrap();
    for (what, tamper) in changes {
        let mut archive = source.clone();
        let entries = &mut archive["introductions"]["service"]["additions"];
        assert_eq!(entries.as_array().unwrap().len(), 1);
        tamper(entries);
        assert!(
            Release::decode_project(&archive.to_string()).is_err(),
            "{what}"
        );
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
        "struct Scale { by:i32=3 }\nenum Mode { Plain, Scaled(Scale) }\n\
         fn Mode.unit(self:Mode)->i32 { match self { Mode.Plain => 1, Mode.Scaled(s) => s.by } }\n\
         fn unit()->i32 { Mode.Scaled(Scale{}).unit() }",
    );
    let observe = |text: &str| {
        let next = apply(&base, &[file("jobs", text, false)]);
        retained(&base, &next);
        let mut live = base.instantiate().unwrap();
        let entry = live.register_entry("jobs::read").unwrap();
        let mut seen = vec![json!(live.work("jobs::work", &[]).unwrap())];
        let plan = live
            .prepare_project(&base, &next, Default::default())
            .unwrap();
        for _ in 0..3 {
            seen.push(json!(live.adopt(&plan).is_ok()));
            live.drain_once().unwrap();
            seen.push(live.deliver(&entry, &[]).unwrap());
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
fn upstream_types_and_draft_edits_are_combined_in_both_directions() {
    let files = layered();
    let base = compile(&files);
    let mut upstream = files.clone();
    upstream[0].text = SERVICE.replace(
        "fn decode",
        "struct Band { floor: i32 = 7 }\nfn Band.lift(self: Band) -> i32 { self.floor + 1 }\n\nfn decode",
    );
    let mut mine = files.clone();
    mine[0].text = SERVICE
        .replace(
            "fn receive",
            "enum Side { Left, Right(Connection) }\nfn Side.total(self: Side) -> i32 { match self { Side.Left => 0, Side.Right(c) => c.total } }\n\nfn receive",
        )
        .replace("_ => 0", "_ => 8");
    mine[2].text = CORRECTION.replace("+ 3", "+ 4");
    for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
        let current = apply(&base, left);
        let next = merged(&base, &current, right).unwrap();
        retained(&base, &next);
        retained(&current, &next);
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 6);
        assert_eq!(call(&next, RECEIVE, &[json!("other")]), 8);
        // 合并后的工程作为下一轮的共同基础，双方继续修改各自的类型。
        let mut again = next.project_files().unwrap();
        again[0].text = again[0].text.replace("= 7", "= 9");
        let mut other = next.project_files().unwrap();
        other[0].text += "fn sum() -> i32 { Band {}.lift() + Side.Right(connection).total() }\n";
        let after = merged(&next, &apply(&next, &other), &again).unwrap();
        retained(&next, &after);
        assert_eq!(call(&after, "service::sum", &[]), 10);
    }
}

#[test]
fn types_with_the_same_name_from_two_branches_are_not_interchangeable() {
    let files = layered();
    let base = compile(&files);
    let with = |floor: &str| {
        let mut files = files.clone();
        files[0].text = format!("{SERVICE}\nstruct Band {{ floor: i32 = {floor} }}\n");
        files
    };
    for (left, right) in [("5", "6"), ("5", "5")] {
        let current = apply(&base, &with(left));
        let mut draft = with(right);
        draft[2].text = CORRECTION.replace("+ 3", "+ 4");
        assert!(merged(&base, &current, &draft).is_err(), "{left} {right}");
    }
    // 两份工程现在的原文相同，类型却来自不同的提交。
    let first = apply(&base, &with("5"));
    let fork = apply(&apply(&base, &with("6")), &with("5"));
    let band = "service::Band";
    assert_eq!(
        first.project_files().unwrap(),
        fork.project_files().unwrap()
    );
    assert_ne!(origin(&first, band), origin(&fork, band));
    for (base, current) in [(&first, &fork), (&fork, &first)] {
        let error = current.merge_project(base, &with("7")).unwrap_err();
        assert!(error.contains(band) && error.contains("来源"), "{error}");
        // 引用只出现在签名、字段或函数体中，都要确认是哪一个类型。
        for item in [
            "fn wide(band: Band) -> i32 { 1 }",
            "fn list(all: [Band]?) -> i32 { 1 }",
            "struct Outer { band: Band? }",
            "enum Outer { None, Some(Band) }",
            "fn make() -> i32 { Band {}.floor }",
            "fn Band.lift() -> i32 { 1 }",
            "fn later() -> i32 { let f = fn() { Band {}.floor }; f() }",
        ] {
            let mut draft = with("5");
            draft[0].text += item;
            draft[0].text += "\n";
            let error = current.merge_project(base, &draft).err().expect(item);
            assert!(error.contains(band) && error.contains("绑定"), "{error}");
            let mut draft = with("5");
            draft.push(file(
                "extra",
                &format!(
                    "module extra : sim\nuse service.Band\n{}\n",
                    item.replace("fn Band.lift", "fn service.Band.lift")
                ),
                true,
            ));
            let error = current.merge_project(base, &draft).err().expect(item);
            assert!(
                error.contains("extra.fox") && error.contains(band),
                "{error}"
            );
        }
        // 关联位置的类型实参不在签名里，也没有执行节点。
        let mut draft = with("5");
        let text = "module extra : sim\nstruct Count {}\nvar bins<A>: [i32] = []\n\
                    impl TypeIndex<Count> for i32 {\ntype Store = [i32]\n\
                    alias store = bins<service.Band>\n}\n";
        draft.push(file("extra", text, true));
        let error = current.merge_project(base, &draft).err().unwrap();
        assert!(error.contains("extra.fox") && error.contains(band), "{error}");
        let mut independent = with("5");
        independent[1].text = RULE.replace("value * 2", "value * 6");
        let next = merged(base, current, &independent).unwrap();
        assert_eq!(origin(&next, band), origin(current, band));
        assert_eq!(call(&next, RECEIVE, &[json!("two")]), 9);
    }
}

#[test]
fn a_draft_patch_belongs_to_the_type_its_author_selected() {
    let files = layered();
    let base = compile(&files);
    let with = |floor: &str| {
        let mut files = files.clone();
        files[0].text = format!(
            "{SERVICE}struct Band {{ floor: i32 = {floor} }}\n\
             enum Pick {{ One(i32), Many(n: i32) else Pick.One(#a n + 1) }}\n"
        );
        files
    };
    let first = apply(&base, &with("5"));
    let fork = apply(&apply(&base, &with("6")), &with("5"));
    for (base, current) in [(&first, &fork), (&fork, &first)] {
        for (item, name) in [
            (
                "patch up on service.Band.floor { map(v) { v } }",
                "service::Band.floor",
            ),
            (
                "patch up on service.Pick.Many at #a { map(v) { v } }",
                "service::Pick.Many",
            ),
            ("extend service.Band { extra: i32 = 1 }", "service::Band"),
            ("extend service.Band {}", "service::Band"),
            (
                "extend service.Pick { Few else service.Pick.One(2) }",
                "service::Pick",
            ),
        ] {
            let mut draft = with("5");
            draft.push(file(
                "extra",
                &format!("module extra : sim\n{item}\n"),
                true,
            ));
            let error = current.merge_project(base, &draft).err().expect(item);
            assert!(
                error.contains("extra.fox") && error.contains(name),
                "{item}: {error}"
            );
            // 当前版本没有换过类型时，同一份草稿可以合并。
            let mut other = with("5");
            other[1].text = RULE.replace("value * 2", "value * 6");
            merged(base, &apply(base, &other), &draft).unwrap();
        }
    }
}

#[test]
fn a_selected_match_depends_on_the_type_of_its_subject() {
    let text =
        "module m : sim\nstruct Old { n:i32=1 }\nfn read()->i32 { 0 }\nfn size()->i32 { 0 }\nfn rest()->i32 { 3 }\n";
    let base = compile(&[file("m", text, false)]);
    let with = |n: &str| {
        let text = text
            .replace("{ 3 }", "{ let x=E.A; match x { _ => 3 } }")
            .replace(
                "{ 0 }\nfn size",
                "{ let x=E.A; match x { E.A => 1, E.B => 2 } }\nfn size",
            )
            .replace("size()->i32 { 0 }", "size()->i32 { let t=T{}; #n t.n }");
        file(
            "m",
            &format!("{text}enum E {{ A, B }}\nstruct T {{ n:i32={n} }}\n"),
            false,
        )
    };
    let first = apply(&base, &[with("1")]);
    let fork = apply(&base, &[with("2")]);
    // 内容和函数体都相同，只有类型来自不同的提交。
    let fork = apply(&fork, &[with("1")]);
    for (base, current) in [(&first, &fork), (&fork, &first)] {
        for (item, name) in [
            ("patch up on m.read at match E { map(v) { v+1 } }", "m::E"),
            ("patch up on m.rest at match E { map(v) { v+1 } }", "m::E"),
            (
                "patch up on m.rest at body > match E > body > lit 3 { map(v) { v+1 } }",
                "m::E",
            ),
            ("patch up on m.size at #n { map(v) { v+1 } }", "m::T"),
        ] {
            let draft = [
                with("1"),
                file("tip", &format!("module tip : sim\n{item}\n"), true),
            ];
            let error = current.merge_project(base, &draft).err().expect(item);
            assert!(
                error.contains("tip.fox") && error.contains(name),
                "{item}: {error}"
            );
        }
        // 没有写出枚举的名字，选中的字面量也与它无关。
        let draft = [
            with("1"),
            file(
                "tip",
                "module tip : sim\npatch up on m.rest at body > .. > lit 3 { map(v) { v+1 } }\n",
                true,
            ),
        ];
        let next = merged(base, current, &draft).unwrap();
        assert_eq!(call(&next, "m::rest", &[]), 4);
    }
}

#[test]
fn a_selected_operation_depends_only_on_the_types_it_uses() {
    let head = "module m : sim\nfn keep()->i32 { 5 }\nfn other()->i32 { 8 }\n\
                struct U { n:i32=3 }\nfn top(n:i32)->i32 { n+2 }\n\
                fn raised(n:inout i32)->i32 { n+=4; n }\n\
                fn bump(d:i32,n:inout i32)->i32 { n+=d; n }\n\
                var tally<A>:i32=5\n";
    let types = "struct T { n:i32=1 }\nstruct N { u:U=U{}, n:i32=1 }\nstruct H { n:i32=1, a:escaping sim fn()->i32=keep }\n\
                 enum E { A, B }\nenum W { Off, With(escaping sim fn()->i32) }\nenum P { A(i32), B }\n\
                 fn T.get(self:T)->i32 { self.n }\nfn run(f:escaping sim fn()->i32)->i32 { f() }\n";
    let e = "m::E";
    for (params, body, used) in [
        // 被调值只看实际取用的分量。花括号里的代码由选中的操作安排执行，不算在内。
        ("", "match (keep,T{}) { (cb,_) => #at cb() }", None),
        ("", "let (cb,_)=(keep,T{}); #at cb()", None),
        ("", "let ((_,cb),_)=((E.A,keep),T{}); #at cb()", None),
        ("", "let r=#at { T{}; 5 }; r", None),
        ("", "let r=#at { let t=T{}; t.n+4 }; r", None),
        ("", "let r=#at if keep()==5 { T{}; 5 } else { 6 }; r", None),
        ("", "let r={ #at: let a=1; T{n:a} }; r.n+4", None),
        ("", "var n=0; #at: for i in 0..1 { n=T{}.n+4 }; n", None),
        ("", "#at: while keep()==8 { T{}; }; 5", None),
        // 选中的原文里其余名字和值的类型都算，包括实参和写入的值。
        ("", "let x=N{}; #at top(x.u.n)", Some("m::N")),
        ("", "let t=T{}; var n=0; #at: n=t.n+4; n", Some("m::T")),
        ("", "let p=(keep(),T{}); #at match p { (5,_)=>5, _=>8 }", Some("m::T")),
        ("", "var t=T{}; #at bump(4,&t.n)", Some("m::T")),
        ("", "#at tally<T>", Some("m::T")),
        // 负载取自哪个变体，由引入它的模式决定。
        ("", "match P.A(5) { P.A(x)=>{ #at: let y=x; y }, P.B=>0 }", Some("m::P")),
        ("", "match P.A(5) { P.A(x)=>{ #at (x+0) }, P.B=>0 }", Some("m::P")),
        ("", "match P.A(5) { P.A(x)=>{ #at: let y=5; x-x+y }, P.B=>0 }", None),
        ("", "match P.A(5) { P.A(x)=>{ #at: let held=1; x-x+5 }, P.B=>0 }", Some("m::P")),
        ("", "#at: N{}.u.n; 5", Some("m::N")),
        ("", "let t=T{}; #at: #pick t.get(); 5", Some("m::T")),
        ("", "let t=T{}; #at: while t.n==8 { break }; 5", Some("m::T")),
        ("", "let q:T?=T{}; #at: while let t=q { break }; 5", Some("m::T")),
        ("", "let q:E?=E.A; #at: while let E.A=q { break }; 5", Some(e)),
        (
            "",
            "var tab:Map<T,i32> = Map(); tab[T{}]=5; \
             #at if alias n=tab[T{}]? { n } else { 8 }",
            Some("m::T"),
        ),
        ("", "#at: return T{}.n+4", Some("m::T")),
        // 函数值取自类型的字段或变体，或由它的变体决定。
        ("", "let h=H{}; #at h.a()", Some("m::H")),
        ("", "let (_,h)=(T{},H{}); #at h.a()", Some("m::H")),
        ("h:H", "#at h.a()", Some("m::H")),
        ("h:(i32,H)", "let (_,x)=h; #at x.a()", Some("m::H")),
        ("h:H?", "if let x=h { #at x.a() } else { 0 }", Some("m::H")),
        ("w:W", "match w { W.With(f)=>#at f(), W.Off=>0 }", Some("m::W")),
        (
            "",
            "match (1,W.With(keep)) { (_,W.With(f))=>#at f(), _=>0 }",
            Some("m::W"),
        ),
        (
            "e:E",
            "let f=match e { E.A=>keep, E.B=>other }; #at f()",
            Some(e),
        ),
        (
            "e:E",
            "let f=if e==E.A { keep } else { other }; #at f()",
            Some(e),
        ),
        // 操作数的类型决定读哪个字段、匹配哪个变体。
        ("t:T", "#at t.n", Some("m::T")),
        ("", "let xs=[T{}]; #at xs[0].n", Some("m::T")),
        // 位置经过的每一层都算，最后读写的字段属于旧类型也一样。
        ("", "let x=N{}; #at x.u.n", Some("m::N")),
        ("", "let xs=[N{}]; #at xs[0].u.n", Some("m::N")),
        ("", "var x=N{}; #at: x.u.n=5; x.u.n", Some("m::N")),
        ("", "var t=T{}; #at raised(&t.n)", Some("m::T")),
        (
            "",
            "var tab:Map<T,i32> = Map(); tab[T{}]=5; #at tab[T{}]",
            Some("m::T"),
        ),
        // 引入名字的语句取决于这个名字的类型。
        ("", "#at: let t=T{}; t.n+4", Some("m::T")),
        ("", "var n=0; #at: for t in [T{}] { n+=t.n+4 }; n", Some("m::T")),
        // 写入的位置同样逐层计算。
        ("", "var t=T{}; #at: t.n+=4; t.n", Some("m::T")),
        (
            "",
            "let q:T?=T{}; #at if let t=q { t.n+4 } else { 8 }",
            Some("m::T"),
        ),
        ("", "let q:E?=E.A; #at if let E.A=q { 5 } else { 8 }", Some(e)),
        ("", "let x=E.A; #at match x { _=>5 }", Some(e)),
        ("t:T", "#at t.get()", Some("m::T")),
        ("", "#at match (E.A,2) { (E.A,n)=>n, _=>0 }", Some(e)),
    ] {
        // 形参用到新类型时，read 只能与类型同批加入，否则它是原有的函数。
        let read = if params.is_empty() {
            "fn read()->i32 { 0 }\n"
        } else {
            ""
        };
        let base = compile(&[file("m", &format!("{head}{read}"), false)]);
        // 两次追加的默认值不同，随后写成相同的原文。
        let with = |n: &str| {
            let types = types.replace("n:i32=1", &format!("n:i32={n}"));
            let read = format!("fn read({params})->i32 {{ {body} }}\n");
            file("m", &format!("{head}{read}{types}"), false)
        };
        let first = apply(&base, &[with("1")]);
        let fork = apply(&apply(&base, &[with("2")]), &[with("1")]);
        assert_eq!(
            first.project_files().unwrap(),
            fork.project_files().unwrap()
        );
        // 语句没有值，只能在前后加代码。捕获的宿主变量同样算在内。
        let (advice, expected) = match body {
            body if body.contains("let held=1") => ("before { let unused=host.x }", 5),
            body if body.contains("#at:") => ("before { let unused=1 }", 5),
            _ => ("map(v) { v+1 }", 6),
        };
        let tip = format!("module tip : sim\npatch up on m.read at #at {{ {advice} }}\n");
        let draft = [with("1"), file("tip", &tip, true)];
        for (base, current) in [(&first, &fork), (&fork, &first)] {
            match (merged(base, current, &draft), used) {
                (Ok(next), None) => {
                    assert_eq!(call(&next, "m::read", &[]), expected, "{body}");
                }
                (Err(error), Some(used)) => assert!(
                    error.contains(used) && error.contains("两侧来源不同"),
                    "{body}: {error}"
                ),
                (result, _) => panic!("{body}: {:?}", result.map(|_| ())),
            }
        }
        // 类型来源相同时，另一侧的无关修改不妨碍合并。
        let mut other = with("1");
        other.text += "struct Spare { n:i32=1 }\n";
        merged(&first, &apply(&first, &[other]), &draft).expect(body);
    }
}

#[test]
fn a_selection_includes_the_values_it_leaves_unwritten() {
    let text = "module m : sim\nstruct U { n:i32=1 }\nenum Kind { Base }\n\
                fn bill(n:i32=1)->i32 { n+4 }\nfn read()->i32 { 0 }\n";
    let types = "struct T { n:i32=1 }\n";
    let base = compile(&[file("m", text, false)]);
    for (defaults, body, site, used) in [
        // 省略的实参和字段取默认值，默认值里再省略的也算。
        (true, "#at bill()", "expr #at", true),
        (true, "#at bill(1)", "expr #at", false),
        (true, "let u=#at U{}; u.n+4", "#at", true),
        (true, "let u=#at U{n:1}; u.n+4", "#at", false),
        (true, "let u=#at (U{n:1} with { n:1 }); u.n+4", "#at", false),
        (false, "#at bill()", "expr #at", false),
        (true, "let f=fn(){ bill() }; #at f()", "#at", true),
        (true, "let f=fn(){ U{}.n+4 }; #at f()", "#at", true),
        (true, "let f=#fun fn(){ bill() }; #at f()", "#at", true),
        (true, "let f=fn(){ bill(1) }; #at f()", "#at", false),
        // 函数值就是它的函数体，包括捕获的值。
        (false, "let t=T{}; let f=#at fn(){ t.n+4 }; f()", "#at", true),
        (
            false,
            "let f=#at fn(){ if true { T{}.n+4 } else { 5 } }; f()",
            "#at",
            true,
        ),
        // 选中的块只看它的结果。
        (
            false,
            "let x={ T{} }; x.n+4",
            "body > let x > init x > block",
            true,
        ),
        (
            false,
            "let x={ T{}; 5 }; x",
            "body > let x > init x > block",
            false,
        ),
    ] {
        let with = |n: &str| {
            let mut text = text.replace("{ 0 }", &format!("{{ {body} }}"));
            if defaults {
                text = text.replace("U { n:i32=1", "U { n:i32=T{}.n");
                text = text.replace("bill(n:i32=1", "bill(n:i32=U{}.n");
            }
            let types = types.replace("n:i32=1", &format!("n:i32={n}"));
            file("m", &(text + &types), false)
        };
        let first = apply(&base, &[with("1")]);
        let fork = apply(&apply(&base, &[with("2")]), &[with("1")]);
        let tip = format!(
            "module tip : sim\npatch up on m.read at {site} {{ before {{ let unused=1 }} }}\n"
        );
        let draft = [with("1"), file("tip", &tip, true)];
        for (base, current) in [(&first, &fork), (&fork, &first)] {
            match (merged(base, current, &draft), used) {
                (Ok(next), false) => assert_eq!(call(&next, "m::read", &[]), 5, "{body}"),
                (Err(error), true) => assert!(
                    error.contains("m::T") && error.contains("两侧来源不同"),
                    "{body}: {error}"
                ),
                (result, _) => panic!("{body}: {:?}", result.map(|_| ())),
            }
        }
    }
}

#[test]
fn a_node_number_of_another_file_is_not_mistaken_for_a_node_of_this_one() {
    let host = file("host", "module host : sim\nfn f()->i32 { 1+2+3 }\n", false);
    let mut checked = 0;
    // 逐个选中 host 里的节点，其中总有与 `U{}` 编号相同的。
    for node in 1..20 {
        let text = format!(
            "module m : sim\npatch prior on host.f at node {node} {{ add 1 }}\n\
             fn read()->i32 {{ let u=#at U{{}}; u.n+4 }}\nstruct U {{ n:i32=1 }}\n"
        );
        let user = |text: &str| [host.clone(), file("m", text, true)];
        let Ok(base) = Release::compile_project(&user(&text)) else {
            continue;
        };
        let base = reopened(&base);
        let with = |n: &str| {
            let text = text.replace("n:i32=1", "n:i32=T{}.n");
            user(&format!("{text}struct T {{ n:i32={n} }}\n"))
        };
        let first = apply(&base, &with("1"));
        let fork = apply(&apply(&base, &with("2")), &with("1"));
        let tip = "module tip : sim\npatch up on m.read at #at { before { let unused=1 } }\n";
        let mut draft = with("1").to_vec();
        draft.push(file("tip", tip, true));
        for (base, current) in [(&first, &fork), (&fork, &first)] {
            let error = merged(base, current, &draft).err().expect(&text);
            assert!(error.contains("tip::up") && error.contains("m::T"), "{error}");
        }
        checked += 1;
    }
    assert!(checked > 2, "{checked}");
}

#[test]
fn a_selected_extension_member_belongs_to_the_module_that_adds_it() {
    let host = "module m : sim\nstruct U { n:i32=1 }\nstruct Data { Extra:i32=5 }\n\
                enum Kind { Base, Spare, Carry(Data) }\n\
                fn keep()->i32 { 5 }\nfn other()->i32 { 8 }\nfn U.fee(self:U)->i32 { 5 }\n\
                fn boxed<A>(value:A)->Data { Data{} }\n";
    let reader = "module reader : sim\nuse m.U\nfn read()->i32 { 5 }\n";
    let feature = "module feature : sim\nfn witness(x:m.T)->i32 { 0 }\n\
                   extend m.U { fee:i32=5 }\nextend m.Kind { Extra else m.Kind.Base, Load(n:i32) else m.Kind.Base }\n";
    let base = compile(&[file("m", host, false), file("reader", reader, true)]);
    let fee = "m::U.#member.fee";
    let extra = "m::Kind.Extra";
    for (body, member, used) in [
        ("let x=#at (m.U{} with { fee:5 }); x.fee", fee, true),
        ("let x=#at m.U{fee:5}; x.fee", fee, true),
        ("let x=#at m.U{}; x.fee", fee, true),
        ("let x=m.U{}; #at x.fee", fee, true),
        ("let x=#at m.Kind.Extra; 5", extra, true),
        (
            "let x=m.Kind.Extra; #at match x { m.Kind.Extra=>5, _=>8 }",
            extra,
            true,
        ),
        // 间接调用的来源同样以扩展为准。
        (
            "let x=m.U{}; let f=if x.fee==5 { m.keep } else { m.other }; #at f()",
            fee,
            true,
        ),
        (
            "let x=m.Kind.Extra; let f=match x { m.Kind.Extra=>m.keep, _=>m.other }; #at f()",
            extra,
            true,
        ),
        (
            "let x=m.Kind.Extra; \
             let f=match x { m.Kind.Base=>m.other, _=>m.keep }; #at f()",
            extra,
            true,
        ),
        (
            "let x=m.U{fee:5}; let y=m.U{fee:6}; \
             let f=if x==y { m.other } else { m.keep }; #at f()",
            fee,
            true,
        ),
        ("let f=fn(){ let x=m.U{fee:5}; x.fee }; #at f()", fee, true),
        // 通知捕获的负载取自扩展的变体。
        (
            "match m.Kind.Load(5) { m.Kind.Load(x)=>{ #at: let held=1; x-x+5 }, _=>0 }",
            "m::Kind.Load",
            true,
        ),
        // 负载的字段与枚举的变体同名，两者无关。类型实参也不是接收者。
        ("#at m.boxed(m.Kind.Base).Extra", extra, false),
        (
            "match m.Kind.Carry(m.Data{}) { m.Kind.Carry(x)=>#at x.Extra, _=>0 }",
            extra,
            false,
        ),
        // 同名方法与扩展的字段无关。
        ("let x=m.U{}; #at x.fee()", fee, false),
        ("let x=U{}; #at U.fee(x)", fee, false),
        ("let x=m.U{}; #at x.n; 5", fee, false),
    ] {
        let with = |n: &str| {
            vec![
                file("m", &format!("{host}struct T {{ n:i32={n} }}\n"), false),
                file("reader", &reader.replace("{ 5 }", &format!("{{ {body} }}")), true),
                file("feature", feature, true),
            ]
        };
        // feature 引入时用到各自的 T，随后把 T 改成相同的内容。
        let first = apply(&base, &with("1"));
        let fork = apply(&apply(&base, &with("2")), &with("1"));
        for name in ["m::U", "m::Kind", "reader::read"] {
            assert_eq!(origin(&first, name), origin(&fork, name), "{name}");
        }
        assert_ne!(origin(&first, member), origin(&fork, member));
        let mut draft = with("1");
        let unused = match body.contains("held") {
            true => "host.x",
            false => "1",
        };
        let tip = format!(
            "module tip : sim\npatch up on reader.read at #at {{ before {{ let unused={unused} }} }}\n"
        );
        draft.push(file("tip", &tip, true));
        for (base, current) in [(&first, &fork), (&fork, &first)] {
            match merged(base, current, &draft) {
                Ok(next) if !used => assert_eq!(call(&next, "reader::read", &[]), 5),
                Err(error) if used => assert!(
                    error.contains("tip.fox") && error.contains(member),
                    "{body}: {error}"
                ),
                result => panic!("{body}: {:?}", result.map(|_| ())),
            }
        }
        assert_eq!(call(&apply(&first, &draft), "reader::read", &[]), 5);
    }
}

#[test]
fn an_extension_module_added_on_both_sides_keeps_its_members_apart() {
    let host = "module m : sim\nstruct U { n:i32=1 }\nenum Kind { Base }\n";
    let reader = "module reader : sim\nfn read()->i32 { 5 }\n";
    let feature = "module feature : sim\nextend m.U { fee:i32=5 }\n\
                   extend m.Kind { Load(n:i32) else m.Kind.Base }\n";
    let body = "{ match m.Kind.Load(5) { m.Kind.Load(x)=>{ #at: let y=1; x-x+5 }, _=>0 } }";
    let base = compile(&[file("m", host, false), file("reader", reader, true)]);
    let with = |feature: &str| {
        vec![
            file("m", host, false),
            file("reader", &reader.replace("{ 5 }", body), true),
            file("feature", feature, true),
        ]
    };
    // 两侧没有各自追加的声明，只有整个扩展模块来自不同的提交。
    let first = apply(&base, &with(feature));
    let fork = apply(&base, &with(&feature.replace("=5", "=6")));
    let fork = apply(&fork, &with(feature));
    assert_eq!(
        first.project_files().unwrap(),
        fork.project_files().unwrap()
    );
    for name in ["m::U.fee", "m::Kind.Load"] {
        assert_ne!(origin(&first, name), origin(&fork, name), "{name}");
    }
    assert_eq!(origin(&first, "reader::read"), origin(&fork, "reader::read"));
    for (user, used) in [
        ("fn read(u:m.U)->i32 { u.fee }", true),
        ("fn read(u:m.U)->i32 { u.n }", false),
        // 省略扩展的字段，不算引用贡献它的模块。
        ("fn read()->i32 { m.U{}.n }", false),
        // 名字都写在 reader 里，通知只捕获取出的负载。
        ("patch up on reader.read at #at { before { let unused=host.x } }", true),
        ("patch up on reader.read at #at { before { let unused=1 } }", false),
    ] {
        let mut draft = with(feature);
        draft.push(file("user", &format!("module user : sim\n{user}\n"), true));
        for (base, current) in [(&first, &fork), (&fork, &first)] {
            match merged(base, current, &draft) {
                Ok(next) if !used => assert_eq!(call(&next, "reader::read", &[]), 5),
                Err(error) if used => assert!(error.contains("user.fox"), "{user}: {error}"),
                result => panic!("{user}: {:?}", result.map(|_| ())),
            }
        }
    }
}

#[test]
fn a_patch_on_a_folded_value_does_not_change_the_records_of_its_module() {
    let host = "module m : sim\nfn one()->i32 { 1 }\n";
    let base = compile(&[file("m", host, false)]);
    let types = "struct T { n:i32 }\nstruct Pair { t:T }\n";
    let added = apply(&base, &[file("m", &format!("{host}{types}"), false)]);
    let user = "module s : sim\nconst saved:m.Pair=m.Pair{t:m.T{n:3}}\n\
                const plain:i32=m.T{n:4}.n\nfn read()->i32 { saved.t.n+plain }\n";
    let tip = "module tip : sim\n\
               patch up on s.saved at record > field t > record > field n > lit 3 { add 1 }\n";
    let open = |release: Release| Release::decode(&release.encode().unwrap()).unwrap();
    let edit = |release: &Release, path: &str, text: &str| {
        open(release.edit(&json!([{"path":path,"add":text}])).unwrap())
    };
    let first = edit(&added.without_project(), "s.fox", user);
    assert_eq!(call(&first, "s::read", &[]), 7);
    // 装上补丁后初值不再折叠，导入表随之改变，s 自己没有变。
    let patched = edit(&first, "tip.fox", tip);
    assert_eq!(call(&patched, "s::read", &[]), 8);
    let removed = open(patched.remove(&["tip"]).unwrap());
    let revised = json!([{"revise":"s::read","body":"{ 9 }"}]);
    let revised = open(removed.edit(&revised).unwrap());
    let plain = json!([{"revise":"s::plain","body":"{ 4 }"}]);
    let plain = open(edit(&revised, "tip.fox", tip).edit(&plain).unwrap());
    for next in [&patched, &removed, &revised, &plain] {
        for name in ["s::saved", "s::read"] {
            assert_eq!(origin(next, name), origin(&first, name), "{name}");
        }
    }
    // 初值折叠以后，缺少的记录仍能查出。
    for release in [&first, &patched, &revised] {
        let mut archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
        let group = &mut archive["introductions"]["s"]["group"];
        let member = group.as_array_mut().unwrap().iter_mut();
        let member = member.filter(|member| member["module"] == "s").next().unwrap();
        assert!(member["additions"]["m::T"].is_string());
        member["additions"].as_object_mut().unwrap().remove("m::T");
        assert!(Release::decode(&archive.to_string()).is_err());
    }
}

/// 一侧把 old 改成 new，另一侧给 old 中 `#at` 的语句加补丁。expected 为合并后 m::read 的结果，
/// None 表示要求确认。单线编辑由同一位作者完成，语句标签只选位置，始终可以继续。
fn beside_a_statement_patch(
    old: &[SourceFile],
    new: &[SourceFile],
    target: &str,
    expected: Option<i32>,
    what: &str,
) {
    let tip = format!("module tip : sim\npatch up on {target} at #at {{ before {{ let unused=1 }} }}\n");
    let with_tip = |files: &[SourceFile]| [files, &[file("tip", &tip, true)]].concat();
    let base = compile(old);
    let first = apply(&base, &with_tip(old));
    let fresh = compile(&with_tip(new));
    let single = apply(&first, &with_tip(new));
    let result = call(&fresh, "m::read", &[]);
    assert_eq!(call(&single, "m::read", &[]), result, "{what}");
    let mine = with_tip(old);
    for (left, right) in [(new, &mine[..]), (&mine[..], new)] {
        match (merged(&base, &apply(&base, left), right), expected) {
            (Ok(next), Some(expected)) => {
                assert_eq!(result, expected, "{what}");
                assert_eq!(call(&next, "m::read", &[]), expected, "{what}");
            }
            (Err(error), None) => assert!(error.contains("tip::up"), "{what}: {error}"),
            (result, _) => panic!("{what}: {:?}", result.map(|_| ())),
        }
    }
}

#[test]
fn a_labelled_statement_keeps_the_function_it_calls() {
    let text = "module m : sim\nvar k:i32=0\nfn keep() { k=5 }\nfn five()->i32 { 5 }\n\
                struct H { a:escaping sim fn()=keep }\nfn read()->i32 { BODY }\n";
    let types = "struct T { n:i32=42 }\nfn T.other() { k=42 }\nfn T.more()->i32 { T{}.n }\n";
    let direct = "let cb:sim fn()=keep; #at: cb(); k";
    let held = "let h=H{}; #at: h.a(); k";
    let value = "let cb:sim fn()->i32=five; #at: let y=cb(); y";
    let assigned = "let cb:sim fn()->i32=five; var y=0; #at: y=cb(); y";
    let nested = "let cb:sim fn()->i32=five; var y=0; #at: y=cb()+cb()-cb(); y";
    for (body, from, to, more, expected) in [
        (direct, "=keep;", "=T.other;", "", None),
        // 值取自字段默认值或状态。
        (held, "sim fn()=keep }", "sim fn()=T.other }", "", None),
        (
            "hook.a=keep; #at: hook.a(); k",
            "hook.a=keep",
            "hook.a=T.other",
            "",
            None,
        ),
        // 一字未改的语句变成直接调用函数或方法。
        (
            "let cb:sim fn()=keep; #at: (cb)(); k",
            "let cb:sim fn()=keep;",
            "let spare=0;",
            "fn cb() { k=T{}.n }\n",
            None,
        ),
        (
            held,
            "let h=H{};",
            "let h=V{};",
            "struct V { n:i32=1 }\nfn V.a(self:V) { k=42 }\n",
            None,
        ),
        // 初值、赋值和同一条语句里的每处调用都要核对。
        (value, "=five;", "=T.more;", "", None),
        (assigned, "=five;", "=T.more;", "", None),
        (nested, "=five;", "=T.more;", "", None),
        // 后面的语句和花括号里的代码不属于选中的语句。
        (
            "let cb:sim fn()->i32=five; #at: let y=5; cb()-cb()+y",
            "=five;",
            "=T.more;",
            "",
            Some(5),
        ),
        (
            "let cb:sim fn()->i32=five; #at: if 1==2 { cb(); }; 5",
            "=five;",
            "=T.more;",
            "",
            Some(5),
        ),
        // 改写语句本身，或改动与它无关。
        (direct, "cb(); k", "T.other(); k", "", Some(42)),
        (direct, "cb(); k", "cb(); T.other(); k", "", Some(42)),
        // 整句文字都换掉时，按原文位置找不到对应，合并仍要确认位置。
        (direct, "cb(); k", "k=7; k", "", None),
        (direct, "cb(); k", "cb(); k+1", "", Some(6)),
        (direct, "let cb", "let z=T{}; let cb", "", Some(5)),
        (value, "let cb", "let z=T{}; let cb", "", Some(5)),
        (value, "; y", "; y+T{}.n", "", Some(47)),
        (value, "let y=cb()", "let y=T{}.n", "", None),
    ] {
        let mut old = text.replace("BODY", body);
        if body.contains("hook") {
            old += "var hook:H=H{}\n";
        }
        let new = old.replacen(from, to, 1);
        assert_ne!(old, new);
        let new = [file("m", &(new + types + more), false)];
        let old = [file("m", &old, false)];
        beside_a_statement_patch(&old, &new, "m.read", expected, &format!("{body} | {to}"));
    }
}

#[test]
fn an_unchanged_statement_keeps_the_declarations_it_names() {
    let text = "module m : sim\nstruct U { n:i32=5 }\nvar tally<A>:i32=5\n\
                fn five()->i32 { 5 }\nfn read()->i32 { BODY }\n";
    let types = "struct T { n:i32=42 }\n";
    let field = "let x=U{}; #at: (x.n); x.n";
    let named = "let x=U{}; #at: let y=x.n; y";
    for (body, from, to, expected) in [
        // 语句一字未改，读到的却是另一个类型的字段，或局部变量变成了声明。
        (field, "x=U{}", "x=T{}", None),
        (named, "x=U{}", "x=T{}", None),
        (
            "let x:sim fn()->i32=five; #at: let y=(x)(); y",
            "let x:sim fn()->i32=five;",
            "let z=5;",
            None,
        ),
        // 作者改写了语句，或改动与它无关。
        (field, "(x.n)", "(x.n+1)", Some(5)),
        (field, "let x", "let z=T{}; let x", Some(5)),
        (field, "x.n ", "x.n+T{}.n ", Some(47)),
        ("#at: tally<U>; 5", "tally<U>", "tally<T>", Some(5)),
        (named, "let y=x.n", "let y=T{}.n", Some(42)),
        (named, "let x=U{}", "let z=T{}; let x=U{}", Some(5)),
        // 局部变量的值从哪里来可以修改，与表达式标签相同，也不取决于语句以什么结尾。
        ("let x=5; var y=0; #at: y=x; y", "#at", "#fresh: let x=T{}.n; #at", Some(42)),
        ("let x=5; var y=0; #at: y=x+0; y", "#at", "#fresh: let x=T{}.n; #at", Some(42)),
        (named, "x=U{}", "x=U{n:T{}.n}", Some(42)),
        (named, "#at", "let x=U{n:T{}.n}; #at", Some(42)),
        (
            "let x=U{}; #at: let y=x.n; let x=U{n:42}; y",
            "let x=U{}; #at: let y=x.n; let x=U{n:42}",
            "let x=U{n:42}; #at: let y=x.n; let x=U{}",
            Some(42),
        ),
        (
            "#orig: let (x,_)=(U{},0); #at: let y=x.n; y",
            "let (x,_)=(U{},0)",
            "let (x,t)=(U{},T{})",
            Some(5),
        ),
        (
            "var v=0; if true { let x=U{}; #at: v=x.n }; v",
            "if true",
            "if true { let x=U{} }; if true",
            Some(5),
        ),
        (
            "if 1==2 { let x=U{}; x; }; let x=U{n:42}; #at: let y=x.n; y",
            "let x=U{n:42}",
            "let x=U{}",
            Some(5),
        ),
    ] {
        let old = text.replace("BODY", body);
        let new = old.replacen(from, to, 1);
        assert_ne!(new, old);
        // 去掉局部变量以后，同名的函数接替它。
        let extra = match to {
            "let z=5;" => "fn x()->i32 { T{}.n }\n",
            _ => "",
        };
        let [old, new] = [old, new + types + extra].map(|text| [file("m", &text, false)]);
        beside_a_statement_patch(&old, &new, "m.read", expected, &format!("{body} | {to}"));
    }
}

#[test]
fn a_captured_host_variable_is_not_mistaken_for_one_of_the_clause() {
    let host = "module m : sim\nfn read()->i32 { let x=5; #spot (x+1) }\n";
    let policy = "module policy : sim\npatch relay on m.read at #spot {\n\
                  map(v) { let z=0; #at: let y=host.x; y }\n}\n";
    let files = |policy: &str| [file("m", host, false), file("policy", policy, true)];
    // 两个文件各自从头编号，宿主的 x 与通知体里的 z 编号相同。
    let new = policy.replace("let z=0", "let z=T{}.n") + "struct T { n:i32=42 }\n";
    beside_a_statement_patch(&files(policy), &files(&new), "policy.relay", Some(5), "host.x");
}

#[test]
fn a_single_author_can_replace_what_a_labelled_statement_calls() {
    let text = "module m : sim\nvar k:i32=0\nfn read()->i32 { BODY }\n";
    let tip = "module tip : sim\npatch up on m.read at #at { before { let unused=1 } }\n";
    let inline = "let cb:sim fn()=#one fn(){ k=5 }; #at: cb(); k";
    let pair = "let cb:sim fn(i32,i32)=#one fn(x:i32,y:i32){ k=x }; #at: cb(5,42); k";
    let capture = "let x=5; let cb:sim fn()=fn(){ k=x }; #at: cb(); k";
    for (body, from, to, expected) in [
        (inline, "#one fn(){ k=5 }", "#two fn(){ k=T{}.n }", 42),
        (inline, "k=5", "k=T{}.n", 42),
        (inline, "let cb", "let z=T{}; let cb", 5),
        (pair, "x:i32,y:i32", "y:i32,x:i32", 42),
        (pair, "let cb", "let z=T{}; let cb", 5),
        (capture, "let cb", "let x=T{}.n; let cb", 42),
        (capture, "let cb", "let z=T{}; let cb", 5),
    ] {
        let old = text.replace("BODY", body);
        let new = old.replacen(from, to, 1) + "struct T { n:i32=42 }\n";
        let with = |text: &str| [file("m", text, false), file("tip", tip, true)];
        let first = compile(&with(&old));
        assert_eq!(call(&first, "m::read", &[]), 5);
        assert_eq!(call(&apply(&first, &with(&new)), "m::read", &[]), expected, "{to}");
    }
    // 启用所在的补丁，同时换掉默认值，或初值上另装有补丁。
    let host = "module m : sim\nvar k:i32=0\nfn keep() { k=5 }\nfn other() { k=42 }\n\
                struct H { a:escaping sim fn()=keep }\nfn plain()->i32 { 1 }\n";
    let policy = "module policy : sim\nuse m.*\npatch relay when ON on m.plain {\n\
                  map(v) { let h=#pick H{}; #at: h.a(); k }\n}\nconst ON:bool=false\n";
    let tip = "module tip : sim\npatch up on policy.relay at #at { before { let unused=1 } }\n\
               patch observe on policy.relay at #pick { before { let unused=1 } }\n";
    let with = |host: &str, policy: &str| {
        [
            file("m", host, false),
            file("policy", policy, true),
            file("tip", tip, true),
        ]
    };
    let first = compile(&with(host, policy));
    assert_eq!(call(&first, "m::plain", &[]), 1);
    let enabled = policy.replace("=false", "=true");
    let switched = host.replace("=keep }", "=other }");
    for (host, expected) in [(host, 5), (&switched, 42)] {
        let next = apply(&first, &with(host, &enabled));
        assert_eq!(call(&next, "m::plain", &[]), expected);
    }
}

#[test]
fn a_label_selects_the_operation_and_not_where_its_operands_come_from() {
    let library = "module d : sim\nstruct U { n:i32=5 }\nstruct V { n:i32=42 }\nenum E { A(U), B(U) }\n";
    let text = "module m : sim\nuse d.*\nfn read()->i32 { BODY }\n";
    let arms = "let e=E.A(U{}); match e { E.A(x)=>#at (x.n+0), E.B(x)=>x.n }";
    for (body, from, to, extra) in [
        ("let x=U{}; #at (x.n+0)", "U{}", "U{n:42}", ""),
        ("let x=U{}; #at (x.n+0)", "U{}", "V{}", ""),
        ("let x=U{}; #at (x.n+0)", "#at", "let x=U{n:42}; #at", ""),
        // 新枚举恰好同名时也一样。
        (arms, "U{}", "U{n:42}", "enum E { A(U), B(U) }\n"),
        // 整条语句的标签相同。
        ("let x=U{}; #at: let y=x.n; y", "#at", "let x=U{n:42}; #at", ""),
        (
            "let e=E.A(U{}); match e { E.A(x)=>{ #at: let y=x.n; y }, E.B(x)=>x.n }",
            "U{}",
            "U{n:42}",
            "enum E { A(U), B(U) }\n",
        ),
    ] {
        let old = text.replace("BODY", body);
        let new = old.replacen(from, to, 1) + extra;
        let files = |text: &str| [file("d", library, false), file("m", text, false)];
        beside_a_statement_patch(&files(&old), &files(&new), "m.read", Some(42), to);
    }
}

#[test]
fn a_type_inserted_beside_a_rewritten_function_keeps_the_selected_call() {
    let text = "module m : sim\nfn keep()->i32 { 5 }\nfn read()->i32 { keep() }\n";
    let base = compile(&[file("m", text, false)]);
    let upstream = [file(
        "m",
        &text.replace("fn read", "struct X { n:i32=1 }\nfn read"),
        false,
    )];
    let draft = [
        file("m", &text.replace("{ keep() }", "{ #at keep()+1 }"), false),
        file(
            "tip",
            "module tip : sim\npatch up on m.read at #at { map(v) { v+1 } }\n",
            true,
        ),
    ];
    for (left, right) in [
        (&upstream[..], &draft[..]),
        (&draft[..], &upstream[..]),
    ] {
        let next = merged(&base, &apply(&base, left), right).unwrap();
        retained(&base, &next);
        assert_eq!(call(&next, "m::read", &[]), 7);
    }
    // 两侧在同一处插入不同的类型，先后次序由作者决定。
    let other = [file(
        "m",
        &text.replace("fn read", "enum Y { A }\nfn read"),
        false,
    )];
    for (left, right) in [(&upstream, &other), (&other, &upstream)] {
        let error = merged(&base, &apply(&base, left), right).err().unwrap();
        assert!(
            error.contains("struct X") && error.contains("enum Y"),
            "{error}"
        );
    }
}

#[test]
fn members_and_methods_with_one_name_stay_apart_in_either_order() {
    let text = "module m : sim\nfn one()->i32 { 1 }\n";
    let types = "struct T { x:i32=({ let f=fn(n:i32){ n+1 }; f(6) }) }\n\
                 enum E { A(i32), B(n:i32) else E.A(#p n+1) }\n";
    let methods = "fn T.x()->i32 { 42 }\nfn E.B()->i32 { 43 }\n\
                   fn both()->i32 { T{}.x*100+T.x() }\n";
    let tip = "module tip : sim\npatch field on m.T.#member.x { map(v) { v+1 } }\n\
               patch part on m.E.B at #p { map(v) { v+1 } }\n";
    let base = compile(&[file("m", text, false)]);
    let with = |added: &str| file("m", &format!("{text}{added}"), false);
    let lambda = |release: &Release, member: &str| {
        let info = release.inspect(member).unwrap();
        origin(release, info["anonymous"][0].as_str().unwrap())
    };
    let members = [["m::T.x", "m::T.#member.x"], ["m::E.B", "m::E.#member.B"]];

    let typed = apply(&base, &[with(types)]);
    let all = format!("{types}{methods}");
    let patched = apply(&typed, &[with(types), file("tip", tip, true)]);
    let later = apply(&patched, &[with(&all), file("tip", tip, true)]);
    for [old, new] in members {
        assert_eq!(origin(&typed, old), origin(&later, new));
        assert_ne!(origin(&later, old), origin(&later, new));
        assert_eq!(typed.reported_address(&later, old.into()), new);
    }
    assert_eq!(
        lambda(&typed, "m::T.x"),
        lambda(&later, "m::T.#member.x")
    );
    for (patch, [_, member]) in [("tip::field", members[0]), ("tip::part", members[1])] {
        assert_eq!(origin(&patched, patch), origin(&later, patch));
        let [before, after] = [&patched, &later].map(|r| r.inspect(patch).unwrap());
        let field = "introducedTargetOrigin";
        assert_eq!(before[field], after[field]);
        assert_eq!(after["editableTarget"]["owner"], member);
    }
    assert_eq!(call(&later, "m::both", &[]), 842);

    // 同一批写下时，成员和方法也各有来源，补丁可以分别选中。
    let once = apply(&base, &[with(&all)]);
    let both = "module tip : sim\npatch field on m.T.#member.x { map(v) { v+1 } }\n\
                patch method on m.T.x { map(v) { v+5 } }\n";
    let once = apply(&once, &[with(&all), file("tip", both, true)]);
    for [method, member] in members {
        assert_ne!(origin(&once, method), origin(&once, member));
    }
    assert_eq!(call(&once, "m::both", &[]), 847);
    let moved = json!([{"retarget":"tip::field","target":"m::one","key":"$entry"}]);
    let moved = reopened(&once.edit(&moved).unwrap());
    let info = moved.inspect("tip::field").unwrap();
    assert_eq!(info["introducedTarget"]["owner"], members[0][1]);
    assert_eq!(origin(&moved, "tip::field"), origin(&once, "tip::field"));
    assert_eq!(call(&moved, "m::both", &[]), 747);
}

#[test]
fn types_added_to_two_modules_can_contain_each_other() {
    let a = "module a : sim\nfn one()->i32 { 1 }\n";
    let b = "module b : sim\nvar kept:i32=5\nfn two()->i32 { kept += 1; kept }\n";
    let base = compile(&[file("a", a, false), file("b", b, false)]);
    let mut files = vec![
        file(
            "a",
            &format!(
                "{a}struct A {{ b:b.B?, n:i32=1 }}\n\
                 fn A.deep(self:A)->i32 {{ if let x=self.b {{ x.size() }} else {{ 0 }} }}\n"
            ),
            false,
        ),
        file(
            "b",
            &format!(
                "{b}struct B {{ all:[a.A]=[], k:i32=4 }}\nfn B.size(self:B)->i32 {{ self.k }}\n\
                 fn deep()->i32 {{ a.A{{ b:B{{}} }}.deep() }}\n"
            ),
            false,
        ),
    ];
    let next = apply(&base, &files);
    retained(&base, &next);
    let mut live = base.instantiate().unwrap();
    assert_eq!(live.invoke("b::two", &[]).unwrap(), 6);
    let plan = live
        .prepare_project(&base, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("b::two", &[]).unwrap(), 7);
    assert_eq!(live.invoke("b::deep", &[]).unwrap(), 4);
    // 使用它们的模块可以加入再撤下，不影响这两个类型。
    files.push(file(
        "c",
        "module c : sim\nvar held:a.A=default\nextend b.B { extra:i32=2 }\n\
         fn go()->i32 { held.n += 1; held.n+b.B{}.extra }\n",
        true,
    ));
    let used = apply(&next, &files);
    retained(&next, &used);
    assert_eq!(call(&used, "c::go", &[]), 4);
    files.pop();
    files[0].text += "enum Kind { P, Q(A) }\n";
    let last = apply(&used, &files);
    for name in names(&next) {
        assert_eq!(origin(&next, &name), origin(&last, &name), "{name}");
    }
}

#[test]
fn a_numeric_label_in_a_type_added_by_the_same_batch_can_be_selected() {
    let text = "module m : sim\nfn inc(n:i32)->i32 { n+1 }\nfn read()->i32 { 0 }\n";
    let base = compile(&[file("m", text, false)]);
    let draft = [file(
        "m",
        &format!(
            "{}struct Row {{ n:i32=#e995 inc(1) }}\n\
             enum Pick {{ One(i32), Two(n:i32) else Pick.One(#e996 inc(n)) }}\n",
            text.replace("{ 0 }", "{ Row{}.n }")
        ),
        false,
    )];
    let patches = json!([
        {"patch":"tip::p","target":"m::Row.n","key":"e995","op":"add","value":10},
        {"patch":"tip::q","target":"m::Pick.Two","key":"e996","op":"add","value":20}
    ]);
    let next = reopened(&derive(&base, &draft, patches).unwrap());
    assert_eq!(call(&next, "m::read", &[]), 12);
    for (patch, key) in [("tip::p", "e995"), ("tip::q", "e996")] {
        assert_eq!(next.inspect(patch).unwrap()["editableTarget"]["key"], key);
    }
}

#[test]
fn a_merge_does_not_let_a_new_type_take_over_a_draft_reference() {
    let files = [
        file("a", "module a : sim\nstruct Other { n:i32=1 }\n", false),
        file("b", "module b : sim\nstruct Rate { n:i32=2 }\n", false),
        file(
            "bill",
            "module bill : sim\nuse a.*\nuse b.*\nfn total()->i32 { 9 }\n",
            false,
        ),
    ];
    let base = compile(&files);
    let mut upstream = files.to_vec();
    upstream[0].text += "struct Rate { n:i32=1 }\n";
    for item in [
        "fn mine()->i32 { Rate{}.n }",
        "fn mine(rate:Rate)->i32 { 1 }",
        "struct Mine { rate:Rate }",
        "fn Rate.mine()->i32 { 1 }",
    ] {
        let mut draft = files.to_vec();
        draft[2].text += item;
        draft[2].text += "\n";
        for (left, right) in [(&upstream, &draft), (&draft, &upstream)] {
            let current = apply(&base, left);
            let error = merged(&base, &current, right).err().expect(item);
            assert!(
                error.contains("a::Rate") && error.contains("b::Rate"),
                "{error}"
            );
        }
        draft[2].text = draft[2].text.replace("Rate", "b.Rate");
        let next = merged(&base, &apply(&base, &upstream), &draft).unwrap();
        retained(&base, &next);
    }
}
