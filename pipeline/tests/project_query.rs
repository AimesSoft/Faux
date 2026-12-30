//! 同一程序在两份不同文件上重开，内省和调试查询必须使用各自的工程修订。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const BASE: &str = "module counter : sim
struct Result { value:i32 }
var result:Result=default
fn step(n:i32)->i32 { result.value=n; result.value }";
const RULE: &str = "module growth : sim
use counter.Result
extend Result { sum:i32=7 }
fn scale(x:i32)->i32 { x*2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const CORRECTION: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x)+3 } }";

fn project() -> Release {
    let files = [
        ("counter.fox", BASE),
        ("growth.fox", RULE),
        ("bonus.fox", CORRECTION),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (path, text))| SourceFile {
        text: text.to_owned(),
        path: path.to_owned(),
        is_mod: i > 0,
    })
    .collect::<Vec<_>>();
    Release::compile_project(&files).unwrap()
}

fn relocated(base: &Release) -> Release {
    let mut files = base.project_files().unwrap();
    files[1].text = format!("// 复核\r\n{}", RULE.replace('\n', "\r\n"));
    files[1].path = "lib/费率.fox".into();
    let changed = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(changed.version(), base.version());
    assert_ne!(changed.project_revision(), base.project_revision());
    Release::decode_project(&changed.encode_project().unwrap()).unwrap()
}

fn snippet(release: &Release, location: &Value) -> String {
    let text = release
        .project_files()
        .unwrap()
        .into_iter()
        .find(|source| source.path == location["path"])
        .unwrap()
        .text;
    text[serde_json::from_value::<std::ops::Range<usize>>(location["range"].clone()).unwrap()]
        .into()
}

#[test]
fn same_program_distinct_locations_for_definitions_calls_members_and_frames() {
    let base = project();
    let moved = relocated(&base);
    for (r, path) in [(&base, "growth.fox"), (&moved, "lib/费率.fox")] {
        let revision = r.project_revision().unwrap();
        for name in [
            "",
            "growth::*",
            "growth::scale",
            "growth::wrap",
            "bonus::tip",
            "counter::Result.sum",
        ] {
            assert_eq!(r.inspect(name).unwrap()["projectRevision"], revision);
        }
        let scale = r.inspect("growth::scale").unwrap();
        assert_eq!(scale["projectSource"]["path"], path);
        assert_eq!(
            snippet(r, &scale["projectSource"]),
            "fn scale(x:i32)->i32 { x*2 }"
        );
        let usage = &scale["uses"][0]["projectSource"];
        assert_eq!(snippet(r, usage), "scale(next(n))");
        let tip = r.inspect("bonus::tip").unwrap();
        assert_eq!(tip["targetSource"], *usage);
        let field = r.inspect("counter::Result.sum").unwrap();
        assert_eq!(field["projectSource"]["path"], path);
        assert_eq!(snippet(r, &field["projectSource"]), "sum:i32=7");
        let full = r.inline_map("counter::step").unwrap();
        assert_eq!(full["projectRevision"], revision);
        let call = full["frames"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["region"] == "growth::scale")
            .unwrap();
        assert_eq!(call["caller"]["source"]["projectSource"], *usage);
        let script = serde_json::from_value(json!({"frames":0})).unwrap();
        let loaded = r.load(&script).unwrap();
        let selected = r
            .selected_frames(&loaded, "counter::step", "unknown", "test", None)
            .unwrap();
        assert_eq!(selected["projectRevision"], revision);
        let observed = r.observe("counter::step", &[json!(2)]).unwrap();
        let result = r
            .inspect_observed("counter::Result.value", &observed)
            .unwrap();
        assert_eq!(result["projectRevision"], revision);
        let writer = &result["writers"]["possible"][0]["projectSource"];
        assert_eq!(snippet(r, writer), "result.value=n");
        assert_eq!(
            result["writers"]["observed"]["writes"][0]["projectSource"],
            *writer
        );
        if path == "growth.fox" {
            assert!(
                moved
                    .inspect_observed("counter::Result.value", &observed)
                    .is_err()
            );
        }
    }
    let structured = moved.without_project();
    let info = structured.inspect("growth::scale").unwrap();
    assert!(info.get("projectRevision").is_none());
    assert!(info.get("projectSource").is_none());
    assert!(info["uses"][0].get("projectSource").is_none());
}

#[test]
fn preview_selectors_and_dependency_traces_are_bound_to_each_snapshot() {
    let base = relocated(&project());
    let edit = json!([{"revise":"growth::scale","body":"{ x*4 }"}]);
    let report = base.preview_report(&edit, "growth::scale").unwrap();
    let next = base.edit(&edit).unwrap();
    let before = base.project_revision().unwrap();
    let after = next.project_revision().unwrap();
    assert_eq!(report["projectRevision"], before);
    assert_eq!(report["targetProjectRevision"], after);
    assert_eq!(report["candidate"]["projectRevision"], after);
    assert_eq!(report["impact"]["baseProjectRevision"], before);
    assert_eq!(report["impact"]["targetProjectRevision"], after);
    let diff = &report["projectDiff"];
    assert_eq!(diff.as_array().unwrap().len(), 1);
    assert_eq!(diff[0]["before"], base.project_files().unwrap()[1].text);
    assert_eq!(diff[0]["after"], next.project_files().unwrap()[1].text);
    let traces = base
        .revision_locations(&next)
        .unwrap()
        .traces("growth::wrap", "growth::wrap");
    assert_eq!(traces.len(), 2);
    for trace in traces {
        let release = if trace["side"] == "before" {
            &base
        } else {
            &next
        };
        let site = &trace["links"][0]["sites"][0];
        assert_eq!(site["projectRevision"], release.project_revision().unwrap());
        assert_eq!(snippet(release, &site["projectSource"]), "scale(next(n))");
    }
    let mut split =
        json!([{"revise":"growth::wrap","body":"{ #two scale(next(n)) + #four scale(n) }"}]);
    let conflict = base.preview_report(&split, "").unwrap_err();
    assert_eq!(conflict["projectRevision"], before);
    let options = conflict["selectors"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|choice| choice["valid"] == true)
        .collect::<Vec<_>>();
    assert_eq!(options.len(), 2);
    for choice in options {
        split[0]["targets"] = choice["targets"].clone();
        let candidate = base.edit(&split).unwrap();
        assert_eq!(
            choice["projectRevision"],
            candidate.project_revision().unwrap()
        );
        assert_eq!(
            choice["projectSource"],
            candidate.inspect("bonus::tip").unwrap()["targetSource"]
        );
    }
}

#[test]
fn lexical_bindings_include_type_uses_and_shadowed_local_names() {
    let text = "module calc : sim
struct Amount { n:i32 }
fn read(a:Amount)->i32 { a.n }
fn call(a:Amount)->i32 {
    let val = read(a)
    let f = fn(a:Amount) { read(a)+val }
    f(a)
}";
    let release = Release::compile_project(&[SourceFile {
        path: "calc.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap();
    let restored = Release::decode_project(&release.encode_project().unwrap()).unwrap();
    let amount = restored.inspect("calc::Amount").unwrap();
    let names = amount["lexicalUses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|use_site| snippet(&restored, use_site))
        .collect::<Vec<_>>();
    assert_eq!(names, ["Amount"; 3]);
    let read = restored.inspect("calc::read").unwrap();
    for call in read["uses"].as_array().unwrap() {
        assert_eq!(snippet(&restored, &call["projectSource"]), "read(a)");
    }
    let refs = &restored.project_info().unwrap()["files"][0]["lexical"];
    let location = |v: &Value| snippet(&restored, &json!({"path":"calc.fox","range":v}));
    let mut bindings = refs
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| {
            if item["binder"].is_null() || location(&item["range"]) != "a" {
                return None;
            }
            assert_eq!(location(&item["binderRange"]), "a");
            Some((
                item["range"]["start"].as_u64().unwrap(),
                item["binderRange"]["start"].as_u64().unwrap(),
            ))
        })
        .collect::<Vec<_>>();
    bindings.sort();
    assert_eq!(bindings.len(), 4);
    let param = text.find("call(a:").unwrap() + 5;
    let local = text.find("fn(a:").unwrap() + 3;
    assert_eq!(bindings[1].1, param as u64);
    assert_eq!(bindings[2].1, local as u64);
    assert_eq!(bindings[3].1, param as u64);
}

#[test]
fn default_statement_and_order_ranges_follow_the_exact_declaration() {
    let base = "module t : sim
fn f(x:i32=if true { #pick: let k=2; k } else { 3 })->i32 { x }";
    let extra = "module m : sim
patch first on t.f { map(v) { v*3 } }
patch mid on t.f { order after first before optional extra.foo
    order before last
    map(v) { v+2 }
}
patch last on t.f { map(v) { v*4 } }";
    let files = [("t.fox", base), ("m.fox", extra)].map(|(path, text)| SourceFile {
        text: text.replace('\n', "\r\n"),
        path: path.into(),
        is_mod: path == "m.fox",
    });
    let release = Release::compile_project(&files).unwrap();
    let project = Release::decode_project(&release.encode_project().unwrap()).unwrap();
    let f = project.inspect("t::f").unwrap();
    let pick = f["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "pick")
        .unwrap();
    assert_eq!(snippet(&project, &pick["projectSource"]), "#pick: let k=2");
    let mid = project.inspect("m::mid").unwrap();
    let order = &mid["order"];
    assert_eq!(order[1]["bound"], false);
    for (i, text) in ["after first", "before optional extra.foo", "before last"]
        .iter()
        .enumerate()
    {
        let source = &order[i]["projectSource"];
        assert_eq!(snippet(&project, source), *text);
        if order[i]["bound"] == true {
            let target = project
                .inspect(order[i]["target"].as_str().unwrap())
                .unwrap();
            assert_eq!(target["uses"][0]["projectSource"], *source);
        }
    }
}
