use faux::SourceFile;
use faux_exec::reference::{FrameMeter, Session};
use faux_pipeline::release::{Change, Release};
use serde_json::{Value, json};

const BASE: &str = "module counter : sim\nfn step(n: i32) -> i32 { n + 1 }";
const A: &str = "module growth : sim
fn scale(x: i32) -> i32 { x * 2 }
patch wrap on counter.step { around(n) { scale(next(n)) } }";
const B: &str = "module bonus : sim
patch tip on growth.wrap at call scale { around(x) { next(x) + 3 } }";

fn source(text: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        text: text.into(),
        path: format!("/absent/{}.fox", text.split_whitespace().nth(1).unwrap()),
        is_mod,
    }
}

fn restored(release: Release) -> Release {
    let version = release.version().to_owned();
    let data = release.encode().unwrap();
    assert!(!data.contains("module counter : sim"));
    drop(release);
    let decoded = Release::decode(&data).unwrap();
    assert_eq!(version, decoded.version());
    assert_eq!(data, decoded.encode().unwrap());
    decoded
}

fn run(release: &Release, name: &str, n: i32) -> i32 {
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let program = release.load(&script).unwrap().program;
    let mut session = Session::new(&program).unwrap();
    let result = session
        .root_values(
            name,
            &[json!(n)],
            0,
            false,
            FrameMeter {
                budget: 100000,
                fuel: 100000,
            },
        )
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_value(result).unwrap()
}

fn base() -> Release {
    Release::compile(&[source(BASE, false)]).unwrap()
}

#[test]
fn independently_published_changes_share_one_base_and_explicit_order() {
    let base = restored(base());
    let wrap = base.change(&json!([{"add":A}])).unwrap();
    let add = base.change(&json!([{
        "add":"module tip : sim; patch bump on counter.step { around(n) { next(n) + 3 } }"
    }])).unwrap();
    let first = restored(base.derive_batch(&[wrap.clone(), add.clone()]).unwrap());
    let second = restored(base.derive_batch(&[add.clone(), wrap.clone()]).unwrap());
    assert_eq!(run(&first, "counter::step", 1), 10);
    assert_eq!(run(&second, "counter::step", 1), 7);
    assert_eq!(first.remove(&["tip", "growth"]).unwrap().version(), base.version());
    assert!(base.derive_batch(&[]).is_err());
    assert!(base.derive_batch(&[wrap.clone(), wrap.clone()]).is_err());
    let later = first.change(&json!([{"remove":"tip"}])).unwrap();
    assert!(base.derive_batch(&[wrap, later]).is_err());
    let empty = serde_json::from_value(json!({"base":base.version(),"edits":[]})).unwrap();
    assert!(base.derive_batch(&[add, empty]).is_err());
    assert_eq!(run(&base, "counter::step", 1), 2);
}

#[test]
fn republish_then_address_an_expression_introduced_by_the_second_author() {
    let p0 = restored(base());
    assert_eq!(run(&p0, "counter::step", 1), 2);
    let pa = restored(p0.append(&[source(A, true)]).unwrap());
    assert_eq!(run(&pa, "counter::step", 1), 4);
    let uses = pa.inspect("growth::scale").unwrap();
    assert_eq!(uses["uses"][0]["owner"], "growth::wrap");
    let anchor = uses["uses"][0]["key"].clone();
    let pab = restored(pa.append(&[source(B, true)]).unwrap());
    assert_eq!(run(&pab, "counter::step", 1), 7);
    assert_eq!(run(&pab, "growth::scale", 2), 4);
    let report = pab.inspect("growth::wrap").unwrap();
    assert_eq!(report["layers"][0]["key"], anchor);
    assert_eq!(report["layers"][0]["id"], "bonus::tip");
    assert_eq!(
        pa.inspect("growth::wrap").unwrap()["origin"],
        report["origin"]
    );
    let tip = pab.inspect("bonus::tip").unwrap();
    let literal = tip["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["op"]["lit"]["v"] == 3)
        .unwrap();
    let pabc=restored(pab.edit(&json!([{"patch":"third::revise", "target":"bonus::tip", "key":literal["key"],"op":"replace","value":8}])).unwrap());
    assert_eq!(run(&pabc, "counter::step", 1), 12);
    assert_eq!(run(&pab, "counter::step", 1), 7);
    assert_eq!(
        pab.impact(&pabc)["affected"],
        json!([
            "bonus::tip",
            "counter::step",
            "growth::wrap",
            "third::revise"
        ])
    );
}

#[test]
fn structural_edits_are_rechecked_and_ordered_against_the_exact_base() {
    let p0 = base();
    let (_, ast) = faux::parse_sources(&[source(A, true)])
        .unwrap()
        .pop()
        .unwrap();
    let pa = p0.edit(&json!([{"module":ast}])).unwrap();
    let query = pa.inspect("growth::scale").unwrap();
    let edits = json!([{"patch":"bonus::tip","target":"growth::wrap","key":query["uses"][0]["key"], "op":"add","value":3}]);
    let change: Change =
        serde_json::from_str(&serde_json::to_string(&pa.change(&edits).unwrap()).unwrap()).unwrap();
    let pab = restored(pa.derive(&change).unwrap());
    assert_eq!(run(&pab, "counter::step", 1), 7);
    let again = restored(pa.clone()).derive(&change).unwrap();
    assert_eq!(again.version(), pab.version());
    assert!(again.derive(&change).is_err());
    assert!(pab.edit(&edits).is_err());
    let other = p0
        .append(&[source(&A.replace("x * 2", "x * 8"), true)])
        .unwrap();
    assert!(other.derive(&change).is_err());
    assert!(
        pa.edit(
            &json!([{"patch":"bad::bad","target":"growth::scale","op":"replace","value":false}])
        )
        .is_err()
    );
    assert!(pa.edit(&json!([{"patch":"bad::bad","target":"growth::wrap","key":"not-a-node","op":"replace","value":0}])).is_err());
    assert_eq!(run(&pa, "counter::step", 1), 4);
}

#[test]
fn dependent_removal_or_silent_rebinding_rejected_as_one_change() {
    let p0 = base();
    let pab = p0.append(&[source(A, true), source(B, true)]).unwrap();
    assert!(pab.remove(&["growth"]).err().unwrap().contains("bonus"));
    assert!(
        pab.edit(&json!([{"remove":"growth"},{"add":A.replace("x * 2","x * 4")}]))
            .is_err()
    );
    assert_eq!(
        pab.remove(&["bonus", "growth"]).unwrap().version(),
        p0.version()
    );
    let mut archive: Value = serde_json::from_str(&pab.encode().unwrap()).unwrap();
    archive["modules"][2]["patches"][0]["target"]["key"] = json!("wrong");
    assert!(Release::decode(&archive.to_string()).is_err());
    assert_eq!(run(&pab, "counter::step", 1), 7);
}

#[test]
fn a_structured_call_replacement_preserves_argument_side_effects() {
    let code = "module order : sim
var count: i32 = 0
fn touch(n: i32) -> i32 { count += n\n count }
fn op(n: i32) -> i32 { n + 1 }
fn value(n: i32) -> i32 { let x = #site op(touch(n))\n x + count }";
    let p0 = Release::compile(&[source(code, false)]).unwrap();
    for (anchor, expected) in [("site", 6), ("site$expr", 5)] {
        let patched=restored(p0.edit(&json!([{"patch":"test::select","target":"order::value","key":anchor,"op":"replace","value":5}])).unwrap());
        assert_eq!(run(&patched, "order::value", 1), expected);
    }
}

#[test]
fn cli_edits_without_the_project_files() {
    use std::{fs, process::Command};
    let dir = std::env::temp_dir().join(format!("release-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_faux-pipeline"))
            .current_dir(&dir)
            .arg("release")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    for (file, code) in [("base.fox", BASE), ("a.fox", A), ("b.fox", B)] {
        fs::write(dir.join(file), code).unwrap();
    }
    run(&["pack", "p", "base.fox"]);
    fs::remove_file(dir.join("base.fox")).unwrap();
    run(&["append", "p", "pa", "a.fox"]);
    fs::remove_file(dir.join("a.fox")).unwrap();
    run(&["append", "pa", "pab", "b.fox"]);
    fs::remove_file(dir.join("b.fox")).unwrap();
    assert_eq!(run(&["reference", "pab", "counter::step", "[1]"]), "7\n");
    let bonus: Value = serde_json::from_str(&run(&["inspect", "pab", "bonus::tip"])).unwrap();
    let anchor = bonus["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["op"]["lit"]["v"] == 3)
        .unwrap();
    let edits = json!([{"patch":"third::update","target":"bonus::tip","key":anchor["key"],"op":"replace","value":5}]);
    fs::write(dir.join("edits"), edits.to_string()).unwrap();
    run(&["change", "pab", "delta", "edits"]);
    run(&["derive", "pab", "pabc", "delta"]);
    assert_eq!(run(&["reference", "pabc", "counter::step", "[1]"]), "9\n");
    let impact: Value = serde_json::from_str(&run(&["impact", "pab", "pabc"])).unwrap();
    assert!(
        impact["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("counter::step"))
    );
    run(&["remove", "pabc", "restored", "growth", "bonus", "third"]);
    assert_eq!(
        fs::read(dir.join("p")).unwrap(),
        fs::read(dir.join("restored")).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn inline_frames_point_to_the_woven_clause_and_original_call() {
    let release = base().append(&[source(A, true), source(B, true)]).unwrap();
    let map = release.inline_map("counter::step").unwrap();
    assert_eq!(map["version"], release.version());
    let frames = map["frames"].as_array().unwrap();
    let scale = frames
        .iter()
        .find(|frame| frame["region"] == "growth::scale")
        .unwrap_or_else(|| panic!("{map}"));
    let call = &scale["caller"]["source"];
    assert_eq!(call["owner"], "growth::wrap");
    assert_eq!(
        call["origin"],
        release.inspect("growth::wrap").unwrap()["origin"]
    );
    assert_eq!(call["layers"][0]["id"], "bonus::tip");
    assert_eq!(call["key"], call["layers"][0]["target"]["key"]);
    assert_eq!(call["clause"]["target"]["decl"]["name"], "step");
    let tip = frames
        .iter()
        .flat_map(|f| f["sites"].as_array().unwrap())
        .find(|item| item["owner"] == "bonus::tip")
        .unwrap();
    assert_eq!(tip["clause"]["target"]["decl"]["name"], "wrap");
    assert_eq!(tip["origin"]["module"], "bonus");
}

#[test]
fn same_package_edits_have_distinct_nodes_and_preserve_advice_order() {
    let release = base();
    let edits = json!([
        {"patch":"adjust::first","target":"counter::step","op":"scale","value":3},
        {"patch":"adjust::second","target":"counter::step","op":"add","value":5}
    ]);
    let next = restored(release.edit(&edits).unwrap());
    assert_eq!(next.modules().len(), 2);
    assert_eq!(run(&next, "counter::step", 1), 21);
    let second = next.inspect("adjust::second").unwrap();
    let value = second["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["op"]["lit"]["v"] == 5)
        .unwrap();
    let third = next.edit(&json!([{"patch":"final::correct", "target":"adjust::second","key":value["key"],"op":"replace","value":2}])).unwrap();
    assert_eq!(run(&third, "counter::step", 1), 12);
    let repeat = json!([edits[0], edits[0]]);
    assert!(release.edit(&repeat).is_err());
    assert_eq!(run(&release, "counter::step", 1), 2);
}

#[test]
fn select_an_expression_of_a_derived_function_by_its_reported_identity() {
    let code = "module closure : sim
fn apply(n:i32) -> i32 { let f = fn(x:i32) { x + 1 }; f(n) }";
    let release = Release::compile(&[source(code, false)]).unwrap();
    let all = release.inspect("").unwrap();
    let target = all["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|name| name.as_str().filter(|name| name.contains("#derived")))
        .unwrap();
    let closure = release.inspect(target).unwrap();
    let literal = closure["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["op"]["lit"]["v"] == 1)
        .unwrap();
    let revised = restored(release.edit(&json!([{"patch":"extension::adjust", "target":target, "key":literal["key"],"op":"replace","value":5}])).unwrap());
    assert_eq!(run(&revised, "closure::apply", 2), 7);
    assert_eq!(run(&release, "closure::apply", 2), 3);
}

#[test]
fn one_change_can_name_a_new_function_and_a_new_clause_in_either_order() {
    let base = base();
    let code = A.replace("scale(next(n))", "#callsite scale(next(n))");
    let (_, module) = faux::parse_sources(&[source(&code, true)])
        .unwrap()
        .pop()
        .unwrap();
    for add in [json!({"module":module}), json!({"add":code})] {
        let mut edits = json!([
            {"patch":"bonus::tip","target":"growth::wrap","key":"callsite","op":"replace","value":8},
            add,
            {"patch":"bonus::scale","target":"growth::scale","op":"replace","value":4},
        ]);
        for _ in 0..2 {
            let change = base.change(&edits).unwrap();
            let next = restored(restored(base.clone()).derive(&change).unwrap());
            assert_eq!(run(&next, "growth::scale", 4), 4);
            assert_eq!(run(&next, "counter::step", 1), 8);
            let revised = next
                .edit(&json!([{"revise":"bonus::tip","body":"{ arg0 + 10 }"}]))
                .unwrap();
            assert_eq!(run(&restored(revised), "counter::step", 1), 12);
            edits.as_array_mut().unwrap().reverse();
        }
        edits[0]["value"] = json!(false);
        assert!(base.edit(&edits).is_err());
    }
    assert_eq!(run(&base, "counter::step", 1), 2);
}

#[test]
fn a_batch_interleaves_source_and_structured_clauses_in_one_package() {
    let code = "module adjust : sim
patch second on counter.step { around(n) { next(n)+5 } }";
    let edits = json!([
        {"patch":"adjust::first","target":"counter::step","op":"scale","value":3},
        {"add":code},
        {"patch":"adjust::third","target":"counter::step","op":"add","value":7}
    ]);
    let next = restored(base().edit(&edits).unwrap());
    assert_eq!(next.modules().len(), 2);
    assert_eq!(run(&next, "counter::step", 1), (2 + 7 + 5) * 3);
    let layers = next.inspect("counter::step").unwrap()["layers"].clone();
    assert_eq!(layers[0]["id"], "adjust::first");
    assert_eq!(layers[1]["id"], "adjust::second");
    assert_eq!(layers[2]["id"], "adjust::third");
    assert!(base().edit(&json!([{"add":code},{"add":code}])).is_err());
}

#[test]
fn select_a_new_label_in_a_revised_body_in_the_same_change() {
    let base = base();
    let next = restored(
        base.edit(&json!([
            {"patch":"bonus::tip","target":"counter::step","key":"e995","op":"replace","value":9},
            {"revise":"counter::step","body":"{ #e995 math.plus(n) }"},
            {"add":"module math : sim\nfn plus(n:i32) -> i32 { n+3 }"}
        ]))
        .unwrap(),
    );
    assert_eq!(run(&next, "counter::step", 1), 9);
    assert_eq!(run(&next, "math::plus", 1), 4);
}

#[test]
fn revision_paths_follow_added_and_removed_layers_and_keep_distinct_origins() {
    let initial = base();
    let a = restored(initial.append(&[source(A, true)]).unwrap());
    let b = restored(a.append(&[source(B, true)]).unwrap());
    let name = "growth::scale";
    let revised = restored(b.edit(&json!([{"revise":name,"body":"{ x*4 }"}])).unwrap());
    let diff = b.revision_diff(&revised).unwrap();
    let record = &diff.revisions[name];
    for (side, program) in [("before", &b), ("after", &revised)] {
        let inspected = program.inspect(name).unwrap();
        assert_eq!(record[side]["origin"], inspected["origin"]);
        assert_eq!(record[side]["revision"], inspected["revision"]);
    }
    assert_eq!(record["after"]["origin"], record["before"]["origin"]);
    assert_ne!(record["after"]["revision"], record["before"]["revision"]);
    assert!(diff.paths("counter::step").contains(&vec![
        "counter::step".to_string(),
        "growth::wrap".to_string(),
        name.to_string(),
    ]));
    for (left, right, missing) in [(&b, &a, "after"), (&a, &b, "before")] {
        let diff = left.revision_diff(right).unwrap();
        assert!(diff.revisions["bonus::tip"][missing].is_null());
        assert!(diff.paths("counter::step").contains(&vec![
            "counter::step".to_string(),
            "growth::wrap".to_string(),
            "bonus::tip".to_string(),
        ]));
    }
    let rebuilt = initial
        .append(&[source(&A.replace("x * 2", "x * 4"), true)])
        .unwrap();
    let diff = a.revision_diff(&rebuilt).unwrap();
    assert_ne!(
        diff.revisions[name]["before"]["origin"],
        diff.revisions[name]["after"]["origin"]
    );
    assert!(a.revision_diff(&a).unwrap().revisions.is_empty());
}

#[test]
fn revision_paths_do_not_mix_edges_from_two_different_versions() {
    let initial = Release::compile(&[source(
        "module chain : sim
fn old()->i32 { 1 }
fn bridge()->i32 { 2 }
fn top()->i32 { bridge() }",
        false,
    )])
    .unwrap();
    let new = initial
        .edit(&json!([
            {"revise":"chain::old","body":"{ 9 }"},
            {"revise":"chain::bridge","body":"{ old() }"},
            {"revise":"chain::top","body":"{ 4 }"}
        ]))
        .unwrap();
    let diff = initial.revision_diff(&new).unwrap();
    let deps = diff.paths("chain::top");
    assert!(deps.iter().any(|p| p.last().unwrap() == "chain::bridge"));
    assert!(!deps.iter().any(|p| p.last().unwrap() == "chain::old"));
}

#[test]
fn wide_replacement_is_editable_executable_and_republishable() {
    let names: Vec<_> = (0..33).map(|i| format!("v{i}")).collect();
    let params = names.iter().map(|name| format!("{name}:i32")).collect::<Vec<_>>().join(",");
    let file = source(&format!("module inputs : sim\nfn wide({params})->i32 {{ 0 }}"), false);
    let base = restored(Release::compile(&[file]).unwrap());
    let edit = format!(
        "module change : sim\npatch sum on inputs.wide {{ replace({}) {{ {} }} }}",
        names.join(","), names.join(" + ")
    );
    let next = restored(base.edit(&json!([{"add": edit}])).unwrap());
    let args: Vec<_> = (0..33).map(|i| json!(i)).collect();
    let result = |p: &Release| json!(p.observe("inputs::wide", &args).unwrap())["result"].clone();
    assert_eq!(result(&base), 0);
    assert_eq!(result(&next), 528);
}

#[test]
fn merging_bound_changes_preserves_targets_and_dependencies_of_new_modules() {
    let text = "module counter : sim
fn f(n:i32)->i32 {n+1}
fn g(n:i32)->i32 {n+51}
fn step(n:i32)->i32 {#spot f(n)}";
    let base = restored(Release::compile(&[source(text, false)]).unwrap());
    let tip=base.change(&json!([{"patch":"bonus::tip","target":"counter::step","key":"spot","op":"add","value":3}])).unwrap();
    let call = base.change(&json!([{"add":"module bonus : sim\npatch tip on counter.step at #spot {around(x){next(x)+3}}"}])).unwrap();
    let later = base
        .change(&json!([{"add":"module bonus : sim\nfn use_f(n:i32)->i32{counter.f(n)+3}"}]))
        .unwrap();
    let boundary = base
        .change(&json!([{"patch":"bonus::tip","target":"counter::f","op":"add","value":3}]))
        .unwrap();
    let swap = base
        .change(&json!([{"remove":"counter"},{"add":text.replace("n+1","n+51")}]))
        .unwrap();
    let revise = base
        .change(&json!([{"revise":"counter::step","body":"{ #spot g(n) }"}]))
        .unwrap();
    let adjusted = base
        .change(&json!([{"revise":"counter::step","body":"{ #spot f(n+1) }"}]))
        .unwrap();
    for (change, name) in [
        (&tip, "counter::step"),
        (&call, "counter::step"),
        (&later, "bonus::use_f"),
        (&boundary, "counter::step"),
    ] {
        let published = restored(base.derive(change).unwrap());
        assert_eq!(run(&published, name, 1), 5);
        for pair in [
            [change.clone(), swap.clone()],
            [swap.clone(), change.clone()],
        ] {
            let why = base.preview_batch(&pair).err().unwrap();
            assert!(why.contains("bonus") && why.contains("counter"), "{why}");
        }
    }
    for change in [tip, call] {
        for pair in [
            [change.clone(), revise.clone()],
            [revise.clone(), change.clone()],
        ] {
            let why = base.preview_batch(&pair).err().unwrap();
            assert!(why.contains("bonus::tip") && why.contains("spot"), "{why}");
        }
        let (ordered, next) = base.preview_batch(&[change, adjusted.clone()]).unwrap();
        assert_eq!(run(&restored(next), "counter::step", 1), 6);
        assert_eq!(
            run(
                &restored(base.derive(&ordered).unwrap()),
                "counter::step",
                1
            ),
            6
        );
    }
    assert_eq!(run(&base, "counter::step", 1), 2);
}
