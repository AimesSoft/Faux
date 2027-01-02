//! 方法、类型、字段、签名、改名和删除接连发生在同一份工程里。每一代都从归档重开，核对没有碰过的
//! 声明、补丁和版本来源，再从任意一代签出草稿合并回来。被拒绝的变更不留下痕迹。
use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const SHOP: &str = "module shop : sim
struct Order { qty:i32=1, note:i32=9 }
var order:Order = default
fn rate()->i32 { 10 }
fn unused()->i32 { 0 }
fn price(count:i32, each:i32)->i32 { count * each }
fn Order.total(self:Order)->i32 { price(self.qty, rate()) }
fn add(n:i32)->i32 { order.qty += n; #sum order.total() }
fn apart()->i32 { 1 }

fn tail()->i32 { 2 }
";
const RULE: &str = "module rule : sim
patch tip on shop.price { map(v) { v + 1 } }
patch top on shop.add at #sum { map(v) { v + 1000 } }
fn bonus()->i32 { shop.rate() * 2 }
";
const OTHER: &str = "module other : sim
struct Seen { n:i32=0 }
var seen:Seen = default
fn look(n:i32)->i32 { let keep = fn(x:i32) { x + 1 }; seen.n += keep(n); seen.n }
patch mark on other.look { map(v) { v + 50 } }
";

fn sources() -> Vec<SourceFile> {
    let files = [("shop", SHOP), ("rule", RULE), ("other", OTHER)];
    let files = files.into_iter().enumerate();
    files
        .map(|(at, (name, text))| SourceFile {
            path: format!("{name}.fox"),
            text: text.into(),
            is_mod: at > 0,
        })
        .collect()
}

fn origins(release: &Release) -> BTreeMap<String, Value> {
    let info = release.project_info().unwrap();
    let files = info["files"].as_array().unwrap().iter();
    files
        .flat_map(|file| file["definitions"].as_object().unwrap())
        .map(|(name, item)| (name.clone(), item["origin"].clone()))
        .collect()
}

fn reopened(release: &Release) -> Release {
    let archive = release.encode().unwrap();
    let full = Release::decode(&archive).unwrap_or_else(|why| panic!("{why}"));
    let source = Release::decode_project(&release.encode_project().unwrap());
    let source = source.unwrap_or_else(|why| panic!("{why}"));
    for fresh in [&full, &source] {
        assert_eq!(fresh.encode().unwrap(), archive);
        assert_eq!(fresh.project_revision(), release.project_revision());
        assert_eq!(
            fresh.project_files().unwrap(),
            release.project_files().unwrap()
        );
        assert_eq!(origins(fresh), origins(release));
    }
    source
}

fn edited(files: &[SourceFile], edits: &[(usize, &str, &str)]) -> Vec<SourceFile> {
    let mut files = files.to_vec();
    for (at, from, to) in edits {
        assert_eq!(files[*at].text.matches(from).count(), 1, "{from}");
        files[*at].text = files[*at].text.replace(from, to);
    }
    files
}

fn derive(base: &Release, files: &[SourceFile], extra: &Value) -> Result<Release, String> {
    base.with_project_files(files, &Default::default(), extra)
}

fn total(release: &Release) -> [Value; 3] {
    let mut live = release.instantiate().unwrap();
    [("shop::add", 2), ("rule::bonus", 0), ("other::look", 3)].map(|(name, arg)| {
        let args = if name == "rule::bonus" {
            vec![]
        } else {
            vec![json!(arg)]
        };
        live.invoke(name, &args).unwrap()
    })
}

struct Step {
    edits: Vec<(usize, &'static str, &'static str)>,
    extra: Value,
    /// 换了来源的声明。其余留下的声明来源都不变。
    reintroduced: Vec<&'static str>,
    renamed: Value,
    removed: Vec<&'static str>,
    /// 新实例 add(2)、bonus() 和 look(3) 的结果。
    result: [i32; 3],
}

fn steps() -> Vec<Step> {
    let step = |edits: &[(usize, &'static str, &'static str)], result| Step {
        edits: edits.to_vec(),
        extra: json!([]),
        reintroduced: vec![],
        renamed: Value::Null,
        removed: vec![],
        result,
    };
    vec![
        // 类型、它的方法和使用它的函数体。
        step(
            &[
                (
                    0,
                    "fn apart",
                    "struct Fee { base:i32=5 }\nfn Fee.due(self:Fee, n:i32)->i32 { self.base * n }\nfn apart",
                ),
                (
                    0,
                    "price(self.qty, rate()) }",
                    "price(self.qty, rate()) + Fee{}.due(1) }",
                ),
            ],
            [1036, 20, 54],
        ),
        // 字段改名、撤下和新增。
        step(
            &[
                (
                    0,
                    "{ qty:i32=1, note:i32=9 }",
                    "{ tag:i32=rate(), count was qty:i32=1 }",
                ),
                (0, "self.qty", "self.count"),
                (0, "order.qty", "order.count"),
                (0, "base:i32=5", "base:i32=5, extra:i32=2"),
                (0, "self.base * n", "self.base * n + self.extra"),
            ],
            [1038, 20, 54],
        ),
        // 换形参次序。改写过的调用写明实参名，作用于它的补丁由作者确认。
        Step {
            extra: json!([{"retarget":"rule::tip","target":"shop::price","key":"$entry"}]),
            reintroduced: vec!["shop::price"],
            ..step(
                &[
                    (
                        0,
                        "price(count:i32, each:i32)",
                        "price(each:i32, count:i32)",
                    ),
                    (
                        0,
                        "price(self.count, rate())",
                        "price(count: self.count, each: rate())",
                    ),
                ],
                [1038, 20, 54],
            )
        },
        // 函数和方法一起改名，包括已改过签名的和后来追加的。
        Step {
            renamed: json!({
                "shop::price":"shop::cost", "shop::rate":"shop::level",
                "shop::Order.total":"shop::Order.sum", "shop::Fee.due":"shop::Fee.owed"
            }),
            ..step(
                &[
                    (0, "fn price(", "was price fn cost("),
                    (0, "fn rate()", "was rate fn level()"),
                    (0, "fn Order.total(", "was Order.total fn Order.sum("),
                    (0, "fn Fee.due(", "was Fee.due fn Fee.owed("),
                    (0, "{ tag:i32=rate()", "{ tag:i32=level()"),
                    (
                        0,
                        "price(count: self.count, each: rate()) + Fee{}.due(1)",
                        "cost(count: self.count, each: level()) + Fee{}.owed(1)",
                    ),
                    (0, "order.total()", "order.sum()"),
                    (1, "on shop.price", "on shop.cost"),
                    (1, "shop.rate()", "shop.level()"),
                ],
                [1038, 20, 54],
            )
        },
        // 删去原有的函数和后来追加的方法。
        Step {
            removed: vec!["shop::Fee.owed", "shop::unused"],
            ..step(
                &[
                    (0, "fn unused()->i32 { 0 }\n", ""),
                    (
                        0,
                        "was Fee.due fn Fee.owed(self:Fee, n:i32)->i32 { self.base * n + self.extra }\n",
                        "",
                    ),
                    (0, "Fee{}.owed(1)", "Fee{}.base"),
                ],
                [1036, 20, 54],
            )
        },
        // 删掉的名字重新使用，改过的名字和签名继续修改。
        Step {
            renamed: json!({"shop::cost":"shop::charge"}),
            ..step(
                &[
                    (
                        0,
                        "fn apart",
                        "fn unused()->i32 { 30 }\nfn Fee.due(self:Fee)->i32 { self.extra + unused() }\nfn apart",
                    ),
                    (
                        0,
                        "was price fn cost(each:i32, count:i32)->i32 { count * each }",
                        "was cost fn charge(each:i32, count:i32, off:i32=3)->i32 { count * each - off }",
                    ),
                    (0, "cost(count:", "charge(count:"),
                    (0, "Fee{}.base", "Fee{}.due()"),
                    (1, "on shop.cost", "on shop.charge"),
                ],
                [1060, 20, 54],
            )
        },
    ]
}

fn generations() -> Vec<Release> {
    let first = reopened(&Release::compile_project(&sources()).unwrap());
    assert_eq!(total(&first), [1031, 20, 54]);
    let mut all = vec![first];
    for (at, step) in steps().iter().enumerate() {
        let base = all.last().unwrap();
        let files = edited(&base.project_files().unwrap(), &step.edits);
        let next = derive(base, &files, &step.extra).unwrap_or_else(|why| panic!("{at}: {why}"));
        next.check_project_base(base).unwrap();
        assert_eq!(next.project_files().unwrap(), files);
        let next = reopened(&next);
        assert_eq!(total(&next), step.result, "{at}");
        // 留下的声明逐个核对来源，改过名的按新地址。
        let impact = base.impact(&next);
        let renamed = impact.get("renamed").cloned().unwrap_or_default();
        assert_eq!(renamed, step.renamed, "{at}");
        assert_eq!(impact["reintroduced"], json!(step.reintroduced), "{at}");
        let (before, after) = (origins(base), origins(&next));
        let mut gone = BTreeSet::new();
        for (name, origin) in before.iter().filter(|(name, _)| !name.contains("#derived")) {
            let current = renamed.get(name).and_then(Value::as_str).unwrap_or(name);
            match after.get(current) {
                Some(now) if step.reintroduced.contains(&name.as_str()) => assert_ne!(now, origin),
                Some(now) => assert_eq!(now, origin, "{at} {name}"),
                None => {
                    gone.insert(name.as_str());
                }
            }
        }
        gone.retain(|name| !name.starts_with("shop::Order."));
        assert_eq!(gone, step.removed.iter().copied().collect(), "{at}");
        // 无关模块连匿名函数也逐项相同。
        let other = |all: &BTreeMap<String, Value>| {
            let all = all.iter().filter(|(name, _)| name.starts_with("other::"));
            all.map(|(name, origin)| (name.clone(), origin.clone()))
                .collect::<Vec<_>>()
        };
        assert!(
            other(&before).len() > 4 && other(&before) == other(&after),
            "{at}"
        );
        all.push(next);
    }
    all
}

fn migration(at: usize) -> Migration {
    match at {
        2 => Migration::default().discard_field("shop::Order", "note"),
        _ => Migration::default(),
    }
}

#[test]
fn consecutive_generations_keep_everything_they_do_not_touch() {
    let all = generations();
    let mut live = all[0].instantiate().unwrap();
    let mut count = 1;
    for (at, release) in all.iter().enumerate() {
        if at > 0 {
            let plan = live
                .prepare_project(&all[at - 1], release, migration(at))
                .unwrap();
            live.adopt(&plan).unwrap();
        }
        // 状态一路累加，每一代按自己的规则算出结果。
        count += 2;
        let fresh = total(release)[0].as_i64().unwrap();
        let added = live.invoke("shop::add", &[json!(2)]).unwrap();
        assert_eq!(added, fresh + (count - 3) * 10, "{at}");
        assert_eq!(
            live.invoke("other::look", &[json!(0)]).unwrap(),
            51 + at as i32,
            "{at}"
        );
    }
    // 每一代都记着直接的上一代和更早的各代。
    for pair in all.windows(2) {
        let parent = (pair[0].version(), pair[0].project_revision().unwrap());
        assert_eq!(pair[1].project_parent(), Some(parent));
    }
    // 跨过几代直接比较，改过两次名的函数仍是同一个声明。
    let impact = all[0].impact(all.last().unwrap());
    assert_eq!(impact["renamed"]["shop::price"], "shop::charge");
    assert_eq!(impact["renamed"]["shop::rate"], "shop::level");
    // unused 写回来已是另一个声明。
    let reintroduced = impact["reintroduced"].as_array().unwrap();
    assert!(reintroduced.contains(&json!("shop::unused")), "{impact}");
    for name in [
        "shop::Order",
        "shop::order",
        "shop::add",
        "shop::tail",
        "rule::top",
        "rule::bonus",
    ] {
        assert!(!reintroduced.contains(&json!(name)), "{name}: {impact}");
    }
}

// 从 base 签出的草稿，只改各模块里与演化无关的地方。
fn unrelated(base: &Release) -> Vec<SourceFile> {
    let edits = [
        (
            0,
            "fn tail()->i32 { 2 }",
            "fn tail()->i32 { 3 }\nfn extra()->i32 { tail() + 4 }",
        ),
        (1, "v + 1000", "v + 2000"),
        (2, "x + 1", "x + 2"),
    ];
    edited(&base.project_files().unwrap(), &edits)
}

// 合并结果同时有两侧的改动，演化一侧改过的声明沿用它在那一侧的来源。
fn check_merged(next: &Release, evolved: &Release, context: &str) {
    let [add, bonus, look] = total(evolved);
    let expected = [
        json!(add.as_i64().unwrap() + 1000),
        bonus,
        json!(look.as_i64().unwrap() + 1),
    ];
    assert_eq!(total(next), expected, "{context}");
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("shop::extra", &[])
            .unwrap(),
        7
    );
    let (now, then) = (origins(next), origins(evolved));
    for (name, origin) in then.iter().filter(|(name, _)| !name.contains("#derived")) {
        assert_eq!(now.get(name), Some(origin), "{context} {name}");
    }
}

// 每一种演化都与独立的修改双向合并。
#[test]
fn each_step_merges_with_unrelated_changes_in_both_directions() {
    let all = generations();
    for (at, (pair, step)) in all.windows(2).zip(steps()).enumerate() {
        let (base, evolved) = (&pair[0], &pair[1]);
        let draft = unrelated(base);
        let branch = reopened(&derive(base, &draft, &json!([])).unwrap());
        let files = evolved
            .merge_project(base, &draft)
            .unwrap_or_else(|why| panic!("{at}: {why}"));
        let forward = derive(evolved, &files, &json!([]));
        let forward = reopened(&forward.unwrap_or_else(|why| panic!("{at}: {why}")));
        check_merged(&forward, evolved, &format!("{at} 正向"));
        // 反过来把演化并入独立修改过的一侧。需要附加确认的草稿不能直接合并，由上面的方向完成。
        let files = evolved.project_files().unwrap();
        if step.extra != json!([]) {
            let error = branch.merge_project(base, &files).err().unwrap();
            assert!(
                error.contains("rule::tip") && error.contains("retarget"),
                "{at}: {error}"
            );
            continue;
        }
        let files = branch
            .merge_project(base, &files)
            .unwrap_or_else(|why| panic!("{at}: {why}"));
        assert_eq!(files, forward.project_files().unwrap(), "{at}");
        let backward = derive(&branch, &files, &json!([]));
        let backward = reopened(&backward.unwrap_or_else(|why| panic!("{at}: {why}")));
        assert_eq!(total(&backward), total(&forward), "{at}");
        let impact = branch.impact(&backward);
        assert_eq!(
            impact.get("renamed").cloned().unwrap_or_default(),
            step.renamed,
            "{at}"
        );
        assert_eq!(impact["reintroduced"], json!(step.reintroduced), "{at}");
    }
}

// 草稿可以来自任意一代。它没有见过后来的改名、签名和删除，合并后仍保留它们的来源。
#[test]
fn a_draft_from_any_generation_merges_into_the_last_one() {
    let all = generations();
    let last = all.last().unwrap();
    for (at, base) in all.iter().enumerate().take(all.len() - 1) {
        let files = last.merge_project(base, &unrelated(base));
        let files = files.unwrap_or_else(|why| panic!("{at}: {why}"));
        let next = derive(last, &files, &json!([]));
        let next = reopened(&next.unwrap_or_else(|why| panic!("{at}: {why}")));
        check_merged(&next, last, &at.to_string());
    }
    // 原文里只留着最近一次的旧名，隔着几次改名的整份原文不能当作第一代的草稿。
    let branch = reopened(&derive(&all[0], &unrelated(&all[0]), &json!([])).unwrap());
    let error = branch
        .merge_project(&all[0], &last.project_files().unwrap())
        .err()
        .unwrap();
    assert!(
        error.contains("冲突") && error.contains("was cost"),
        "{error}"
    );
}

// 改动了同一处的草稿要报告，不能合出双方都没有写过的程序。当前版和草稿的归档都不变。
#[test]
fn conflicting_drafts_are_reported_and_leave_the_current_release_usable() {
    let all = generations();
    let (base, last) = (&all[0], all.last().unwrap());
    let files = base.project_files().unwrap();
    let drafts = [
        // 仍在修改或使用另一侧删去、重写的函数。
        vec![(0, "fn unused()->i32 { 0 }", "fn unused()->i32 { 8 }")],
        vec![(0, "fn tail()->i32 { 2 }", "fn tail()->i32 { unused() }")],
        // 按旧签名写下的新调用。
        vec![(0, "fn tail()->i32 { 2 }", "fn tail()->i32 { price(2, 3) }")],
        // 新写的补丁指向改过名又改过签名的函数。
        vec![(
            1,
            "fn bonus",
            "patch more on shop.price { map(v) { v * 2 } }\nfn bonus",
        )],
        // 同一个旧字段的去处不同。
        vec![
            (0, "qty:i32=1", "units was qty:i32=1"),
            (0, "self.qty", "self.units"),
            (0, "order.qty", "order.units"),
        ],
        // 同一个函数改成别的名字。
        vec![
            (0, "fn rate()", "was rate fn grade()"),
            (0, "price(self.qty, rate())", "price(self.qty, grade())"),
            (1, "shop.rate()", "shop.grade()"),
        ],
    ];
    let archive = last.encode_project().unwrap();
    for edits in drafts {
        let draft = edited(&files, &edits);
        let branch = derive(base, &draft, &json!([]));
        let branch = reopened(&branch.unwrap_or_else(|why| panic!("{edits:?}: {why}")));
        for (current, draft) in [(last, draft), (&branch, last.project_files().unwrap())] {
            let merged = current.merge_project(base, &draft);
            let error = merged
                .and_then(|files| derive(current, &files, &json!([])))
                .err();
            let error = error.unwrap_or_else(|| panic!("{edits:?}"));
            assert!(!error.is_empty());
        }
    }
    assert_eq!(last.encode_project().unwrap(), archive);
    // 报告之后，当前版照常执行和继续编辑。
    let mut live = last.instantiate().unwrap();
    live.invoke("shop::add", &[json!(1)]).unwrap();
    let wrong = [
        json!([{"remove":"shop::level"}]),
        json!([{"rename":"shop::charge","to":"shop::level"}]),
        json!([{"signature":"shop::charge","declaration":"fn charge(count:i32)->i32"}]),
        json!([{"revise":"shop::charge","body":"{ missing }"}]),
        json!([{"remove":"shop::tail"}, {"revise":"shop::tail","body":"{ 1 }"}]),
    ];
    for edits in wrong {
        assert!(last.edit(&edits).is_err(), "{edits}");
        assert_eq!(live.current_release().unwrap().version(), last.version());
    }
    let next =
        last.edit(&json!([{"rename":"shop::tail","to":"shop::end"}, {"remove":"shop::apart"}]));
    let next = reopened(&next.unwrap());
    let plan = live
        .prepare_project(last, &next, Default::default())
        .unwrap();
    live.adopt(&plan).unwrap();
    assert_eq!(live.invoke("shop::end", &[]).unwrap(), 2);
    assert_eq!(live.invoke("shop::add", &[json!(1)]).unwrap(), 1060);
}
