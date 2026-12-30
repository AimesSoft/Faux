use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

const HOST: &str = "module inventory : sim
struct Item { cost:i32 = 2, key:i32 }
var saved:Item=Item{ key:1 }
fn fresh()->Item { Item{ key:2 } }
fn rate()->i32 { 4 }
enum Grade { Base, Plus(i32) }
fn show(g:Grade)->i32 { match g { Grade.Base => 0, Grade.Plus(n) => n } }
fn get(n:i32)->Grade { Grade.Plus(n) }
fn sample(n:i32)->i32 { show(get(n)) }";
const EXT: &str = "module extras : sim
use inventory.*
extend Item { margin:i32 = 7 }
extend Grade { Beta(x:i32) else Grade.Plus(x+3) }
patch supply on get { replace(n) { Grade.Beta(n) } }
fn read()->i32 { fresh().margin }";

fn restore(release: Release) -> Release {
    let encoded = release.encode().unwrap();
    drop(release);
    let recovered = Release::decode(&encoded).unwrap();
    assert_eq!(encoded, recovered.encode().unwrap());
    recovered
}
fn initial() -> Release {
    let base = Release::compile(&[SourceFile {
        path: "absent/inventory.fox".into(),
        text: HOST.into(),
        is_mod: false,
    }])
    .unwrap();
    restore(base.edit(&json!([{"add":EXT}])).unwrap())
}
fn value(program: &Release, name: &str, args: &[Value]) -> Value {
    serde_json::to_value(program.observe(name, args).unwrap()).unwrap()["result"].clone()
}

#[test]
fn declared_and_extension_defaults_have_revisable_bodies_without_reintroducing_their_owners() {
    let program = initial();
    assert_eq!(
        value(&program, "inventory::fresh", &[]),
        json!({"key":2,"cost":2,"margin":7})
    );
    let cost = program.inspect("inventory::Item.cost").unwrap();
    assert!(!cost["editableBody"].is_null());
    let edits = json!([
        {"revise":"inventory::Item.cost","body":"{ rate() + 6 }"},
        {"revise":"inventory::Item.margin","body":cost["editableBody"]}
    ]);
    let next = restore(program.derive(&program.change(&edits).unwrap()).unwrap());
    assert_eq!(
        value(&next, "inventory::fresh", &[]),
        json!({"key":2,"cost":10,"margin":2})
    );
    Migration::default()
        .validate_origins(&program, &next)
        .unwrap();
    for name in [
        "inventory::Item",
        "inventory::Item.cost",
        "inventory::Item.margin",
        "inventory::saved",
        "extras::supply",
    ] {
        let old = program.inspect(name).unwrap();
        let new = next.inspect(name).unwrap();
        assert_eq!(old["origin"], new["origin"], "{name}");
        assert_eq!(old["editableBody"], new["introducedBody"], "{name}");
    }
    assert!(
        next.inspect("inventory::rate").unwrap()["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["owner"] == "inventory::Item.cost")
    );
    let info = next.inspect("inventory::Item.cost").unwrap();
    assert!(info["sites"].as_array().unwrap().iter().any(|site| {
        site["references"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::rate"))
    }));
    let again = restore(
        next.edit(&json!([{"revise":"inventory::Item.cost","body":"{ rate() * 5 }"}]))
            .unwrap(),
    );
    assert_ne!(
        again.inspect("inventory::Item.cost").unwrap()["revision"],
        info["revision"]
    );
    let impact = next.impact(&again);
    assert_eq!(
        impact["members"]["changed"],
        json!(["inventory::Item.cost"])
    );
    assert!(
        impact["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::fresh"))
    );
    assert_eq!(value(&again, "inventory::fresh", &[])["cost"], 20);
    assert!(
        again
            .edit(&json!([{"revise":"inventory::Item.cost","body":"{ rate() * 5 }"}]))
            .is_err()
    );
    for (name, body) in [
        ("inventory::Item.margin", "{ true }"),
        ("inventory::Item.cost", "{ saved.cost }"),
        ("inventory::Item.key", "{ true }"),
        ("inventory::Item.cost", "{ yield; 12 }"),
    ] {
        assert!(
            program.edit(&json!([{"revise":name,"body":body}])).is_err(),
            "{name}: {body}"
        );
    }
}

#[test]
fn revising_a_variant_fallback_rebinds_payload_rechecks_exits_and_republishes() {
    let program = initial();
    let name = "inventory::Grade.Beta";
    assert_eq!(value(&program, "inventory::sample", &[json!(5)]), 8);
    let old = program.inspect(name).unwrap();
    let next=restore(program.edit(&json!([{"revise":name,"body":"{ if x == 0 { Grade.Base } else { Grade.Plus(x * 2) } }"}])).unwrap());
    assert_eq!(value(&next, "inventory::sample", &[json!(5)]), 10);
    assert_eq!(value(&next, "inventory::sample", &[json!(0)]), 0);
    assert!(
        next.inspect("inventory::Grade.Plus").unwrap()["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["owner"] == name)
    );
    let new = next.inspect(name).unwrap();
    assert_eq!(new["origin"], old["origin"]);
    assert_eq!(new["introducedBody"], old["editableBody"]);
    assert_ne!(new["revision"], old["revision"]);
    assert!(new["sites"].as_array().unwrap().iter().any(|site| {
        site["references"]
            .as_array()
            .unwrap()
            .contains(&json!("inventory::Grade.Plus"))
    }));
    for body in [
        "{ Grade.Beta(x) }",
        "{ Grade.Plus(y) }",
        "{ Grade.Plus(saved.cost) }",
        "{ if x==0 { Grade.Base } else { get(x) } }",
    ] {
        assert!(
            next.edit(&json!([{"revise":name,"body":body}])).is_err(),
            "{body}"
        );
    }
    let restored = restore(
        next.edit(&json!([{"revise":name,"body":new["introducedBody"]}]))
            .unwrap(),
    );
    assert_eq!(value(&restored, "inventory::sample", &[json!(5)]), 8);
}

#[test]
fn a_default_or_fallback_can_retain_and_edit_its_own_nested_closure() {
    let host = format!("{HOST}\nfn eval(f:fn(i32)->i32)->i32 {{ f(4) }}");
    let initial = Release::compile(&[SourceFile {
        path: "absent/item.fox".into(),
        text: host,
        is_mod: false,
    }])
    .unwrap();
    let original = restore(initial.edit(&json!([{"add":EXT}])).unwrap());
    for (member, source, entry, result, changed) in [
        (
            "inventory::Item.cost",
            "{ eval(fn(n:i32){ n+1 }) }",
            "inventory::fresh",
            5,
            8,
        ),
        (
            "inventory::Item.margin",
            "{ eval(fn(n:i32){ n+1 }) }",
            "inventory::fresh",
            5,
            8,
        ),
        (
            "inventory::Grade.Beta",
            "{ Grade.Plus(eval(fn(n:i32){ n+x+1 })) }",
            "inventory::sample",
            9,
            8,
        ),
    ] {
        let release = restore(
            original
                .edit(&json!([{"revise":member,"body":source}]))
                .unwrap(),
        );
        let current = release.inspect(member).unwrap();
        let nested = current["anonymous"][0]
            .as_str()
            .unwrap_or_else(|| panic!("{member} has no editable closure: {current}"));
        let query = release.inspect(nested).unwrap();
        assert_eq!(query["origin"]["owner"], member);
        assert!(query["editableBody"].is_object());
        let update = json!({"revise":nested,"body":"{ n*2 }"});
        assert!(
            release
                .edit(&json!([update,{"revise":member,"body":current["introducedBody"]}]))
                .is_err()
        );
        let next = restore(release.edit(&json!([update])).unwrap());
        let read = |program: &Release| {
            if member.ends_with(".Beta") {
                value(program, entry, &[json!(4)])
            } else {
                value(program, entry, &[])[member.rsplit_once('.').unwrap().1].clone()
            }
        };
        assert_eq!(read(&release), result);
        assert_eq!(read(&next), changed);
        let revised = next.inspect(nested).unwrap();
        assert_eq!(query["origin"], revised["origin"]);
        assert_eq!(query["editableBody"], revised["introducedBody"]);
        let back = restore(
            next.edit(&json!([{"revise":nested,"body":revised["introducedBody"]}]))
                .unwrap(),
        );
        assert_eq!(read(&back), result);
    }
}

#[test]
fn a_field_default_exposes_a_single_editable_call_site_in_its_own_scope() {
    let host = "module quote : sim
fn rate(n:i32)->i32 {n+1}
struct Item {cost:i32=rate(1)}
fn fresh()->i32{Item{}.cost}";
    let extra = "module extras : sim
use quote.*
extend Item {margin:i32=rate(4)}
fn total()->i32 {fresh()*10+Item{}.margin}";
    let src = |text: &str| SourceFile {
        path: format!("absent/{}.fox", text.split_whitespace().nth(1).unwrap()),
        text: text.to_string(),
        is_mod: text != host,
    };
    let base = restore(Release::compile(&[src(host), src(extra)]).unwrap());
    let info = base.inspect("quote::rate").unwrap();
    let uses = info["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 2, "{uses:?}");
    for (member, expected) in [("cost", 55), ("margin", 28)] {
        let owner = format!("quote::Item.{member}");
        let site = uses.iter().find(|site| site["owner"] == owner).unwrap();
        let update = json!([{"patch":"bonus::tip","target":site["owner"],"key":site["key"],"op":"add","value":3}]);
        let revised = restore(base.edit(&update).unwrap());
        assert_eq!(
            revised.inspect(&owner).unwrap()["layers"][0]["id"],
            "bonus::tip"
        );
        assert_eq!(value(&revised, "extras::total", &[]), expected);
        assert_eq!(value(&revised, "quote::rate", &[json!(1)]), 2);
        let mut changed = json!([{"revise":owner,"body":"{ #shift rate(7) }"}]);
        let report = revised.preview_with_conflicts(&changed).err().unwrap();
        let proposal = &report["selectors"][0];
        assert_eq!(proposal["target"], owner, "{report}");
        assert_eq!(proposal["candidates"][0]["valid"], true, "{report}");
        changed[0]["targets"] = proposal["candidates"][0]["targets"].clone();
        let rebound = restore(revised.edit(&changed).unwrap());
        assert_eq!(
            value(&rebound, "extras::total", &[]),
            if member == "cost" { 115 } else { 31 }
        );
        let later = restore(
            revised
                .edit(
                    &json!([{"patch":"later::twice","target":"bonus::tip","op":"scale","value":2}]),
                )
                .unwrap(),
        );
        assert_eq!(
            value(&later, "extras::total", &[]),
            if member == "cost" { 105 } else { 36 }
        );
        assert!(later.remove(&["bonus"]).is_err());
        assert_eq!(
            later.remove(&["bonus", "later"]).unwrap().version(),
            base.version()
        );
        let change = format!(
            "module bonus : sim\npatch tip on quote.Item.{member} at call rate {{around(n){{next(n)+3}}}}"
        );
        let inputs = [src(host), src(extra), src(&change)];
        let mut direct = faux::run::Session::new(faux::build(&inputs).unwrap().code, &[]).unwrap();
        assert_eq!(
            direct.call("extras::total", vec![]).unwrap(),
            faux::code::Value::Int(expected.into())
        );
        assert_eq!(
            value(
                &restore(Release::compile(&inputs).unwrap()),
                "extras::total",
                &[]
            ),
            expected
        );
    }
}

#[test]
fn a_nested_callback_in_a_default_keeps_its_identity_after_weaving() {
    let host = "module quote : sim
fn rate(n:i32)->i32 {n+1}
fn eval(f:fn(i32)->i32)->i32{ f(1) }
struct Item {cost:i32=eval(fn(n:i32){#inner rate(n)}),tax:i32=4}
var seen:i32=0
fn fresh()->i32{Item{}.cost+Item{}.tax}";
    let base = restore(
        Release::compile(&[SourceFile {
            path: "absent/quote.fox".into(),
            text: host.into(),
            is_mod: false,
        }])
        .unwrap(),
    );
    let usage = &base.inspect("quote::rate").unwrap()["uses"][0];
    let id = usage["owner"].as_str().unwrap();
    let before = base.inspect(id).unwrap();
    let edited = restore(
        base.edit(&json!([
            {"patch":"bonus::fee","target":"quote::Item.tax","op":"add","value":2},
            {"patch":"bonus::tip","target":id,"key":usage["key"],"op":"add","value":3}
        ]))
        .unwrap(),
    );
    assert_eq!(value(&edited, "quote::fresh", &[]), 11);
    assert_eq!(edited.inspect(id).unwrap()["origin"], before["origin"]);
    assert_eq!(edited.remove(&["bonus"]).unwrap().version(), base.version());
    for body in ["quote.seen+=1; next(x)", "yield; next(x)"] {
        let invalid = format!(
            "module bad : sim\npatch bad on quote.Item.cost at call eval {{around(x){{{body}}}}}"
        );
        assert!(base.edit(&json!([{"add":invalid}])).is_err());
    }
}

#[test]
fn a_variant_fallback_exposes_calls_within_the_named_payload() {
    let src = |text: String| SourceFile {
        path: "absent/inventory.fox".into(),
        text,
        is_mod: false,
    };
    let host = format!("{HOST}\nfn level(n:i32)->i32 {{n+1}}");
    let extra = EXT.replace("x+3", "level(x)");
    let base = restore(
        Release::compile(&[src(host)])
            .unwrap()
            .edit(&json!([{"add":extra}]))
            .unwrap(),
    );
    let info = base.inspect("inventory::level").unwrap();
    let uses = info["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 1, "{uses:?}");
    let site = &uses[0];
    let owner = "inventory::Grade.Beta";
    assert_eq!(site["owner"], owner);
    let update = json!([{"patch":"bonus::tip","target":site["owner"],"key":site["key"],"op":"add","value":3}]);
    let revised = restore(base.edit(&update).unwrap());
    assert_eq!(
        revised.inspect(owner).unwrap()["layers"][0]["id"],
        "bonus::tip"
    );
    assert_eq!(value(&revised, "inventory::sample", &[json!(5)]), 9);
    assert_eq!(value(&revised, "inventory::level", &[json!(5)]), 6);
    let mut retarget = json!([{"revise":owner,"body":"{ Grade.Plus(#shift level(x+4)) }"}]);
    let report = revised.preview_with_conflicts(&retarget).err().unwrap();
    let selector = &report["selectors"][0];
    assert_eq!(selector["target"], owner, "{report}");
    let selected = selector["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["key"] == "shift")
        .unwrap();
    assert_eq!(selected["valid"], true, "{report}");
    retarget[0]["targets"] = selected["targets"].clone();
    let next = restore(revised.edit(&retarget).unwrap());
    assert_eq!(value(&next, "inventory::sample", &[json!(5)]), 13);
    assert!(revised.remove(&["extras"]).is_err());
    assert_eq!(
        revised.remove(&["bonus"]).unwrap().version(),
        base.version()
    );
}

#[test]
fn fallback_changes_must_still_construct_earlier_tags_and_remain_pure() {
    let host = format!("{HOST}\nfn level(n:i32)->i32 {{n+1}}");
    let extra = EXT.replace("Grade.Plus(x+3)", "#exit Grade.Plus(level(x))");
    let files = |addon: &str| {
        [host.as_str(), extra.as_str(), addon]
            .into_iter()
            .map(|s| SourceFile {
                path: format!("{}.fox", s.split_whitespace().nth(1).unwrap()),
                text: s.into(),
                is_mod: !s.starts_with("module inventory"),
            })
            .collect::<Vec<_>>()
    };
    let read = |s: &str| {
        let files = files(s);
        let mut direct = faux::run::Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
        let n = direct
            .call("inventory::sample", vec![faux::code::Value::Int(5)])
            .unwrap();
        let program = restore(Release::compile(&files).unwrap());
        let m = value(&program, "inventory::sample", &[json!(5)]);
        assert_eq!(n, faux::code::Value::Int(m.as_i64().unwrap().into()));
        m
    };
    let prefix = "module bonus : sim\nuse inventory.*\npatch tip on Grade.Beta at ";
    assert_eq!(
        read(&format!(
            "{prefix}call level {{ around(n) {{ next(n)+host.x }} }}"
        )),
        11
    );
    assert_eq!(
        read(&format!("{prefix}#exit {{ replace() {{ Grade.Base }} }}")),
        0
    );
    assert_eq!(
        read(&format!(
            "{prefix}#exit {{ around() {{ if host.x<0 {{ Grade.Base }} else {{ next() }} }} }}"
        )),
        6
    );
    for (site, action) in [
        ("call level", "around(n){saved.cost+=1;next(n)}"),
        ("call level", "around(n){yield;next(n)}"),
        ("call level", "around(n){saved.cost+next(n)}"),
        ("#exit", "replace(){Grade.Beta(host.x)}"),
        ("#exit", "around(){get(host.x)}"),
    ] {
        let addon = format!("{prefix}{site} {{ {action} }}");
        let files = files(&addon);
        assert!(faux::build(&files).is_err(), "{addon}");
        assert!(Release::compile(&files).is_err(), "{addon}");
    }
    let addon = format!("{prefix}#exit {{ around() {{ #keep next() }} }}");
    let mut inputs = files(&addon);
    let initial = Release::compile(&inputs).unwrap();
    let invalid = "module other : sim\npatch bad on bonus.tip at #keep { replace { inventory.Grade.Beta(0) } }";
    inputs.push(SourceFile {
        path: "other.fox".into(),
        text: invalid.into(),
        is_mod: true,
    });
    assert!(faux::build(&inputs).is_err());
    assert!(initial.edit(&json!([{"add":invalid}])).is_err());
    let mut graph = faux::emit_artifacts(&inputs[..3]).unwrap();
    let patch = graph.last_mut().unwrap().patches.first_mut().unwrap();
    let body = patch.body.as_mut().unwrap();
    for node in &mut body.nodes {
        if matches!(node.op, faux::core::Op::Next { .. }) {
            node.op = faux::core::Op::Construct {
                form: "variant".into(),
                names: vec!["Beta".into()],
            };
        }
    }
    assert!(
        faux_pipeline::link::link_modules(graph, 1, None)
            .err()
            .unwrap()
            .contains("每个出口")
    );
}

#[test]
fn a_fallback_return_leaves_the_fallback_and_retries_the_match_in_both_stages() {
    let host = format!(
        "{HOST}\nfn level(n:i32)->i32 {{n+1}}\nconst saved_cost:i32=sample(5)\nfn frozen()->i32{{saved_cost}}"
    );
    let extra = EXT.replace(
        "Grade.Plus(x+3)",
        "{if x==5 {return Grade.Plus(level(x))}; Grade.Base}",
    );
    let base = restore(
        Release::compile(&[SourceFile {
            path: "inventory.fox".into(),
            text: host,
            is_mod: false,
        }])
        .unwrap()
        .edit(&json!([{"add":extra}]))
        .unwrap(),
    );
    let next=restore(base.edit(&json!([{"add":"module bonus : sim\npatch tip on inventory.Grade.Beta at call level { around(n) { next(n)+host.x } }"}])).unwrap());
    for (release, n) in [(&base, 6), (&next, 11)] {
        assert_eq!(value(release, "inventory::sample", &[json!(5)]), n);
        assert_eq!(value(release, "inventory::sample", &[json!(4)]), 0);
        assert_eq!(value(release, "inventory::frozen", &[]), n);
    }
}

#[test]
fn omitted_arguments_and_inline_frames_refer_to_the_editable_member() {
    let host = format!("{HOST}\nfn level(n:i32, extra:i32=1)->i32 {{n+extra}}");
    let extra = EXT
        .replace("x+3", "level(x)")
        .replace("margin:i32 = 7", "margin:i32 = level(6)");
    let base = restore(
        Release::compile(&[SourceFile {
            path: "inventory.fox".into(),
            text: host,
            is_mod: false,
        }])
        .unwrap()
        .edit(&json!([{"add":extra}]))
        .unwrap(),
    );
    let info = base.inspect("inventory::level").unwrap();
    assert_eq!(info["uses"], info["defaultArguments"]["extra"]["uses"]);
    let uses = info["uses"].as_array().unwrap();
    let names = ["inventory::Grade.Beta", "inventory::Item.margin"];
    assert_eq!(uses.len(), names.len());
    let edits = uses.iter().zip(names).enumerate().map(|(i,(site,name))| {
        assert_eq!(site["owner"], name);
        json!({"patch":format!("bonus::tip{i}"), "target":name,"key":site["key"],"op":"add","value":3})
    }).collect::<Vec<_>>();
    let revised = restore(base.edit(&json!(edits)).unwrap());
    let locations = base.revision_locations(&revised).unwrap();
    for (i, name) in names.into_iter().enumerate() {
        let patch = revised.inspect(&format!("bonus::tip{i}")).unwrap();
        assert_eq!(
            patch["editableTarget"],
            json!({"owner":name,"key":uses[i]["key"]})
        );
        let traces = locations.traces(name, name);
        let trace = traces
            .iter()
            .find(|item| item["revision"] == patch["id"])
            .unwrap_or_else(|| panic!("{traces:?}"));
        let links = trace["links"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["owner"], name);
        assert_eq!(links[0]["sites"][0]["key"], uses[i]["key"]);
        assert_eq!(links[0]["sites"][0]["source"], uses[i]["site"]);
    }
    let map = revised.inline_map("inventory::show").unwrap();
    let sites = map["frames"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|f| f["sites"].as_array().unwrap())
        .collect::<Vec<_>>();
    let site = sites
        .iter()
        .find(|s| s["layers"][0]["id"] == "bonus::tip0")
        .unwrap_or_else(|| panic!("{map}"));
    assert_eq!(site["owner"], names[0]);
    assert_eq!(site["origin"], revised.inspect(names[0]).unwrap()["origin"]);
    assert_eq!(site["location"], uses[0]["site"]);
    let clause = sites.iter().find(|s| s["owner"] == "bonus::tip0").unwrap();
    assert_eq!(
        clause["clause"]["editableTarget"],
        revised.inspect("bonus::tip0").unwrap()["editableTarget"]
    );
    let next = restore(
        revised
            .edit(&json!([{"revise":"inventory::level","parameter":"extra","body":"{ 10 }"}]))
            .unwrap(),
    );
    assert_eq!(value(&next, "inventory::sample", &[json!(5)]), 18);
    assert_eq!(value(&next, "extras::read", &[]), 19);
}

#[test]
fn adding_and_removing_a_default_preserves_declared_fields_and_requires_valid_constructors() {
    let base = initial();
    let id = "inventory::Item.key";
    let old = base.inspect(id).unwrap();
    let set = json!({"revise":id,"body":"{ rate()+3 }"});
    let filled = restore(base.edit(&json!([set])).unwrap());
    let required = json!({"required":true});
    assert_eq!(old["editableBody"], required);
    assert_eq!(old["introducedBody"], required);
    assert_eq!(filled.inspect(id).unwrap()["introducedBody"], required);
    assert_eq!(value(&filled, "inventory::fresh", &[])["key"], 2);
    let construct = json!({"revise":"inventory::fresh","body":"{ Item{} }"});
    let next = restore(base.edit(&json!([construct, set])).unwrap());
    assert_eq!(value(&next, "inventory::fresh", &[])["key"], 7);
    assert_eq!(next.impact(&base)["reintroduced"], json!([]));
    Migration::default().validate_origins(&base, &next).unwrap();
    for name in [
        "inventory::Item",
        "inventory::Item.cost",
        id,
        "inventory::saved",
        "inventory::fresh",
        "extras::supply",
    ] {
        assert_eq!(
            next.inspect(name).unwrap()["origin"],
            base.inspect(name).unwrap()["origin"],
            "{name}"
        );
    }
    let info = next.inspect("inventory::rate").unwrap();
    let sites = info["uses"].as_array().unwrap();
    assert_eq!(sites.len(), 1);
    let site = &sites[0];
    assert_eq!(site["owner"], id);
    let edited=restore(next.edit(&json!([{"patch":"tip::raise","target":site["owner"],"key":site["key"],"op":"add","value":3}])).unwrap());
    assert_eq!(value(&edited, "inventory::fresh", &[])["key"], 10);
    let undo = json!({"revise":id,"body":edited.inspect(id).unwrap()["introducedBody"]});
    let restore_fresh = json!({"revise":"inventory::fresh","body":edited.inspect("inventory::fresh").unwrap()["introducedBody"]});
    assert!(edited.edit(&json!([undo, restore_fresh])).is_err());
    assert!(edited.edit(&json!([undo,{"remove":"tip"}])).is_err());
    let restored = restore(
        edited
            .edit(&json!([undo,restore_fresh,{"remove":"tip"}]))
            .unwrap(),
    );
    assert_eq!(restored.inspect(id).unwrap()["editableBody"], required);
    assert_eq!(value(&restored, "inventory::fresh", &[])["key"], 2);
    assert_eq!(
        base.inspect(id).unwrap()["revision"],
        restored.inspect(id).unwrap()["revision"]
    );
    for body in [
        required.clone(),
        json!({"required":false}),
        json!({"default":true}),
        json!("{ saved.key }"),
        json!("{ yield; 1 }"),
        json!("{ true }"),
    ] {
        assert!(
            base.edit(&json!([{"revise":id,"body":body}])).is_err(),
            "{body}"
        );
    }
    for target in [
        "inventory::Item.margin",
        "inventory::Grade.Beta",
        "inventory::Grade.Plus",
        "inventory::fresh",
        "inventory::saved",
    ] {
        assert!(
            base.edit(&json!([{"revise":target,"body":required}]))
                .is_err(),
            "{target}"
        );
    }
    assert!(
        base.edit(&json!([{"revise":"inventory::Grade.Plus","body":"{ Grade.Base }"}]))
            .is_err()
    );
}

#[test]
fn adding_a_callback_default_does_not_shift_later_origins_and_unsetting_it_retires_the_callback() {
    let base = restore(
        Release::compile(&[SourceFile {
            path: "absent/callback.fox".into(),
            text: "module row : sim
struct Row {n:i32,fee:i32=cost(3)}
fn cost(n:i32)->i32{n+1}
fn eval(f:fn(i32)->i32)->i32{f(4)}
fn fresh()->Row{Row{n:1}}
fn extra()->i32{eval(fn(n:i32){n+6})}"
                .into(),
            is_mod: false,
        }])
        .unwrap(),
    );
    let extra = base.inspect("row::extra").unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let member = "row::Row.n";
    let target = restore(
        base.edit(&json!([
            {"revise":member,"body":"{ eval(fn(n:i32){ n+1 }) }"},
            {"revise":"row::fresh","body":"{ Row{} }"}
        ]))
        .unwrap(),
    );
    assert_eq!(value(&target, "row::fresh", &[]), json!({"n":5,"fee":4}));
    for name in [extra.as_str(), "row::Row.fee", "row::cost"] {
        assert_eq!(
            base.inspect(name).unwrap()["origin"],
            target.inspect(name).unwrap()["origin"]
        );
    }
    let id = target.inspect(member).unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let edited = restore(
        target
            .edit(&json!([{"revise":id,"body":"{ n*2 }"}]))
            .unwrap(),
    );
    assert_eq!(value(&edited, "row::fresh", &[]), json!({"n":8,"fee":4}));
    let restored=restore(edited.edit(&json!([
        {"revise":"row::fresh","body":edited.inspect("row::fresh").unwrap()["introducedBody"]},
        {"revise":member,"body":edited.inspect(member).unwrap()["introducedBody"]}
    ])).unwrap());
    assert!(restored.inspect(&id).is_err());
    assert_eq!(value(&restored, "row::extra", &[]), 10);
    let raw: Value = serde_json::from_str(&restored.encode().unwrap()).unwrap();
    assert!(raw["introductions"]["row"].get("closures").is_none());
}
