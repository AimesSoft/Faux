//! 在已有 struct 和 extend 里增删字段，类型、其余字段和无关声明保留引入身份，活动实例的
//! 旧值补上新字段的默认值。撤下、改名和换类型都要写明去处。每次派生后都从归档重开。
use faux::SourceFile;
use faux_exec::model::Projection;
use faux_pipeline::{
    evolution::{Error, Instance, Migration},
    release::Release,
};
use serde_json::{Value, json};

fn file(name: &str, text: &str) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod: name != "store",
    }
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

fn project(files: &[SourceFile]) -> Release {
    reopened(&Release::compile_project(files).unwrap())
}

fn derive(base: &Release, files: &[SourceFile]) -> Result<Release, String> {
    base.with_project_files(files, &Default::default(), &json!([]))
}

fn apply(base: &Release, files: &[SourceFile]) -> Release {
    let next = derive(base, files).unwrap();
    next.check_project_base(base).unwrap();
    assert_eq!(next.project_files().unwrap(), files);
    reopened(&next)
}

/// 替换其中一处文字。
fn edited(files: &[SourceFile], at: usize, from: &str, to: &str) -> Vec<SourceFile> {
    let mut files = files.to_vec();
    assert_eq!(files[at].text.matches(from).count(), 1, "{from}");
    files[at].text = files[at].text.replace(from, to);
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

/// 除 withdrawn 以外，基础版的定义和成员都仍在，来源不变。
fn retained(base: &Release, next: &Release, withdrawn: &[&str]) {
    for name in names(base) {
        if !withdrawn.iter().any(|gone| name == *gone) {
            // 新增的同名方法会占用字段原来的写法。
            let now = base.reported_address(next, name.clone());
            assert_eq!(origin(base, &name), origin(next, &now), "{name}");
        }
    }
    let impact = base.impact(next);
    assert_eq!(impact["reintroduced"], json!([]), "{impact}");
    assert_eq!(impact["members"]["removed"], json!(withdrawn), "{impact}");
}

fn call(release: &Release, name: &str, args: &[Value]) -> Value {
    release.instantiate().unwrap().invoke(name, args).unwrap()
}

fn adopt(
    live: &mut Instance<'_>,
    base: &Release,
    next: &Release,
    migration: Migration,
) -> Result<(), Error> {
    let plan = live.prepare_project(base, next, migration)?;
    live.adopt(&plan)
}

fn blocked(result: Result<(), Error>) -> String {
    match result {
        Err(Error::Blocked(why)) => why.join("\n"),
        other => panic!("{other:?}"),
    }
}

fn field(name: &str) -> Projection {
    Projection::Field(name.into())
}

const STORE: &str = "module store : sim
struct Row { qty:i32, rank:i32=2 }
enum Slot { Empty, Held(Row), Pair(i32,Row) }
struct Book { main:Row, list:[Row], named:OrderedMap<Text,Row>, spare:Row?, fixed:[Row;2], slot:Slot, both:(i32,Row) }
var book:Book = Book { main:Row{qty:1}, list:[], named:OrderedMap(), spare:none, fixed:[Row{qty:8},Row{qty:9}], slot:Slot.Empty, both:(4,Row{qty:5}) }
var other:i32 = 0
fn seed() {
    other += 1
    book.main.qty += 10
    book.list = [Row { qty:20, rank:21 }]
    book.named[\"a\"] = Row { qty:30 }
    book.spare = Row { qty:40 }
    book.slot = Slot.Pair(3, Row { qty:50 })
}
fn total()->i32 { book.main.qty + book.list[0].qty + book.fixed[1].qty }
fn fresh()->Row { Row { qty:6 } }
fn later(n:i32)->i32 { n + 1 }
";

fn store() -> Vec<SourceFile> {
    vec![file("store", STORE)]
}

#[test]
fn a_defaulted_field_at_any_position_fills_nested_live_values() {
    let base = project(&store());
    let positions = [
        "struct Row { note:Text=\"new\", qty:i32, rank:i32=2 }",
        "struct Row { qty:i32, note:Text=\"new\", rank:i32=2 }",
        "struct Row { qty:i32, rank:i32=2, note:Text=\"new\" }",
        "struct Row {\r\n    qty: i32 // 数量\r\n    rank: i32 = 2\r\n    note: Text = \"new\"\r\n}",
    ];
    for written in positions {
        let mut live = base.instantiate().unwrap();
        live.call("store::seed").unwrap();
        let paths = [
            vec![field("main"), field("qty")],
            vec![field("list"), Projection::Index(0), field("rank")],
            vec![field("named"), Projection::Key("a".into()), field("qty")],
        ];
        let handles = paths.map(|path| live.handle("store::book", &path).unwrap());
        let before = live.value("store::book").unwrap();
        let files = edited(&store(), 0, "struct Row { qty:i32, rank:i32=2 }", written);
        let next = apply(&base, &files);
        retained(&base, &next, &[]);
        assert_eq!(
            base.impact(&next)["members"]["added"],
            json!(["store::Row.note"])
        );
        let added = origin(&next, "store::Row.note");
        assert!(added["addition"].is_string());
        assert_ne!(added["change"], origin(&base, "store::Row.qty")["change"]);
        let source = &next.inspect("store::Row.note").unwrap()["projectSource"]["range"];
        let range: std::ops::Range<usize> = serde_json::from_value(source.clone()).unwrap();
        assert!(files[0].text[range].starts_with("note"));

        adopt(&mut live, &base, &next, Migration::default()).unwrap();
        let row = |qty: i32, rank: i32| json!({"qty":qty,"rank":rank,"note":"new"});
        assert_eq!(
            live.value("store::book").unwrap(),
            json!({
                "main":row(11,2), "list":[row(20,21)], "named":{"a":row(30,2)},
                "spare":{"some":row(40,2)}, "fixed":[row(8,2),row(9,2)],
                "slot":{"Pair":{"0":3,"1":row(50,2)}}, "both":{"0":4,"1":row(5,2)}
            }),
            "{before}"
        );
        for (handle, expected) in handles.iter().zip([11, 21, 30]) {
            assert_eq!(live.resolve(handle).unwrap(), expected);
        }
        assert_eq!(live.value("store::other").unwrap(), 1);
        live.call("store::seed").unwrap();
        assert_eq!(live.value("store::other").unwrap(), 2);
        assert_eq!(live.resolve(&handles[0]).unwrap(), 21);
        assert_eq!(live.invoke("store::fresh", &[]).unwrap(), row(6, 2));
    }
}

#[test]
fn computed_defaults_and_their_closures_keep_a_separate_identity() {
    let base = project(&store());
    let files = edited(
        &store(),
        0,
        "rank:i32=2 }",
        "rank:i32=2, tax:i32=later(4)*2, cost:i32=({ let f = fn(x:i32) { later(x) * 3 }; f(1) }) }",
    );
    let next = apply(&base, &files);
    retained(&base, &next, &[]);
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    let row = |qty: i32| json!({"qty":qty,"rank":2,"tax":10,"cost":6});
    assert_eq!(live.value("store::book").unwrap()["main"], row(11));
    assert_eq!(live.value("store::book").unwrap()["spare"]["some"], row(40));

    // 默认值和其中的匿名函数以后都能单独修订，最初的写法仍可查询。
    let member = next.inspect("store::Row.cost").unwrap();
    let closure = member["anonymous"][0].as_str().unwrap().to_owned();
    let revised = next
        .edit(&json!([{"revise":closure,"body":"{ later(x) * 5 }"}]))
        .unwrap();
    let revised = reopened(&revised);
    retained(&next, &revised, &[]);
    assert_eq!(call(&revised, "store::fresh", &[])["cost"], 10);
    let first = &revised.inspect("store::Row.cost").unwrap()["introducedBody"];
    assert_eq!(first, &member["editableBody"]);
    // 已有的值不随默认值变化。
    adopt(&mut live, &next, &revised, Migration::default()).unwrap();
    assert_eq!(live.value("store::book").unwrap()["main"], row(11));
    // 撤下带有修订过的匿名函数的字段，也撤下它的记录。
    let text = revised.project_files().unwrap();
    let start = text[0].text.find(", cost:").unwrap();
    let end = text[0].text.find("f(1) }) }").unwrap() + "f(1) })".len();
    let mut dropped = text.clone();
    dropped[0].text.replace_range(start..end, "");
    let last = apply(&revised, &dropped);
    assert_eq!(call(&last, "store::fresh", &[])["tax"], 10);
    assert!(last.inspect(&closure).is_err());
}

#[test]
fn fields_and_functions_can_be_added_in_turns_and_stay_editable() {
    let mut files = store();
    files.push(file(
        "fee",
        "module fee : sim\npatch ranked on store.Row.rank { map(v) { v + 100 } }\n",
    ));
    let first = project(&files);
    let mut live = first.instantiate().unwrap();
    live.call("store::seed").unwrap();
    assert_eq!(live.value("store::book").unwrap()["main"]["rank"], 102);

    let files = edited(&files, 0, "rank:i32=2 }", "rank:i32=2, tax:i32=3 }");
    let second = apply(&first, &files);
    retained(&first, &second, &[]);
    let files = edited(
        &files,
        0,
        "fn later",
        "fn Row.sum(self:Row)->i32 { self.qty + self.tax }\nfn later",
    );
    let third = apply(&second, &files);
    retained(&second, &third, &[]);
    // 同一次保存里加字段、加函数、改旧函数体和旧默认值，并把新字段写在最前面。
    let files = edited(
        &files,
        0,
        "struct Row { qty",
        "struct Row { base:i32=9, qty",
    );
    let files = edited(&files, 0, "rank:i32=2", "rank:i32=4");
    let files = edited(
        &files,
        0,
        "fn later",
        "fn sums()->i32 { book.main.sum() + book.main.base }\nfn later",
    );
    let files = edited(&files, 0, "n + 1", "n + 2");
    let fourth = apply(&third, &files);
    retained(&third, &fourth, &[]);
    assert_eq!(
        origin(&second, "store::Row.tax"),
        origin(&fourth, "store::Row.tax")
    );

    for (base, next) in [(&first, &second), (&second, &third), (&third, &fourth)] {
        adopt(&mut live, base, next, Migration::default()).unwrap();
    }
    assert_eq!(
        live.value("store::book").unwrap()["main"],
        json!({"base":9,"qty":11,"rank":102,"tax":3})
    );
    assert_eq!(live.invoke("store::sums", &[]).unwrap(), 11 + 3 + 9);
    assert_eq!(
        live.invoke("store::fresh", &[]).unwrap(),
        json!({"base":9,"qty":6,"rank":104,"tax":3})
    );
    // 结构化编辑按成员地址修订后来加入的字段，再写回原文。
    let fifth = fourth
        .edit(&json!([
            {"revise":"store::Row.tax","body":"{ later(5) }"},
            {"patch":"fee::taxed","target":"store::Row.tax","op":"add","value":50}
        ]))
        .unwrap();
    let fifth = reopened(&fifth);
    retained(&fourth, &fifth, &[]);
    assert!(
        fifth.project_files().unwrap()[0]
            .text
            .contains("tax:i32={ later(5) }")
            || fifth.project_files().unwrap()[0]
                .text
                .contains("tax:i32=later(5)")
    );
    assert_eq!(call(&fifth, "store::fresh", &[])["tax"], 57);
    let target = fifth.inspect("fee::taxed").unwrap()["editableTarget"].clone();
    assert_eq!(target["owner"], "store::Row.tax");
    // 选中新字段的补丁在它前面再插入字段后仍指同一处。
    let files = fifth.project_files().unwrap();
    let files = edited(&files, 0, "base:i32=9, ", "base:i32=9, unit:Text=\"kg\", ");
    let sixth = apply(&fifth, &files);
    retained(&fifth, &sixth, &[]);
    assert_eq!(
        sixth.inspect("fee::taxed").unwrap()["editableTarget"],
        target
    );
    assert_eq!(
        call(&sixth, "store::fresh", &[]),
        json!({"base":9,"unit":"kg","qty":6,"rank":104,"tax":57})
    );
}

#[test]
fn a_new_field_does_not_disturb_patches_registrations_or_extensions() {
    let host = "module store : sim
struct Item { stock:i32 }
registry Items:Item
form item for Items { count:stock }
item first count 7
define Items.second = Item { stock:pick(3) }
extend Item { local:i32=1 }
enum Grade { Low, High(i32) }
extend Grade { Top(x:i32) else Grade.High(x+1) }
var kept:i32 = 5
fn pick(n:i32)->i32 { n }
fn read()->i32 { Items[Items.first].stock * 10 + Items[Items.second].stock + kept }
";
    let layer = "module layer : sim
use store.*
extend Item { margin:i32=2 }
patch wide on store.Item.margin { map(v) { v * 10 } }
fn margins()->i32 { Items[Items.first].margin + Items[Items.second].margin }
";
    let files = vec![file("store", host), file("layer", layer)];
    let first = project(&files);
    // 按语法节点号选中登记展开后才有的节点，文件变长后仍须命中。
    let entry = first.inspect("store::Items").unwrap()["registrations"][1]["valueOwner"].clone();
    let root = first.inspect(entry.as_str().unwrap()).unwrap()["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| {
            let references = site["references"].as_array().unwrap();
            references.iter().any(|name| name == "store::pick")
        })
        .unwrap()["key"]
        .clone();
    let base = first
        .edit(&json!([{"patch":"tax::stock","target":entry,"key":root,"op":"add","value":40}]))
        .unwrap();
    let base = reopened(&base);
    assert_eq!(call(&base, "store::read", &[]), 70 + 43 + 5);
    assert_eq!(call(&base, "layer::margins", &[]), 40);
    let files = base.project_files().unwrap();
    for (at, from, to, name) in [
        (
            0,
            "stock:i32 }",
            "stock:i32, color:Text=\"red\" }",
            "store::Item.color",
        ),
        (
            0,
            "{ local:i32=1 }",
            "{ front:i32=6, local:i32=1 }",
            "store::Item.front",
        ),
        (
            1,
            "{ margin:i32=2 }",
            "{ margin:i32=2, tail:[i32]=[] }",
            "store::Item.tail",
        ),
    ] {
        // 节点号随原文移动，写回后仍指同一处。
        let next = reopened(&derive(&base, &edited(&files, at, from, to)).unwrap());
        retained(&base, &next, &[]);
        assert!(origin(&next, name)["addition"].is_string());
        assert_eq!(call(&next, "store::read", &[]), 70 + 43 + 5);
        assert_eq!(call(&next, "layer::margins", &[]), 40);
        let mut live = base.instantiate().unwrap();
        adopt(&mut live, &base, &next, Migration::default()).unwrap();
        assert_eq!(live.invoke("layer::margins", &[]).unwrap(), 40);
    }
}

#[test]
fn a_withdrawn_or_renamed_field_needs_an_explicit_destination() {
    let base = project(&store());
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    let before = live.value("store::book").unwrap();
    // 撤下字段。类型和其余字段的来源不变，旧值没有去处时不能采用。
    let removed = edited(&store(), 0, ", rank:i32=2 }", " }");
    let removed = apply(&base, &edited(&removed, 0, ", rank:21", ""));
    retained(&base, &removed, &["store::Row.rank"]);
    let why = blocked(adopt(&mut live, &base, &removed, Migration::default()));
    assert!(
        why.contains("rank") && why.contains("discardField"),
        "{why}"
    );
    assert_eq!(live.value("store::book").unwrap(), before);
    assert_eq!(live.generation(), 0);
    let discard = Migration::default().discard_field("store::Row", "rank");
    let mut branch = base.instantiate().unwrap();
    branch.call("store::seed").unwrap();
    adopt(&mut branch, &base, &removed, discard).unwrap();
    assert_eq!(
        branch.value("store::book").unwrap()["main"],
        json!({"qty":11})
    );
    assert_eq!(branch.value("store::other").unwrap(), 1);

    // 改名是撤下一个、加入一个。不写明时列出可选的新字段，不替作者认定。
    let renamed = store()[0].text.replace("rank", "level");
    let renamed = apply(&base, &[file("store", &renamed)]);
    retained(&base, &renamed, &["store::Row.rank"]);
    let why = blocked(adopt(&mut live, &base, &renamed, Migration::default()));
    assert!(
        why.contains("relocateField") && why.contains("level"),
        "{why}"
    );
    assert_eq!(live.value("store::book").unwrap(), before);
    let mapping = Migration::default().relocate_field("store::Row", "rank", "level");
    adopt(&mut live, &base, &renamed, mapping).unwrap();
    assert_eq!(
        live.value("store::book").unwrap()["list"][0],
        json!({"qty":20,"level":21})
    );
    // 后来以原名重新加入的字段不是原来那个。回到旧版也要先说明新字段的去处。
    let again = store()[0]
        .text
        .replace("rank:i32=2 }", "level:i32=2, rank:i32=7 }");
    let again = apply(
        &renamed,
        &[file("store", &again.replace("rank:21", "level:21"))],
    );
    retained(&renamed, &again, &[]);
    assert_ne!(
        origin(&base, "store::Row.rank"),
        origin(&again, "store::Row.rank")
    );
    let mut old = base.instantiate().unwrap();
    old.call("store::seed").unwrap();
    let why = match old.prepare_release(&again, Migration::default()) {
        Err(Error::Blocked(why)) => why.join("\n"),
        other => panic!("{:?}", other.map(|plan| plan.blockers().to_vec())),
    };
    assert!(
        why.contains("store::Row.rank") && why.contains("同名异源"),
        "{why}"
    );
}

#[test]
fn a_rename_written_in_the_source_carries_the_old_value() {
    let base = project(&store());
    for path in ["rank", "Row.rank", "store.Row.rank"] {
        let text = store()[0]
            .text
            .replace("rank:21", "level:21")
            .replace("rank:i32=2", &format!("level was {path}:i32=2"));
        let next = apply(&base, &[file("store", &text)]);
        let mut live = base.instantiate().unwrap();
        live.call("store::seed").unwrap();
        let handle = [field("list"), Projection::Index(0), field("rank")];
        let handle = live.handle("store::book", &handle).unwrap();
        adopt(&mut live, &base, &next, Migration::default()).unwrap();
        assert_eq!(live.resolve(&handle).unwrap(), 21);
        assert_eq!(
            live.value("store::book").unwrap()["main"],
            json!({"qty":11,"level":2})
        );
        // 说明留在源码里，不影响以后的采用。
        let later = apply(&next, &[file("store", &text.replace("n + 1", "n + 3"))]);
        adopt(&mut live, &next, &later, Migration::default()).unwrap();
        // 调用者的处置优先于源码中的说明。
        let mut other = base.instantiate().unwrap();
        other.call("store::seed").unwrap();
        let discard = Migration::default().discard_field("store::Row", "rank");
        adopt(&mut other, &base, &next, discard).unwrap();
        assert_eq!(other.value("store::book").unwrap()["list"][0]["level"], 2);
    }
    // 写明的旧名必须是这次撤下的字段，也不能同时改成两个。
    for written in [
        "rank:i32=2, level was rank:i32=2",
        "level was size:i32=2",
        "level was rank:i32=2, grade was rank:i32=2",
    ] {
        let text = store()[0].text.replace("rank:21", "qty:21");
        let text = text
            .replace("qty:20, qty:21", "qty:20")
            .replace("rank:i32=2", written);
        let error = derive(&base, &[file("store", &text)])
            .map(drop)
            .unwrap_err();
        assert!(error.contains("rank") || error.contains("size"), "{error}");
        assert!(error.contains("旧名") || error.contains("was"), "{error}");
    }
    // 旧名后来属于另一个字段时，跨过中间版本直接采用不能把最初的值交给它的后继。
    let plain = store()[0].text.replace(", rank:21", "");
    let gone = plain.replace(", rank:i32=2", "");
    let anew = plain.replace("rank:i32=2", "rank:i32=7");
    let last = plain.replace("rank:i32=2", "level was rank:i32=7");
    let versions = [&gone, &anew, &last]
        .iter()
        .fold(vec![base.clone()], |mut all, text| {
            let next = apply(all.last().unwrap(), &[file("store", text)]);
            all.push(next);
            all
        });
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    let plan = live
        .prepare_release(&versions[3], Migration::default())
        .unwrap();
    let why = blocked(live.adopt(&plan));
    assert!(why.contains("rank") && why.contains("明确处置"), "{why}");
    let mut live = versions[2].instantiate().unwrap();
    live.call("store::seed").unwrap();
    adopt(&mut live, &versions[2], &versions[3], Migration::default()).unwrap();
    assert_eq!(live.value("store::book").unwrap()["main"]["level"], 7);
    // 换了类型的改名不自动沿用。
    let text = store()[0]
        .text
        .replace("rank:21", "level:21")
        .replace("rank:i32=2", "level was rank:i64=2");
    let next = apply(&base, &[file("store", &text)]);
    let mut live = base.instantiate().unwrap();
    let why = blocked(adopt(&mut live, &base, &next, Migration::default()));
    assert!(why.contains("rank") && why.contains("明确处置"), "{why}");
}

#[test]
fn a_required_field_or_a_changed_type_cannot_take_an_invented_value() {
    let base = project(&store());
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    let before = live.value("store::book").unwrap();
    // 新的必填字段没有默认值可填。
    let text = store()[0]
        .text
        .replace("Row { qty:i32, ", "Row { id:i32, qty:i32, ")
        .replace("Row{qty:", "Row{id:0, qty:")
        .replace("Row { qty:2", "Row { id:0, qty:2")
        .replace("Row { qty:3", "Row { id:0, qty:3")
        .replace("Row { qty:4", "Row { id:0, qty:4")
        .replace("Row { qty:5", "Row { id:0, qty:5")
        .replace("Row { qty:6", "Row { id:0, qty:6");
    let required = apply(&base, &[file("store", &text)]);
    retained(&base, &required, &[]);
    let why = blocked(adopt(&mut live, &base, &required, Migration::default()));
    assert!(why.contains("缺少纯默认值") && why.contains(".id"), "{why}");
    // 换类型仍按重新引入处理，报告写明是哪个字段。
    let text = store()[0].text.replace("rank:i32=2", "rank:i64=2");
    let changed = apply(&base, &[file("store", &text)]);
    assert_ne!(origin(&base, "store::Row"), origin(&changed, "store::Row"));
    let why = blocked(adopt(&mut live, &base, &changed, Migration::default()));
    for part in ["同名异源", "store::Row", "rank 由 i32 改为 i64", "convert"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    assert_eq!(live.value("store::book").unwrap(), before);
    assert_eq!(live.generation(), 0);
}

#[test]
fn reordering_fields_keeps_values_but_not_the_order_of_live_keys() {
    let source = "module store : sim
struct Key { a:i32, b:i32 }
struct Row { key:Key, n:i32=1 }
var row:Row = Row { key:Key{a:1,b:2} }
var seen:OrderedMap<Key,i32> = OrderedMap()
fn mark() { row.n += 1; seen[row.key] = row.n }
fn swap(k:Key)->Key { Key { a:k.b, b:k.a } }
";
    let base = project(&[file("store", source)]);
    let next = apply(
        &base,
        &[file(
            "store",
            &source.replace("key:Key, n:i32=1", "n:i32=1, key:Key"),
        )],
    );
    retained(&base, &next, &[]);
    let mut live = base.instantiate().unwrap();
    live.call("store::mark").unwrap();
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    assert_eq!(
        live.value("store::row").unwrap(),
        json!({"key":{"a":1,"b":2},"n":2})
    );
    // 换回原来的次序，字段表也回到最初的样子。
    let back = apply(&next, &[file("store", source)]);
    retained(&base, &back, &[]);
    let archive: Value = serde_json::from_str(&back.encode().unwrap()).unwrap();
    assert!(archive["introductions"]["store"].get("fields").is_none());
    // 表键的次序由字段次序决定，改动须明确重建。
    for changed in ["{ b:i32, a:i32 }", "{ a:i32, b:i32, c:i32=0 }"] {
        let next = apply(
            &base,
            &[file("store", &source.replace("{ a:i32, b:i32 }", changed))],
        );
        retained(&base, &next, &[]);
        let mut live = base.instantiate().unwrap();
        live.call("store::mark").unwrap();
        let why = blocked(adopt(&mut live, &base, &next, Migration::default()));
        assert!(
            why.contains("store::seen") && why.contains("键布局"),
            "{why}"
        );
        let reset = Migration::default().initialize("store::seen");
        adopt(&mut live, &base, &next, reset).unwrap();
        assert_eq!(live.value("store::row").unwrap()["n"], 2);
    }
}

#[test]
fn fields_added_on_two_branches_are_not_interchangeable() {
    let base = project(&store());
    let one = apply(
        &base,
        &edited(&store(), 0, "rank:i32=2 }", "rank:i32=2, tax:i32=3 }"),
    );
    let two = edited(&store(), 0, "rank:i32=2 }", "rank:i32=2, tax:i32=5 }");
    let two = apply(&base, &two);
    let two = apply(&two, &one.project_files().unwrap());
    assert_eq!(one.project_files().unwrap(), two.project_files().unwrap());
    assert_ne!(
        origin(&one, "store::Row.tax"),
        origin(&two, "store::Row.tax")
    );
    assert_eq!(origin(&one, "store::Row"), origin(&two, "store::Row"));
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    adopt(&mut live, &base, &one, Migration::default()).unwrap();
    let result = live.prepare_release(&two, Migration::default());
    let Err(Error::Blocked(why)) = result else {
        panic!("另一条分支的字段不能接手旧值");
    };
    assert!(why[0].contains("store::Row.tax 同名异源"), "{why:?}");
    // 新引入的模块记下它用到的是哪一次加入的字段。
    let consumer = file(
        "tax",
        "module tax : sim\nfn read(r:store.Row)->i32 { r.tax }\n",
    );
    let ids = [&one, &two].map(|release| {
        let mut files = release.project_files().unwrap();
        files.push(consumer.clone());
        origin(&apply(release, &files), "tax::read")
    });
    assert_ne!(ids[0], ids[1]);
    // 合并时，对这个字段的修改和新引用都要确认，其他修改互不影响。
    let files = one.project_files().unwrap();
    for (from, to, mentions) in [
        ("tax:i32=3", "tax:i32=4", "store::Row.tax"),
        ("n + 1", "n + book.main.tax", "store::later"),
    ] {
        let draft = edited(&files, 0, from, to);
        let error = two.merge_project(&one, &draft).unwrap_err();
        assert!(
            error.contains("合并冲突") && error.contains(mentions),
            "{error}"
        );
    }
    let draft = edited(&files, 0, "n + 1", "n + 2");
    assert_eq!(two.merge_project(&one, &draft).unwrap(), draft);
}

#[test]
fn a_merge_keeps_fields_and_body_edits_from_both_sides() {
    let base = project(&store());
    let mine = edited(
        &store(),
        0,
        "struct Row { qty",
        "struct Row { base:i32=9, qty",
    );
    let edits = [
        ("rank:i32=2 }", "rank:i32=2, tax:i32=3 }"),
        ("n + 1", "n + 2"),
        ("Row { qty:6 }", "Row { qty:7 }"),
        ("rank:i32=2", "rank:i32=5"),
    ];
    for (from, to) in edits {
        let theirs = edited(&store(), 0, from, to);
        let expected = edited(&mine, 0, from, to);
        for (current, draft) in [(&mine, &theirs), (&theirs, &mine)] {
            let current = apply(&base, current);
            let merged = current.merge_project(&base, draft).unwrap();
            assert_eq!(merged, expected, "{from}");
            let next = apply(&current, &merged);
            retained(&current, &next, &[]);
            let mut live = base.instantiate().unwrap();
            live.call("store::seed").unwrap();
            adopt(&mut live, &base, &current, Migration::default()).unwrap();
            adopt(&mut live, &current, &next, Migration::default()).unwrap();
            let main = &live.value("store::book").unwrap()["main"];
            assert_eq!(
                (&main["qty"], &main["base"], &main["rank"]),
                (&json!(11), &json!(9), &json!(2))
            );
        }
    }
    // 同一处插入不同字段、各自加入同名字段都要作者决定。
    for theirs in [
        "struct Row { base:i32=8, qty",
        "struct Row { unit:i32=1, qty",
    ] {
        let theirs = edited(&store(), 0, "struct Row { qty", theirs);
        let current = apply(&base, &theirs);
        assert!(
            current
                .merge_project(&base, &mine)
                .unwrap_err()
                .contains("冲突")
        );
    }
    let tail = edited(&store(), 0, "rank:i32=2 }", "rank:i32=2, base:i32=1 }");
    let error = apply(&base, &tail).merge_project(&base, &mine).unwrap_err();
    assert!(error.contains("冲突"), "{error}");
}

#[test]
fn a_merge_does_not_drop_a_field_the_other_side_still_uses() {
    let base = project(&store());
    let removed = edited(&store(), 0, ", rank:i32=2 }", " }");
    let removed = edited(&removed, 0, ", rank:21", "");
    let current = apply(&base, &removed);
    for (from, to) in [
        ("n + 1", "n + book.main.rank"),
        ("rank:i32=2", "rank:i32=5"),
    ] {
        let draft = edited(&store(), 0, from, to);
        for (left, right) in [(&removed, &draft), (&draft, &removed)] {
            let error = apply(&base, left).merge_project(&base, right).unwrap_err();
            assert!(error.contains("冲突"), "{error}");
        }
    }
    // 与撤下的字段无关的修改和省略该字段的构造可以合并。
    for (from, to) in [("n + 1", "n + 2"), ("Row { qty:6 }", "Row { qty:7 }")] {
        let draft = edited(&store(), 0, from, to);
        let merged = current.merge_project(&base, &draft).unwrap();
        assert_eq!(merged, edited(&removed, 0, from, to));
        retained(&current, &apply(&current, &merged), &[]);
    }
}

#[test]
fn one_draft_cannot_hand_a_field_name_to_another_declaration() {
    let host = "module store : sim
struct Row { qty:i32=1, n:i32=2 }
var row:Row = default
fn read()->i32 { row.qty }
";
    let extra = "module extra : sim\nuse store.Row\nextend Row { margin:i32=5 }\n";
    let files = [file("store", host), file("extra", extra)];
    let base = project(&files);
    let moved = [
        file("store", &host.replace("qty:i32=1, ", "")),
        file(
            "extra",
            &extra.replace("margin:i32=5", "margin:i32=5, qty:i32=8"),
        ),
    ];
    let error = derive(&base, &moved).map(drop).unwrap_err();
    assert!(
        error.contains("store::Row.qty") && error.contains("extra") && error.contains("来源不同"),
        "{error}"
    );
    // 重名仍由编译器拒绝，不产生新版本。
    let doubled = edited(&files, 0, "n:i32=2", "n:i32=2, margin:i32=0");
    assert!(derive(&base, &doubled).is_err());
}

#[test]
fn a_field_moved_between_declarations_of_one_type_is_not_kept() {
    let host = "module store : sim
struct Row { n:i32=1 }
struct Tag { m:i32=2 }
extend Row { a:i32=3 }
extend Row { b:i32=4 }
var row:Row = default
fn read()->i32 { row.a * 10 + row.b }
";
    let base = project(&[file("store", host)]);
    for text in [
        host.replace(
            "extend Row { a:i32=3 }\nextend Row { b:i32=4 }",
            "extend Row { b:i32=4 }\nextend Row { a:i32=3 }",
        ),
        host.replace("{ n:i32=1 }", "{ n:i32=1, a:i32=3 }")
            .replace("{ a:i32=3 }\n", "{ c:i32=3 }\n"),
    ] {
        let next = apply(&base, &[file("store", &text)]);
        assert_eq!(call(&next, "store::read", &[]), 34);
        assert_ne!(origin(&base, "store::Row"), origin(&next, "store::Row"));
        let mut live = base.instantiate().unwrap();
        let why = blocked(adopt(&mut live, &base, &next, Migration::default()));
        assert!(why.contains("同名异源"), "{why}");
    }
    // 不同类型之间没有歧义，各自是撤下和新增。
    let text = host
        .replace("m:i32=2", "k:i32=2")
        .replace("n:i32=1", "n:i32=1, m:i32=7");
    let next = apply(&base, &[file("store", &text)]);
    retained(&base, &next, &["store::Tag.m"]);
    let mut live = base.instantiate().unwrap();
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    assert_eq!(live.value("store::row").unwrap()["m"], 7);
}

#[test]
fn withdrawing_a_selected_field_or_renaming_an_unused_type_is_reported_only_when_needed() {
    let host = "module store : sim
struct Row { n:i32=1, tip:i32=2 }
struct Idle { old:i32=0 }
var row:Row = default
fn read()->i32 { row.n }
";
    let layer = "module layer : sim\npatch more on store.Row.tip { map(v) { v + 1 } }\n";
    let files = [file("store", host), file("layer", layer)];
    let base = project(&files);
    // 补丁选中的默认值不能随字段悄悄消失。
    let dropped = edited(&files, 0, ", tip:i32=2", "");
    let error = derive(&base, &dropped).map(drop).unwrap_err();
    assert!(error.contains("tip"), "{error}");
    let both = [dropped[0].clone(), file("layer", "module layer : sim\n")];
    let next = derive(&base, &both).unwrap();
    assert_eq!(origin(&next, "store::Row"), origin(&base, "store::Row"));
    // 没有实例用到的类型写了改名也能照常采用。
    let next = apply(&base, &edited(&files, 0, "old:i32=0", "now was old:i32=0"));
    retained(&base, &next, &["store::Idle.old"]);
    let mut live = base.instantiate().unwrap();
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    assert_eq!(live.value("store::row").unwrap(), json!({"n":1,"tip":3}));
}

#[test]
fn a_renamed_field_still_checks_the_types_nested_in_it() {
    let host = "module store : sim
struct Inner { n:i32=1 }
struct Outer { left:Inner }
var box:Outer = Outer { left:Inner{} }
fn seed() { box.left.n = 5 }
";
    let base = project(&[file("store", host)]);
    let one = host.replace("n:i32=1 }", "n:i32=1, tax:i32=3 }");
    let one = apply(&base, &[file("store", &one)]);
    let two = host
        .replace("n:i32=1 }", "n:i32=1, tax:i32=9 }")
        .replace("{ left:Inner }", "{ right was left:Inner }")
        .replace("{ left:Inner{} }", "{ right:Inner{} }")
        .replace("box.left", "box.right");
    let two = apply(&base, &[file("store", &two)]);
    let live = one.instantiate().unwrap();
    let explicit = Migration::default().relocate_field("store::Outer", "left", "right");
    for migration in [Migration::default(), explicit] {
        let why = match live.prepare_release(&two, migration) {
            Err(Error::Blocked(why)) => why.join("\n"),
            other => panic!("{:?}", other.map(|plan| plan.blockers().to_vec())),
        };
        assert!(
            why.contains("store::Inner.tax") && why.contains("同名异源"),
            "{why}"
        );
    }
    // 共同基础上的实例没有这个字段，改名和新增都正常采用。
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    adopt(&mut live, &base, &two, Migration::default()).unwrap();
    assert_eq!(
        live.value("store::box").unwrap(),
        json!({"right":{"n":5,"tax":9}})
    );
}

#[test]
fn a_value_moved_to_another_type_still_checks_its_nested_fields() {
    let host = "module store : sim
struct Inner { n:i32=1 }
struct A { k:i32=0, v:Inner }
struct B { k:i32=0, v:Inner }
struct Outer { left:A }
var box:Outer = Outer { left:A{ k:4, v:Inner{n:6} } }
";
    let base = project(&[file("store", host)]);
    let branch = |tax: &str| host.replace("n:i32=1 }", &format!("n:i32=1, tax:i32={tax} }}"));
    let one = apply(&base, &[file("store", &branch("3"))]);
    // 旧类型仍在，它的字段撤下与否都不影响旧值迁到 B 时的核对。
    for kept in ["struct A { k:i32=0 }\n", "struct A { k:i32=0, v:Inner }\n"] {
        let two = branch("9")
            .replace("struct A { k:i32=0, v:Inner }\n", kept)
            .replace("{ left:A }", "{ right:B }")
            .replace("left:A{", "right:B{");
        let two = apply(&base, &[file("store", &two)]);
        let live = one.instantiate().unwrap();
        let mapping = Migration::default()
            .relocate_field("store::Outer", "left", "right")
            .relocate("store::A", "store::B");
        let why = match live.prepare_release(&two, mapping.clone()) {
            Err(Error::Blocked(why)) => why.join("\n"),
            other => panic!("{:?}", other.map(|plan| plan.blockers().to_vec())),
        };
        assert!(
            why.contains("store::Inner.tax") && why.contains("同名异源"),
            "{why}"
        );
        // 来源相同时照常迁移。
        let mut live = base.instantiate().unwrap();
        let plan = live.prepare_release(&two, mapping).unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(
            live.value("store::box").unwrap(),
            json!({"right":{"k":4,"v":{"n":6,"tax":9}}})
        );
    }
    // 丢弃的字段不进入 B，但新版的 A 仍有它，来源检查不能断定别处没有沿用，因此先拒绝。
    // 对根写明 relocate 后只迁移实际保留的部分。
    let two = branch("9")
        .replace("struct B { k:i32=0, v:Inner }", "struct B { k:i32=0 }")
        .replace("{ left:A }", "{ right:B }")
        .replace("left:A{ k:4, v:Inner{n:6} }", "right:B{ k:4 }");
    let two = apply(&base, &[file("store", &two)]);
    let mapping = Migration::default()
        .relocate_field("store::Outer", "left", "right")
        .relocate("store::A", "store::B")
        .discard_field("store::A", "v");
    let mut live = one.instantiate().unwrap();
    assert!(matches!(
        live.prepare_release(&two, mapping.clone()),
        Err(Error::Blocked(why)) if why[0].contains("store::Inner.tax")
    ));
    let confirmed = mapping.relocate("store::box", "store::box");
    let plan = live.prepare_release(&two, confirmed).unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.value("store::box").unwrap(), json!({"right":{"k":4}}));
}

#[test]
fn withdrawing_the_last_added_field_still_checks_who_provides_its_name() {
    let host = "module store : sim
struct Row { n:i32=1 }
fn read(r:Row)->i32 { r.n }
";
    let base = project(&[file("store", host)]);
    let added = host
        .replace("n:i32=1 }", "n:i32=1, tax:i32=3 }")
        .replace("r.n", "r.tax");
    let added = apply(&base, &[file("store", &added)]);
    let moved = [
        file("store", &host.replace("r.n", "r.tax")),
        file(
            "extra",
            "module extra : sim\nextend store.Row { tax:i32=9 }\n",
        ),
    ];
    let error = derive(&added, &moved).map(drop).unwrap_err();
    assert!(
        error.contains("store::Row.tax") && error.contains("来源不同"),
        "{error}"
    );
}

#[test]
fn a_patch_on_an_added_field_keeps_its_identity_after_retargeting() {
    let mut files = store();
    files.push(file(
        "fee",
        "module fee : sim\npatch raise on store.later { map(v) { v } }\n",
    ));
    let base = project(&files);
    let added = apply(
        &base,
        &edited(&files, 0, "rank:i32=2 }", "rank:i32=2, tax:i32=later(3) }"),
    );
    let patched = added
        .edit(&json!([{"patch":"fee::taxed","target":"store::Row.tax","op":"add","value":50}]))
        .unwrap();
    let patched = reopened(&patched);
    let moved = patched
        .edit(&json!([{"retarget":"fee::taxed","target":"store::Row.rank","key":"$entry"}]))
        .unwrap();
    let moved = reopened(&moved);
    assert_eq!(origin(&patched, "fee::taxed"), origin(&moved, "fee::taxed"));
    let row = call(&moved, "store::fresh", &[]);
    assert_eq!((&row["rank"], &row["tax"]), (&json!(52), &json!(4)));
}

#[test]
fn a_module_introduced_later_records_the_added_fields_it_reads() {
    let base = project(&store());
    let added = edited(&store(), 0, "rank:i32=2 }", "rank:i32=2, tax:i32=3 }");
    let one = apply(&base, &added);
    let mut files = added.clone();
    files.push(file(
        "tax",
        "module tax : sim\nfn read(r:store.Row)->i32 { r.tax }\n",
    ));
    files.push(file(
        "plain",
        "module plain : sim\nfn read(r:store.Row)->i32 { r.qty }\n",
    ));
    let next = apply(&one, &files);
    let archive: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    let uses = &archive["introductions"]["tax"]["group"][0]["additions"];
    let names = uses.as_object().unwrap().keys().collect::<Vec<_>>();
    assert_eq!(names, ["store::store.Row.#member.tax"]);
    let batch = &archive["introductions"]["store"]["fields"][0]["items"][2]["added"]["batch"];
    assert_eq!(&uses["store::store.Row.#member.tax"], batch);
    assert!(archive["introductions"].get("plain").is_none());
    // 只写了声明、没有应用的表单也算用到。
    let text = STORE.replace("var book", "registry Rows:Row\nvar book");
    let base = project(&[file("store", &text)]);
    let one = apply(
        &base,
        &edited(
            &[file("store", &text)],
            0,
            "rank:i32=2 }",
            "rank:i32=2, tax:i32=3 }",
        ),
    );
    let mut files = one.project_files().unwrap();
    files.push(file(
        "ui",
        "module ui : sim\nuse store.{Rows}\nform item for Rows { rate:tax }\n",
    ));
    let next = apply(&one, &files);
    let archive: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    let uses = &archive["introductions"]["ui"]["group"][0]["additions"];
    assert!(uses["store::store.Row.#member.tax"].is_string(), "{uses}");
}

#[test]
fn a_merge_reads_names_as_the_draft_means_them() {
    let base = project(&store());
    // 上游撤下字段，草稿只加了同名方法。草稿没有动过那个字段。
    let removed = edited(&store(), 0, ", rank:i32=2 }", " }");
    let removed = edited(&removed, 0, ", rank:21", "");
    let method = "fn Row.rank(self:Row)->i32 { self.qty }\nfn later";
    let draft = edited(&store(), 0, "fn later", method);
    let current = apply(&base, &removed);
    let merged = current.merge_project(&base, &draft).unwrap();
    assert_eq!(merged, edited(&removed, 0, "fn later", method));
    let next = apply(&current, &merged);
    assert_eq!(call(&next, "store::Row.rank", &[json!({"qty":4})]), 4);
    // 只声明表单也算引用字段。
    let host = "module store : sim\nstruct Row { n:i32=1 }\nregistry Rows:Row\n";
    let base = project(&[file("store", host)]);
    let one = host.replace("n:i32=1 }", "n:i32=1, tax:i32=3 }");
    let one = apply(&base, &[file("store", &one)]);
    let two = host.replace("n:i32=1 }", "n:i32=1, tax:i32=5 }");
    let two = apply(&base, &[file("store", &two)]);
    let two = apply(&two, &one.project_files().unwrap());
    for (field, allowed) in [("tax", false), ("n", true)] {
        let mut draft = one.project_files().unwrap();
        let form =
            format!("module ui : sim\nuse store.{{Rows}}\nform item for Rows {{ rate:{field} }}\n");
        draft.push(file("ui", &form));
        let merged = two.merge_project(&one, &draft);
        assert_eq!(merged.is_ok(), allowed, "{field}: {merged:?}");
        if let Err(error) = merged {
            assert!(
                error.contains("store::Row.tax") && error.contains("ui.fox"),
                "{error}"
            );
        }
    }
    // 两侧都有的表单没有改动，新增同名方法只改变字段的写法。
    let form = "module ui : sim\nuse store.{Rows}\nform item for Rows { rate:tax }\n";
    let [one, two] = [one, two].map(|release| {
        let mut files = release.project_files().unwrap();
        files.push(file("ui", form));
        apply(&release, &files)
    });
    let mut draft = one.project_files().unwrap();
    draft[0].text += "fn Row.tax(self:Row)->i32 { self.n }\n";
    assert_eq!(two.merge_project(&one, &draft).unwrap(), draft);
}

#[test]
fn extensions_of_two_types_with_one_short_name_stay_separate() {
    let layer = "module layer : sim
extend a.Row { x:i32=1, m:i32=0 }
extend b.Row { y:i32=2 }
var kept:i32 = 3
";
    let source = |name: &str, text: &str, is_mod: bool| SourceFile {
        path: format!("{name}.fox"),
        text: text.into(),
        is_mod,
    };
    let files = |layer: &str| {
        vec![
            source(
                "a",
                "module a : sim\nstruct Row { n:i32=0 }\nvar row:Row = default\n",
                false,
            ),
            source(
                "b",
                "module b : sim\nstruct Row { n:i32=0 }\nvar row:Row = default\n",
                false,
            ),
            source("layer", layer, true),
        ]
    };
    let imported = layer
        .replace("module layer : sim\n", "module layer : sim\nuse a.Row\n")
        .replace("extend a.Row", "extend Row");
    for layer in [layer, &imported] {
        let base = project(&files(layer));
        let text = layer
            .replace("x:i32=1, ", "")
            .replace("y:i32=2", "y:i32=2, x:i32=6");
        let next = apply(&base, &files(&text));
        retained(&base, &next, &["a::Row.x"]);
        let mut live = base.instantiate().unwrap();
        let discard = Migration::default().discard_field("a::Row", "x");
        adopt(&mut live, &base, &next, discard).unwrap();
        assert_eq!(live.value("b::row").unwrap(), json!({"n":0,"y":2,"x":6}));
    }
}

#[test]
fn a_damaged_field_record_is_rejected() {
    let base = project(&store());
    let next = apply(
        &base,
        &edited(&store(), 0, "rank:i32=2 }", "rank:i32=2, tax:i32=3 }"),
    );
    let archive: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    for decl in [1, 5, u64::MAX] {
        let mut damaged = archive.clone();
        damaged["introductions"]["store"]["fields"][0]["decl"] = json!(decl);
        assert!(Release::decode(&damaged.to_string()).is_err());
    }
    let pointer = "/introductions/store/fields/0/items";
    assert_eq!(
        archive.pointer(pointer).unwrap().as_array().unwrap().len(),
        3
    );
    for change in [
        |items: &mut Vec<Value>| items.swap(0, 1),
        |items: &mut Vec<Value>| items[0] = json!({"original":7}),
        |items: &mut Vec<Value>| items[1] = json!({"original":0}),
        |items: &mut Vec<Value>| items[2]["added"]["batch"] = json!("x"),
        |items: &mut Vec<Value>| items[2]["added"]["field"]["name"] = json!("other"),
        |items: &mut Vec<Value>| drop(items.pop()),
    ] {
        let mut damaged = archive.clone();
        change(
            damaged
                .pointer_mut(pointer)
                .unwrap()
                .as_array_mut()
                .unwrap(),
        );
        assert!(Release::decode(&damaged.to_string()).is_err());
    }
}

#[test]
fn fields_of_a_type_added_later_can_change_too() {
    let host = "module store : sim\nfn unit()->i32 { 1 }\n";
    let keep = "module keep : sim\nvar kept:store.Band=default\nfn bump()->i32 { kept.floor += 1; kept.floor }\n";
    let base = project(&[file("store", host)]);
    let with = |band: &str, keep: &str| {
        let text = host.replace("fn unit", &format!("{band}\nfn unit"));
        [file("store", &text), file("keep", keep)]
    };
    let first = apply(&base, &with("struct Band { floor:i32=7 }", keep));
    let mut live = first.instantiate().unwrap();
    assert_eq!(live.invoke("keep::bump", &[]).unwrap(), 8);

    // 类型和它最初的字段仍以追加类型那一次为来源，新字段另有来源。
    let wider = apply(
        &first,
        &with("struct Band { top:Text=\"t\", floor:i32=7 }", keep),
    );
    retained(&first, &wider, &[]);
    let [band, floor, top] = ["store::Band", "store::Band.floor", "store::Band.top"]
        .map(|name| origin(&wider, name)["addition"].clone());
    assert!(band.is_string() && top.is_string());
    assert_eq!(band, floor);
    assert_ne!(band, top);
    adopt(&mut live, &first, &wider, Migration::default()).unwrap();
    assert_eq!(
        live.value("keep::kept").unwrap(),
        json!({"top":"t","floor":8})
    );

    // 改名写在追加的类型里同样沿用旧值，不会重新引入整个模块。
    let band = "struct Band { top:Text=\"t\", base was floor:i32=7 }";
    let renamed = apply(&wider, &with(band, &keep.replace("floor", "base")));
    retained(&wider, &renamed, &["store::Band.floor"]);
    adopt(&mut live, &wider, &renamed, Migration::default()).unwrap();
    assert_eq!(live.invoke("keep::bump", &[]).unwrap(), 9);
    // 写着 was 的类型仍是那次追加的类型，后来引入的模块照样登记并能重开。
    let mut files = renamed.project_files().unwrap();
    files.push(file(
        "late",
        "module late : sim\nfn read(b:store.Band)->i32 { b.base }\n",
    ));
    let late = apply(&renamed, &files);
    retained(&renamed, &late, &[]);
    let archive: Value = serde_json::from_str(&late.encode().unwrap()).unwrap();
    let recorded = &archive["introductions"]["late"]["group"][0]["additions"];
    let recorded = recorded.as_object().unwrap().keys().collect::<Vec<_>>();
    assert_eq!(recorded, ["store::Band", "store::store.Band.#member.base"]);

    // 首次写下就带 was 的类型没有可以改名的旧字段，不作为追加。
    let error = derive(&base, &with("struct Band { floor was old:i32=7 }", keep));
    assert!(error.is_err() || !origin(&error.unwrap(), "store::Band")["addition"].is_string());
}

#[test]
fn types_fields_and_functions_can_be_added_in_one_batch() {
    let base = project(&store());
    let note = "struct Note { text:Text=\"n\", at:Row=Row{qty:3} }\n";
    let text = store()[0]
        .text
        .replace(
            "struct Row {",
            "fn Row.size(self:Row)->i32 { let (n,_)=self.mark; self.qty + n }\nstruct Row {",
        )
        .replace(
            "rank:i32=2 }",
            "mark:(i32,Tone)=(4,Tone.Soft(1)), rank:i32=2 }\nenum Tone { Loud, Soft(i32) }",
        )
        .replace(
            "struct Book { ",
            &format!("{note}struct Book {{ note:Note=Note{{}}, "),
        )
        .replace(
            "fn later",
            "fn sized()->i32 { book.main.size() + book.note.at.size() }\nfn later",
        );
    let next = apply(&base, &[file("store", &text)]);
    retained(&base, &next, &[]);
    for name in [
        "store::Note",
        "store::Note.at",
        "store::Row.mark",
        "store::Book.note",
        "store::sized",
    ] {
        assert!(origin(&next, name)["addition"].is_string(), "{name}");
    }
    let mut live = base.instantiate().unwrap();
    live.call("store::seed").unwrap();
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    let book = live.value("store::book").unwrap();
    assert_eq!(book["main"]["qty"], 11, "{book}");
    assert_eq!(book["list"][0]["mark"], book["main"]["mark"]);
    assert_eq!(book["note"]["at"]["mark"], book["main"]["mark"]);
    assert_eq!(
        live.invoke("store::sized", &[]).unwrap(),
        (11 + 4) + (3 + 4)
    );
    // 继续追加时，各项仍按引入记录对应，与原文的先后无关。
    let more = text
        .replace("text:Text=\"n\", ", "")
        .replace("struct Note { ", "struct Note { size:i32=5, ")
        .replace("enum Tone", "struct Last { row:Row=Row{qty:1} }\nenum Tone");
    let more = apply(&next, &[file("store", &more)]);
    retained(&next, &more, &["store::Note.text"]);
    let discard = Migration::default().discard_field("store::Note", "text");
    adopt(&mut live, &next, &more, discard).unwrap();
    assert_eq!(live.value("store::book").unwrap()["note"]["size"], 5);
    assert_eq!(live.invoke("store::sized", &[]).unwrap(), 22);
}

/// 两条分支各自给 Row 加入 from 处的字段，最后原文相同，来源不同。
fn rivals(files: &[SourceFile], from: &str, fields: [&str; 2]) -> [Release; 2] {
    let base = project(files);
    let one = apply(&base, &edited(files, 0, from, fields[0]));
    let two = apply(&base, &edited(files, 0, from, fields[1]));
    let two = apply(&two, &one.project_files().unwrap());
    assert_eq!(one.project_files().unwrap(), two.project_files().unwrap());
    [one, two]
}

fn extended(files: &[SourceFile], text: &str) -> Vec<SourceFile> {
    let mut files = files.to_vec();
    files.push(file("q", &format!("module q : sim\n{text}\n")));
    files
}

#[test]
fn a_merge_finds_rival_fields_in_every_written_form() {
    let text = STORE.replace("Row { qty:6 }", "#at Row { qty:6 }")
        + "var bins:Row = Row{qty:0}\nfn pick(s:Slot)->i32 { 0 }\n";
    let [one, two] = rivals(
        &[file("store", &text)],
        "rank:i32=2 }",
        [
            "rank:i32=2, fee:i32=3, tax:[i32]=[] }",
            "rank:i32=2, fee:i32=4, tax:[i32]=[1] }",
        ],
    );
    let held = |body: &str| {
        format!("use store.*\nfn f(s:Slot)->i32 {{ match s {{ Slot.Held(r)=>{body}, _=>0 }} }}")
    };
    let store = |field: &str| {
        format!(
            "struct Count {{}}\nimpl TypeIndex<Count> for i32 {{\ntype Store = [i32]\n\
             alias store = {field}\n}}"
        )
    };
    for (written, allowed) in [
        ("fn f()->i32 { store.Row{qty:1}.qty }".into(), true),
        ("fn f(r:store.Row)->store.Row { r }".into(), true),
        (
            "fn f(r:store.Row)->store.Row { r with { qty:3 } }".into(),
            true,
        ),
        (held("r.qty"), true),
        // 派生时补入的标准库不在合并的文件里。
        (
            "use std.game.*\nstruct Tag { n:i32=1 }\nimpl Component for Tag {}".into(),
            true,
        ),
        (
            "fn f()->store.Row { store.Row{qty:1, tax:[2]} }".into(),
            false,
        ),
        (
            "var kept:store.Row = store.Row{qty:1, tax:[2]}".into(),
            false,
        ),
        (
            "fn f(r:store.Row)->store.Row { r with { tax:[2] } }".into(),
            false,
        ),
        ("fn f(r:store.Row)->i32 { r.tax[0] }".into(), false),
        ("fn f<T>(x:T)->i32 { store.bins.tax[0] }".into(), false),
        (held("r.tax[0]"), false),
        (
            "patch off when false on store.later { map(v) { v + store.bins.tax[0] } }".into(),
            false,
        ),
        // 选中的构造省略了 tax，结果含有它的默认值。
        (
            "patch up on store.fresh at #at { map(v) { v } }".into(),
            false,
        ),
        ("patch up on store.Row.fee { map(v) { v } }".into(), false),
        // 关联位置不经过表达式检查。
        (store("store.bins.tax"), false),
    ] {
        let draft = extended(&one.project_files().unwrap(), &written);
        let merged = two.merge_project(&one, &draft);
        assert_eq!(merged.is_ok(), allowed, "{written}\n{merged:?}");
        if let Err(error) = merged {
            assert!(
                error.contains("合并冲突") && error.contains("store::Row."),
                "{written}\n{error}"
            );
        }
    }
}

#[test]
fn a_merge_checks_only_the_members_the_draft_rewrote() {
    let text = STORE.to_owned() + "struct Summary { rate:i32=0, n:i32=1 }\n";
    let files = [file("store", &text)];
    let base = project(&files);
    let with = |tax: &str, rate: &str| {
        let text = text.replace("rank:i32=2 }", &format!("rank:i32=2, tax:i32={tax} }}"));
        [file(
            "store",
            &text.replace("rate:i32=0", &format!("rate:i32={rate}")),
        )]
    };
    let read = "Row{qty:1}.tax";
    let one = apply(&base, &with("3", read));
    let two = apply(&apply(&base, &with("5", "0")), &with("3", read));
    let files = one.project_files().unwrap();
    for (from, to, allowed) in [
        ("n:i32=1 }", "n:i32=1, extra:i32=2 }", true),
        ("n:i32=1 }", "n:i32=3 }", true),
        ("Row{qty:1}.tax", "Row{qty:2}.tax", false),
        ("n:i32=1 }", "n:i32=Row{qty:1}.tax }", false),
    ] {
        let draft = edited(&files, 0, from, to);
        let merged = two.merge_project(&one, &draft);
        assert_eq!(merged.is_ok(), allowed, "{to}\n{merged:?}");
    }
    // 两侧各自追加的同名类型也一样，只查新写的字段。
    let band = |top: &str| {
        let text = text.replace("n:i32=1 }", "n:i32=1, band:Band=Band{} }");
        [file(
            "store",
            &format!("{text}struct Band {{ top:i32={top} }}\n"),
        )]
    };
    let one = apply(&base, &band("1"));
    let two = apply(&apply(&base, &band("2")), &band("1"));
    let files = one.project_files().unwrap();
    for (to, allowed) in [
        ("n:i32=1, extra:i32=2, band", true),
        ("n:i32=1, more:Band=Band{}, band", false),
    ] {
        let draft = edited(&files, 0, "n:i32=1, band", to);
        let merged = two.merge_project(&one, &draft);
        assert_eq!(merged.is_ok(), allowed, "{to}\n{merged:?}");
    }
}

#[test]
fn later_modules_record_the_added_fields_written_in_their_source() {
    let text =
        STORE.replace("var book", "registry Rows:Row\nvar book") + "var bins:Row=Row{qty:0}\n";
    let margin = "module ext : sim\nuse store.{Row}\nextend Row { margin:i32=2 }\n";
    let base = project(&[file("store", &text), file("ext", margin)]);
    let with = |tax: &str, tip: &str| {
        [
            file(
                "store",
                &text.replace("rank:i32=2 }", &format!("rank:i32=2, tax:[i32]={tax} }}")),
            ),
            file(
                "ext",
                &margin.replace("margin:i32=2", &format!("margin:i32=2, tip:i32={tip}")),
            ),
        ]
    };
    let one = apply(&base, &with("[]", "5"));
    let two = apply(&apply(&base, &with("[1]", "6")), &with("[]", "5"));
    let (tax, tip) = ("store::store.Row.#member.tax", "ext::store.Row.#member.tip");
    let recorded = |release: &Release| {
        let archive: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
        (
            archive["introductions"]["q"]["group"][0]["additions"].clone(),
            archive,
        )
    };
    // 每一项：原文、用到的字段、是否写明了所属的类型。
    for (written, used, explicit) in [
        (
            "fn f()->store.Row { store.Row{qty:1, tax:[2]} }",
            vec![tax],
            true,
        ),
        // 初值折叠成常量后，执行图里没有构造。
        (
            "var kept:store.Row=store.Row{qty:1, tax:[2]}",
            vec![tax],
            true,
        ),
        (
            "struct Own { row:store.Row=store.Row{qty:1, tip:3} }",
            vec![tip],
            true,
        ),
        (
            "use store.{Rows}\ndefine Rows.one = store.Row{qty:1, tip:3}",
            vec![tip],
            true,
        ),
        (
            "use store.{Rows}\nform item for Rows { rate:tip }",
            vec![tip],
            true,
        ),
        (
            "patch up on store.Row.tip { map(v) { v } }",
            vec![tip],
            true,
        ),
        (
            "patch up when false on store.Row.tip { map(v) { v } }",
            vec![tip],
            true,
        ),
        (
            "struct Count {}\nimpl TypeIndex<Count> for i32 {\ntype Store = [i32]\nalias store = store.bins.tax\n}",
            vec![tax],
            true,
        ),
        (
            "fn f()->i32 { let r=store.fresh(); r.tip + r.tax[0] }",
            vec![tip, tax],
            false,
        ),
        (
            "fn f(r:store.Row)->store.Row { r with { tip:3 } }",
            vec![tip],
            false,
        ),
        (
            "patch off when false on store.later { map(v) { v+store.bins.tip } }",
            vec![tip],
            false,
        ),
        ("fn f()->store.Row { store.Row{qty:1} }", vec![], false),
    ] {
        // 工程把修订号写进来源的路径，也另存整份内容的摘要。去掉工程才能单独比较引入记录。
        let q = format!("module q : sim\n{written}\nfn down()->i32 {{ 0 }}");
        let [next, rival] = [&one, &two].map(|release| {
            let add = json!([{"path":"q.fox","add":q}]);
            let next = release.without_project().edit(&add).unwrap();
            Release::decode(&next.encode().unwrap()).unwrap()
        });
        let (additions, archive) = recorded(&next);
        let names = additions
            .as_object()
            .map(|items| items.keys().collect::<Vec<_>>());
        assert_eq!(names.unwrap_or_default(), used, "{written}");
        if used.is_empty() {
            assert_eq!(origin(&next, "q::down"), origin(&rival, "q::down"));
            continue;
        }
        assert_ne!(
            origin(&next, "q::down"),
            origin(&rival, "q::down"),
            "{written}"
        );
        // 写明了类型的引用必须与记录一致，推断出来的只登记。
        let (other, _) = recorded(&rival);
        for replaced in [json!({}), other] {
            let mut archive = archive.clone();
            archive["introductions"]["q"]["group"][0]["additions"] = replaced;
            let opened = Release::decode(&archive.to_string());
            assert_eq!(opened.is_err(), explicit, "{written}");
        }
        // 引入时就有的字段不会是后来加入的。
        let mut archive = archive;
        let group = &mut archive["introductions"]["q"]["group"][0];
        group["additions"]["store::store.Row.#member.qty"] = additions[used[0]].clone();
        assert!(Release::decode(&archive.to_string()).is_err(), "{written}");
    }
    // 原有字段撤下后以同名重新加入，再引入用到它的模块，是合法的历史。
    let files = one.project_files().unwrap();
    let gone = [
        file(
            "store",
            &files[0]
                .text
                .replace(", rank:i32=2", "")
                .replace(", rank:21", ""),
        ),
        files[1].clone(),
    ];
    let back = apply(&apply(&one, &gone), &files);
    let q = "fn f()->store.Row { store.Row{qty:1, rank:3} }";
    let next = apply(&back, &extended(&files, q));
    let (additions, _) = recorded(&next);
    assert!(
        additions["store::store.Row.#member.rank"].is_string(),
        "{additions}"
    );
    // 撤掉引用以后，旧记录不再核对。
    let quiet = extended(&files, "fn f()->store.Row { store.Row{qty:1} }");
    let quiet = apply(&next, &quiet);
    assert_eq!(origin(&next, "q::f"), origin(&quiet, "q::f"));
}

const LINES: &str = "module store : sim
struct Row {
    n:i32=1
    fee:i32=2
    tip:i32=3
}
var row:Row = default
fn read()->i32 { row.n }
fn raise() { row.fee = 9 }
fn later()->i32 { 1 }
";

#[test]
fn a_merge_keeps_one_destination_for_each_old_field() {
    let renamed = LINES
        .replace("fee:i32=2", "cost was fee:i32=2")
        .replace("row.fee", "row.cost");
    let moved = LINES
        .replace("    fee:i32=2\n", "")
        .replace("    tip:i32=3\n", "    tip:i32=3\n    fee:i32=2\n");
    // 旧字段在末尾，改名方把新字段写在前面，两侧在原文中没有重叠。
    let listed =
        "struct Row { n:i32=1, label:Text=\"label\", places:[i64]=[10, 20, 30], fee:i32=2 }";
    let tail = format!("module store : sim\n{listed}\nvar row:Row = default\n")
        + "fn read()->i32 { row.n }\nfn later()->i32 { 1 }\n";
    let gone = tail.replace(", fee:i32=2 }", " }");
    let front = gone.replace("{ n:", "{ cost was fee:i32=2, n:");
    let inner = gone.replace("places:", "price was fee:i32=2, places:");
    for (base, left, right, why) in [
        // 按位置合并会拼出 `cost was tip`，双方都没有这样写。
        (LINES, &renamed, moved.clone(), Some("次序")),
        // 一侧换次序，另一侧改默认值，不能改到相邻的字段上。
        (
            LINES,
            &LINES.replace("fee:i32=2", "fee:i32=8"),
            moved.clone(),
            Some("合并冲突"),
        ),
        (
            LINES,
            &renamed,
            LINES.replace("fee:i32=2", "fee:i32=7"),
            Some("fee"),
        ),
        (
            LINES,
            &renamed,
            LINES.replace("{ 1 }", "{ row.fee }"),
            Some("fee"),
        ),
        (
            LINES,
            &renamed,
            LINES.replace("3\n}", "3\n    cost:i32=4\n}"),
            Some("cost"),
        ),
        (
            LINES,
            &renamed,
            LINES.replace("tip:i32=3", "tip:i32=5"),
            None,
        ),
        (&tail, &front, gone.clone(), Some("旧值的去处")),
        (&tail, &front, inner, Some("旧值的去处")),
        (&tail, &front, tail.replace("{ 1 }", "{ row.n }"), None),
    ] {
        let base = project(&[file("store", base)]);
        let right = &right;
        for (current, draft) in [(left, right), (right, left)] {
            let current = apply(&base, &[file("store", current)]);
            let merged = current.merge_project(&base, &[file("store", draft)]);
            match (why, merged) {
                (Some(part), Err(error)) => {
                    assert!(
                        error.contains("冲突") && error.contains(part),
                        "{part}\n{error}"
                    );
                }
                (None, Ok(files)) => {
                    let next = apply(&current, &files);
                    assert_eq!(next.impact(&next)["reintroduced"], json!([]));
                    let mut live = base.instantiate().unwrap();
                    let raised = live.call("store::raise").is_ok();
                    let plan = live.prepare_release(&next, Migration::default()).unwrap();
                    live.adopt(&plan).unwrap();
                    let cost = if raised { 9 } else { 2 };
                    assert_eq!(live.value("store::row").unwrap()["cost"], cost);
                }
                (why, merged) => panic!("{why:?}\n{draft}\n{merged:?}"),
            }
        }
    }
}

#[test]
fn rename_notes_can_be_cleaned_up_after_the_field_is_kept() {
    let base = project(&[file("store", LINES)]);
    let renamed = LINES
        .replace("fee:i32=2", "cost was fee:i32=7")
        .replace("row.fee", "row.cost");
    let next = apply(&base, &[file("store", &renamed)]);
    let plain = renamed.replace("cost was fee", "cost");
    // 删去说明、恢复首次写下的说明都保留字段，旧实例跨过中间版本也能沿用旧值。
    let clean = apply(&next, &[file("store", &plain)]);
    retained(&next, &clean, &[]);
    assert_ne!(next.version(), clean.version());
    let again = apply(&clean, &[file("store", &renamed)]);
    retained(&next, &again, &[]);
    for release in [&next, &clean, &again] {
        let mut live = base.instantiate().unwrap();
        live.call("store::raise").unwrap();
        let handle = live.handle("store::row", &[field("fee")]).unwrap();
        let plan = live.prepare_release(release, Migration::default()).unwrap();
        live.adopt(&plan).unwrap();
        // 旧实例保留旧值，新默认值只用于以后新建的值。
        assert_eq!(live.value("store::row").unwrap()["cost"], 9);
        assert_eq!(live.resolve(&handle).unwrap(), 9);
        assert_eq!(
            release.instantiate().unwrap().value("store::row").unwrap()["cost"],
            7
        );
    }
    // 保留的字段不能改称由别的字段改名而来。
    for text in [
        renamed.replace("was fee", "was old"),
        plain
            .replace("    tip:i32=3\n", "")
            .replace("cost:", "cost was tip:"),
    ] {
        let changed = derive(&clean, &[file("store", &text)]).unwrap();
        assert_ne!(
            origin(&clean, "store::Row"),
            origin(&changed, "store::Row"),
            "{text}"
        );
    }
    // 连续改名逐版沿用。跨过中间版本没有直接的说明，由采用者写明。
    let last = renamed
        .replace("cost was fee", "price was cost")
        .replace("row.cost", "row.price");
    let last = apply(&next, &[file("store", &last)]);
    let mut live = base.instantiate().unwrap();
    live.call("store::raise").unwrap();
    let plan = live.prepare_release(&last, Migration::default()).unwrap();
    let why = blocked(live.adopt(&plan));
    assert!(
        why.contains("fee") && why.contains("relocateField"),
        "{why}"
    );
    adopt(&mut live, &base, &next, Migration::default()).unwrap();
    adopt(&mut live, &next, &last, Migration::default()).unwrap();
    assert_eq!(live.value("store::row").unwrap()["price"], 9);
}

#[test]
fn a_field_and_a_method_can_take_the_same_name_in_any_order() {
    let base = project(&[file("store", LINES)]);
    let method = "fn Row.tax(self:Row)->i32 { self.n * 2 }\nfn read";
    let default = "tip:i32=3\n    tax:i32=({ let f=fn(x:i32){ x+1 }; f(4) })";
    let [both, by_method, by_field] = [(true, true), (true, false), (false, true)].map(|on| {
        let text = if on.0 {
            LINES.replace("fn read", method)
        } else {
            LINES.into()
        };
        [file(
            "store",
            &if on.1 {
                text.replace("tip:i32=3", default)
            } else {
                text
            },
        )]
    });
    for middle in [None, Some(by_method), Some(by_field)] {
        let first = middle
            .as_ref()
            .map_or_else(|| base.clone(), |files| apply(&base, files));
        let next = apply(&first, &both);
        retained(&first, &next, &[]);
        let member = "store::Row.#member.tax";
        assert!(origin(&next, member)["addition"].is_string());
        let uses = edited(&both, 0, "{ 1 }", "{ row.tax * 10 + row.tax() }");
        let uses = apply(&next, &uses);
        retained(&next, &uses, &[]);
        assert_eq!(call(&uses, "store::later", &[]), 52);
        // 修订默认值里的匿名函数，字段仍是原来那个。
        let revised = apply(&next, &edited(&both, 0, "x+1", "x+2"));
        assert_eq!(origin(&next, member), origin(&revised, member));
        let mut live = base.instantiate().unwrap();
        let plan = live
            .prepare_release(&revised, Migration::default())
            .unwrap();
        live.adopt(&plan).unwrap();
        assert_eq!(live.value("store::row").unwrap()["tax"], 6);
    }
}

#[test]
fn closures_in_rival_defaults_keep_their_own_origins() {
    // Band 在分叉前就已追加。两支以相同的语法加入 cost，只有同批改动的另一个模块不同。
    let files = |cost: &str, side: i32| {
        let band = format!("{LINES}struct Band {{ floor:i32=7{cost} }}\n");
        let side = format!("module side : sim\nfn n()->i32 {{ {side} }}\n");
        [file("store", &band), file("side", &side)]
    };
    let base = project(&[file("store", LINES), files("", 0)[1].clone()]);
    let shared = apply(&base, &files("", 0));
    let cost = ", cost:i32=({ let f=fn(x:i32){ x+1 }; f(2) })";
    let one = apply(&shared, &files(cost, 1));
    let two = apply(&shared, &files(cost, 2));
    let closure = |release: &Release| {
        let found = release.inspect("store::Band.cost").unwrap()["anonymous"][0].clone();
        origin(release, found.as_str().unwrap())["change"].clone()
    };
    for name in ["store::Band", "store::Band.floor"] {
        assert_eq!(origin(&one, name), origin(&two, name));
    }
    assert_ne!(
        origin(&one, "store::Band.cost"),
        origin(&two, "store::Band.cost")
    );
    assert_ne!(closure(&one), closure(&two));
    // 撤下后同文重新加入，得到另一个字段，其中的匿名函数也不继承旧来源。
    let again = apply(&apply(&one, &files("", 1)), &files(cost, 1));
    assert_ne!(
        origin(&one, "store::Band.cost"),
        origin(&again, "store::Band.cost")
    );
    assert_ne!(closure(&one), closure(&again));
}

#[test]
fn one_batch_can_bring_types_fields_state_arguments_and_their_users() {
    let host = "module store : sim
struct Row { qty:i32=2 }
var row:Row=default
var count<A>:i32=3
fn bump() { row.qty += 5 }
";
    let base = project(&[file("store", host)]);
    let band = "struct Band { floor:i32=7 }\n";
    let read = "fn read()->i32 { count<Band> + row.band.floor }\n";
    let wider = host.replace("{ qty:i32=2 }", "{ band:Band=Band{}, qty:i32=2 }");
    let tip = file(
        "tip",
        "module tip : sim
patch up on store.Band.floor { map(v) { v+1 } }
fn read(r:store.Row)->i32 { r.band.floor }
",
    );
    let orders = [
        wider.replace("struct Row", &format!("{read}{band}struct Row")),
        format!("{wider}{band}{read}"),
    ];
    let mut latest: Option<Release> = None;
    for text in &orders {
        let files = [file("store", text), tip.clone()];
        let first = apply(&base, &files);
        retained(&base, &first, &[]);
        let addition = |name: &str| origin(&first, name)["addition"].clone();
        assert_eq!(addition("store::Band"), addition("store::Band.floor"));
        assert_ne!(addition("store::Band"), addition("store::Row.band"));
        let archive: Value = serde_json::from_str(&first.encode().unwrap()).unwrap();
        let used = &archive["introductions"]["tip"]["group"][0]["additions"];
        for name in ["store::Band", "store::store.Row.#member.band"] {
            assert!(used[name].is_string(), "{used}");
        }
        assert_eq!(call(&first, "store::read", &[]), 11);
        let mut live = base.instantiate().unwrap();
        live.call("store::bump").unwrap();
        adopt(&mut live, &base, &first, Migration::default()).unwrap();
        assert_eq!(
            live.value("store::row").unwrap(),
            json!({"band":{"floor":8},"qty":7})
        );
        latest.get_or_insert(first);
    }
    // 只交换追加声明在原文中的位置，再修订默认值，补丁仍选中原来的字段。
    let first = latest.unwrap();
    let files = [
        file("store", &orders[1].replace("floor:i32=7", "floor:i32=20")),
        tip,
    ];
    let next = apply(&first, &files);
    retained(&first, &next, &[]);
    assert_eq!(call(&next, "store::read", &[]), 24);
}

#[test]
fn a_field_written_again_is_another_field_even_without_syntax_nodes() {
    let host = "module store : sim\nstruct Row { n:i32=1 }\n";
    let base = project(&[file("store", host)]);
    // 前两种字段的类型和默认值里都没有带编号的节点。
    for written in ["run:sim fn()", "ticks:[()]", "tax:i32=3"] {
        let with = host.replace("n:i32=1 }", &format!("n:i32=1, {written} }}"));
        let first = apply(&base, &[file("store", &with)]);
        let gone = apply(&first, &[file("store", host)]);
        let again = apply(&gone, &[file("store", &with)]);
        let name = format!("store::Row.{}", written.split(':').next().unwrap());
        assert_ne!(origin(&first, &name), origin(&again, &name), "{written}");
        retained(&base, &again, &[]);
    }
}

#[test]
fn a_rename_record_must_agree_with_the_name_first_written() {
    let host = "module store : sim
struct Row { n:i32=1, fee:i32=2, tip:i32=3 }
var row:Row=default
";
    let base = project(&[file("store", host)]);
    let renamed = host.replace("fee:i32=2, tip:", "cost was fee:i32=2, gift was tip:");
    let next = apply(&base, &[file("store", &renamed)]);
    // 删去说明以后仍以首次写下的旧名为准。
    let clean = renamed.replace(" was fee", "").replace(" was tip", "");
    let clean = apply(&next, &[file("store", &clean)]);
    for release in [&next, &clean] {
        let text = release.without_project().encode().unwrap();
        let archive: Value = serde_json::from_str(&text).unwrap();
        let at = |n: usize| format!("/introductions/store/fields/0/items/{n}/added/renamed");
        let [cost, gift] = [1, 2].map(|n| archive.pointer(&at(n)).unwrap().clone());
        let mut swapped = archive.clone();
        *swapped.pointer_mut(&at(1)).unwrap() = gift;
        *swapped.pointer_mut(&at(2)).unwrap() = cost;
        let swapped = Release::decode(&swapped.to_string()).unwrap();
        let mut live = base.without_project().instantiate().unwrap();
        let plan = live.prepare_release(&swapped, Migration::default());
        let why = blocked(plan.and_then(|plan| live.adopt(&plan)));
        assert!(why.contains("fee") && why.contains("明确处置"), "{why}");
        assert_eq!(
            live.value("store::row").unwrap(),
            json!({"n":1,"fee":2,"tip":3})
        );
        // 写着改名却没有记下旧字段。
        let mut missing = archive;
        let item = missing
            .pointer_mut("/introductions/store/fields/0/items/1/added")
            .unwrap();
        item.as_object_mut().unwrap().remove("renamed").unwrap();
        assert!(Release::decode(&missing.to_string()).is_err());
    }
}

#[test]
fn a_merge_combines_both_edits_of_one_default_only_in_its_own_field() {
    let pair = "struct Pair { a:i32=0, b:i32=0 }\nenum Kind { A, B }\n\
                fn pair(a:i32, b:i32)->i32 { a*10+b }\n";
    let row = |fields: &str| format!("module store : sim\n{pair}struct Row {{ {fields} }}\n");
    // 同一类型的两条扩展各有自己的次序。
    let extended = |fields: &str| {
        row("n:i32=0") + &format!("extend Row {{ {fields} }}\nextend Row {{ z:i32=0 }}\n")
    };
    let sum = "fee:i32=100+1, tip:i32=100+2";
    for (old, left, right, merged) in [
        // 一侧换了次序，表达式留在原位。按位置合并会把改动拼到另一个字段上。
        (
            sum,
            "tip:i32=100+1, fee:i32=100+2",
            "fee:i32=300+1, tip:i32=500+2",
            None,
        ),
        (
            "fee:i32=1, tip:i32=2",
            "tip:i32=1, fee:i32=2",
            "fee:i32=3, tip:i32=4",
            None,
        ),
        (
            sum,
            "fee:i32=100+7, tip:i32=100+2",
            "fee:i32=300+1, tip:i32=100+2",
            Some("fee:i32=300+7, tip:i32=100+2"),
        ),
        (
            sum,
            "fee:i32=100+7, tip:i32=100+2",
            "fee:i32=300+1, tip:i32=500+2",
            Some("fee:i32=300+7, tip:i32=500+2"),
        ),
        // 默认值里的具名项按名字对应，其余的项不能只按位置。
        (
            "p:Pair=Pair{a:1, b:1}",
            "p:Pair=Pair{b:1, a:1}",
            "p:Pair=Pair{a:9, b:1}",
            None,
        ),
        (
            "p:Pair=Pair{} with {a:1, b:1}",
            "p:Pair=Pair{} with {b:1, a:1}",
            "p:Pair=Pair{} with {a:9, b:1}",
            None,
        ),
        (
            "p:i32=pair(a:1, b:1)",
            "p:i32=pair(b:1, a:1)",
            "p:i32=pair(a:9, b:1)",
            None,
        ),
        (
            "p:i32=(match Kind.A { Kind.A=>1, Kind.B=>1 })",
            "p:i32=(match Kind.A { Kind.B=>1, Kind.A=>1 })",
            "p:i32=(match Kind.A { Kind.A=>9, Kind.B=>1 })",
            None,
        ),
        // 两侧在同一位置写下相同的文字，合并结果恰好等于其中一侧。
        (
            "p:Pair=Pair{a:1, b:1}",
            "p:Pair=Pair{b:9, a:1}",
            "p:Pair=Pair{a:9, b:1}",
            None,
        ),
        (
            "p:Pair=Pair{} with {a:1, b:1}",
            "p:Pair=Pair{} with {b:9, a:1}",
            "p:Pair=Pair{} with {a:9, b:1}",
            None,
        ),
        (
            "p:i32=pair(a:1, b:1)",
            "p:i32=pair(b:9, a:1)",
            "p:i32=pair(a:9, b:1)",
            None,
        ),
        (
            "fee:i32=1, tip:i32=1",
            "tip:i32=9, fee:i32=1",
            "fee:i32=9, tip:i32=1",
            None,
        ),
        (
            "p:Pair=Pair{a:1, b:2}",
            "p:Pair=Pair{a:3, b:2}",
            "p:Pair=Pair{a:1, b:4}",
            Some("p:Pair=Pair{a:3, b:4}"),
        ),
        (
            "p:i32=pair(1, 2)",
            "p:i32=pair(3, 2)",
            "p:i32=pair(1, 4)",
            Some("p:i32=pair(3, 4)"),
        ),
    ] {
        for host in [&row as &dyn Fn(&str) -> String, &extended] {
            let base = project(&[file("store", &host(old))]);
            for (current, draft) in [(left, right), (right, left)] {
                let current = apply(&base, &[file("store", &host(current))]);
                let result = current.merge_project(&base, &[file("store", &host(draft))]);
                match merged {
                    Some(merged) => assert_eq!(result.unwrap()[0].text, host(merged)),
                    None => assert!(result.unwrap_err().contains("合并冲突"), "{left}"),
                }
            }
        }
    }
}

#[test]
fn a_numeric_label_in_a_field_added_by_the_same_batch_can_be_selected() {
    let host = "module store : sim
struct Row { n:i32=0 }
fn inc(n:i32)->i32 { n+1 }
";
    let tip = "module tip : sim\npatch old on store.Row.gone { map(v) { v+10 } }\n";
    // 新字段写在类型自己的声明里、同一模块的扩展里，或别的模块的扩展里，替换同一处原有的字段。
    for place in 0..3 {
        let files = |added: bool| {
            let list = |name: &str, here: usize| match (here == place, added) {
                (true, true) => format!("{{ {name}:i32=0, fee:i32=#e995 inc(1) }}"),
                (true, false) => format!("{{ {name}:i32=0, gone:i32=1 }}"),
                _ => format!("{{ {name}:i32=0 }}"),
            };
            let store = host.replace("{ n:i32=0 }", &list("n", 0));
            let store = store + &format!("extend Row {}\n", list("m", 1));
            let mut far = format!(
                "module far : sim\nuse store.*\nextend Row {}\n",
                list("k", 2)
            );
            if added {
                far += "fn total()->i32 { Row{}.fee }\n";
            }
            [file("store", &store), file("far", &far), file("tip", tip)]
        };
        let base = project(&files(false));
        // 旧补丁选中的字段在同一批撤下，改选到新字段。其余补丁此时还没有全部写好。
        let moved = json!({"retarget":"tip::old","target":"store::Row.fee","key":"e995"});
        let inner = json!({"patch":"tip::inner","target":"store::Row.fee","key":"e995","op":"add","value":100});
        let whole = json!({"patch":"tip::whole","target":"store::Row.fee","op":"add","value":1000});
        for (edits, value) in [
            (vec![&moved], 12),
            (vec![&moved, &inner], 112),
            (vec![&moved, &inner, &whole], 1112),
            (vec![&whole, &inner, &moved], 1112),
        ] {
            let edits = json!(edits);
            let next = base.with_project_files(&files(true), &Default::default(), &edits);
            let next = reopened(&next.unwrap());
            assert_eq!(call(&next, "far::total", &[]), value, "{edits}");
            let found = next.inspect("tip::old").unwrap()["editableTarget"].clone();
            assert_eq!(found, json!({"owner":"store::Row.fee","key":"e995"}));
            let impact = base.impact(&next);
            assert_eq!(impact["reintroduced"], json!([]));
            assert_eq!(impact["members"]["removed"], json!(["store::Row.gone"]));
        }
    }
}

#[test]
fn a_draft_cannot_withdraw_a_field_revised_in_the_same_batch() {
    let fee = "fee:i32=({ let f=fn(x:i32){ x+1 }; f(1) })";
    let host = format!("module store : sim\nstruct Row {{ n:i32=1, {fee} }}\n");
    let base = project(&[file("store", &host)]);
    let closure = base.inspect("store::Row.fee").unwrap()["anonymous"][0].clone();
    for draft in ["tip:i32=3", "cost was fee:i32=2"] {
        let draft = [file("store", &host.replace(fee, draft))];
        for target in [json!("store::Row.fee"), closure.clone()] {
            let edits = json!([{"revise":target,"body":"{ 9 }"}]);
            let error = base.with_project_files(&draft, &Default::default(), &edits);
            let error = error.map(drop).unwrap_err();
            assert!(
                error.contains("store::Row.fee") && error.contains("撤下"),
                "{error}"
            );
        }
        // 修订仍保留的字段可以与撤下同批进行。
        let edits = json!([{"revise":"store::Row.n","body":"{ 9 }"}]);
        let next = base
            .with_project_files(&draft, &Default::default(), &edits)
            .unwrap();
        assert!(next.project_files().unwrap()[0].text.contains("n:i32=9"));
    }
}

#[test]
fn a_draft_equal_to_the_current_version_changes_nothing() {
    let base = project(&[file("store", LINES)]);
    let renamed = LINES
        .replace("fee:i32=2", "cost was fee:i32=7")
        .replace("row.fee", "row.cost");
    let clean = [file("store", &renamed.replace(" was fee", ""))];
    let current = apply(&apply(&base, &[file("store", &renamed)]), &clean);
    // 同文的草稿没有要合并的内容，结果就是当前版，已有的改名记录和旧值不受影响。
    assert_eq!(current.merge_project(&base, &clean).unwrap(), clean);
    let same = derive(&current, &clean).unwrap();
    assert_eq!(same.encode().unwrap(), current.encode().unwrap());
    let mut live = base.instantiate().unwrap();
    live.call("store::raise").unwrap();
    let plan = live.prepare_release(&same, Migration::default()).unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.value("store::row").unwrap()["cost"], 9);
}
