use faux::SourceFile;
use faux_pipeline::{evolution::Migration, release::Release};
use serde_json::{Value, json};

const COUNTER: &str = "module counter : sim
fn base(n:i32)->i32 {n+1}
fn step(n:i32)->i32 {#first base(n)}
fn other(n:i32)->i32 {#second base(n*2)}
fn wrong(flag:bool)->bool {flag}";
const GROWTH: &str = "module growth : sim
fn scale(n:i32)->i32 {n*2}
patch wrap on counter.step {around(n){#paid scale(next(n))}}";
const BONUS: &str = "module bonus : sim
fn plus(x:i32)->i32 {x+3}
patch tip on growth.wrap at #paid {around(x){ #inside plus(next(x)) }}";
const EXTRA: &str = "module extra : sim
patch times on bonus.tip at #inside {map(v){v*2}}";
const NEW: &str = "module replacement : sim
fn scale(n:i32)->i32 {n*4}
patch wrap on counter.step {around(n){#paid scale(next(n))}}";
fn compile(texts: &[&str]) -> Release {
    let files = texts
        .iter()
        .enumerate()
        .map(|(i, t)| SourceFile {
            path: format!("absent/{i}.fox"),
            text: (*t).into(),
            is_mod: i > 0,
        })
        .collect::<Vec<_>>();
    Release::compile(&files).unwrap()
}
fn restore(p: Release) -> Release {
    let data = p.encode().unwrap();
    let opened = Release::decode(&data).unwrap();
    assert_eq!(data, opened.encode().unwrap());
    opened
}
fn run(p: &Release, entry: &str) -> Value {
    p.instantiate().unwrap().invoke(entry, &[json!(1)]).unwrap()
}

#[test]
fn withdrawal_exposes_the_lost_selector_and_only_checked_moves_on_its_parent_chain() {
    let base = compile(&[COUNTER, GROWTH, BONUS, EXTRA]);
    let report = base
        .preview_report(&json!([{"remove":"growth"}]), "bonus::tip")
        .unwrap_err();
    let removed = &report["selectors"][0];
    assert_eq!(removed["kind"], "removed");
    assert_eq!(removed["clause"], "bonus::tip");
    assert_eq!(
        removed["targetOrigin"],
        base.inspect("growth::wrap").unwrap()["origin"]
    );
    assert_eq!(removed["key"], "paid");
    assert_eq!(removed["chain"][0]["owner"], "growth::wrap");
    let options = removed["candidates"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    for candidate in options {
        assert_eq!(candidate["owner"], "counter::step");
        assert_eq!(candidate["valid"], true);
        assert_eq!(candidate["change"]["base"], base.version());
        let change = serde_json::from_value(candidate["change"].clone()).unwrap();
        let next = restore(base.derive(&change).unwrap());
        assert_eq!(run(&next, "counter::step"), 10);
        assert_eq!(candidate["version"], next.version());
        assert_eq!(candidate["operation"]["key"], candidate["key"]);
        assert!(next.derive(&change).is_err());
    }
    assert_eq!(options[0]["key"], "$entry");
    assert_eq!(options[1]["key"], "first");
    assert_eq!(options[1]["references"], json!(["counter::base"]));
    assert_eq!(run(&base, "counter::step"), 14);
    let both = base
        .preview_report(&json!([{"remove":"growth"},{"remove":"bonus"}]), "")
        .unwrap_err();
    let extra = &both["selectors"][0];
    assert_eq!(extra["chain"][0]["owner"], "bonus::tip");
    assert_eq!(extra["chain"][1]["owner"], "growth::wrap");
    assert_eq!(extra["candidates"][0]["owner"], "counter::step");
    let no_parent = compile(&[
        COUNTER,
        GROWTH,
        "module fee : sim\npatch increase on growth.scale {map(x){x+1}}",
    ]);
    let report = no_parent
        .preview_report(&json!([{"remove":"growth"}]), "")
        .unwrap_err();
    assert_eq!(report["selectors"][0]["target"], "growth::scale");
    assert_eq!(report["selectors"][0]["candidates"], json!([]));
}

#[test]
fn displacing_two_children_together_reports_choices_without_silently_applying_one() {
    let peer = "module other : sim\npatch add on growth.wrap at #paid {map(v){v+5}}";
    let base = compile(&[COUNTER, GROWTH, BONUS, peer]);
    let report = base
        .preview_report(&json!([{"remove":"growth"}]), "")
        .unwrap_err();
    assert_eq!(report["combinationSearch"]["checked"], 4);
    let choices = report["combinations"].as_array().unwrap();
    assert_eq!(choices.len(), 4);
    for combination in choices {
        let change = serde_json::from_value(combination["change"].clone()).unwrap();
        let next = restore(base.derive(&change).unwrap());
        assert_eq!(run(&next, "counter::step"), 10);
        for option in combination["choices"].as_array().unwrap() {
            assert_eq!(option["owner"], "counter::step");
            assert_eq!(
                option["targetOrigin"],
                base.inspect("counter::step").unwrap()["origin"]
            );
        }
    }
    let explicit = json!([{"remove":"growth"},{"retarget":"bonus::tip","target":"counter::other","key":"second"}]);
    let report = base.preview_report(&explicit, "").unwrap_err();
    assert_eq!(report["selectors"].as_array().unwrap().len(), 1);
    let selected = &report["selectors"][0]["candidates"][0]["change"];
    assert_eq!(selected["edits"][1], explicit[1]);
    let next = restore(
        base.derive(&serde_json::from_value(selected.clone()).unwrap())
            .unwrap(),
    );
    assert_eq!(run(&next, "counter::other"), 6);
    assert_eq!(run(&next, "counter::step"), 7);
}

#[test]
fn splitting_a_reissued_clause_offers_each_compatible_call_in_the_new_body() {
    let base = compile(&[COUNTER, GROWTH, BONUS, EXTRA]);
    let split = GROWTH.replace(
        "#paid scale(next(n))",
        "#left scale(next(n))*10 + #right scale(n)",
    );
    let edits = json!([{"remove":"growth"},{"add":split}]);
    let report = base.preview_report(&edits, "").unwrap_err();
    let lost = &report["selectors"][0];
    let options = lost["candidates"].as_array().unwrap();
    assert_eq!(options[0]["key"], "paid");
    assert_eq!(options[0]["valid"], false);
    for (name, expected) in [("left", 142), ("right", 50)] {
        let mut manual = edits.clone();
        manual
            .as_array_mut()
            .unwrap()
            .push(json!({"retarget":"bonus::tip","target":"growth::wrap","key":name}));
        let next = restore(base.edit(&manual).unwrap());
        assert_eq!(run(&next, "counter::step"), expected);
        assert_eq!(run(&next, "growth::scale"), 2);
        let candidate = options
            .iter()
            .find(|c| c["key"] == name)
            .unwrap_or_else(|| panic!("{report}"));
        assert_eq!(candidate["owner"], "growth::wrap");
        assert_eq!(candidate["operation"], manual[2]);
        assert_eq!(candidate["valid"], true);
        assert_eq!(candidate["change"], json!(base.change(&manual).unwrap()));
        assert_eq!(candidate["version"], next.version());
        assert_eq!(candidate["references"], json!(["growth::scale"]));
        assert_eq!(
            candidate["targetOrigin"],
            next.inspect("growth::wrap").unwrap()["origin"]
        );
        assert_ne!(candidate["targetOrigin"], lost["targetOrigin"]);
        let tip = next.inspect("bonus::tip").unwrap();
        assert_eq!(tip["introducedTarget"]["key"], "paid");
        assert_eq!(tip["editableTarget"]["key"], name);
    }
    assert_eq!(run(&base, "counter::step"), 14);
}

#[test]
fn reissued_positions_stay_in_the_original_default_member_or_condition() {
    for (source, clause, replacement, owner) in [
        (
            "module rates : sim
fn base(n:i32)->i32 {n+1}
fn charge(n:i32,fee:i32=#cost base(n),tail:i32=#later base(n))->i32 {#body base(n)+fee+tail}",
            "module bonus : sim\npatch tip on rates.charge at #cost {map(v){v*2}}",
            "#left base(n) + #right base(3)",
            "rates::charge",
        ),
        (
            "module rates : sim
fn base(n:i32)->i32 {n+1}
struct Line { price:i32=#cost base(4), quantity:i32=#later base(1) }",
            "module bonus : sim\npatch tip on rates.Line.price at #cost {map(v){v*2}}",
            "#left base(4) + #right base(3)",
            "rates::Line.price",
        ),
        (
            "module rates : sim
fn base(n:i32)->i32 {n+1}
fn charge(n:i32)->i32 {n}
patch increase when #cost base(4)>0 on rates.charge {map(v){#body base(v)}}",
            "module bonus : sim\npatch tip on rates.increase at #cost {map(v){v*2}}",
            "#left base(4) + #right base(3)",
            "rates::increase",
        ),
    ] {
        let base = compile(&[source, clause]);
        let next = source
            .replace("#cost base(4)", replacement)
            .replace("#cost base(n)", replacement);
        let report = base
            .preview_report(&json!([{"remove":"rates"},{"add":next}]), "")
            .unwrap_err();
        let options = report["selectors"][0]["candidates"].as_array().unwrap();
        let names = options
            .iter()
            .filter(|c| c["owner"] == owner && c["valid"] == true)
            .map(|c| c["key"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, ["left", "right"], "{report}");
        for option in options.iter().filter(|c| c["valid"] == true) {
            let revised = restore(
                base.derive(&serde_json::from_value(option["change"].clone()).unwrap())
                    .unwrap(),
            );
            let info = revised.inspect("bonus::tip").unwrap();
            assert_eq!(info["editableTarget"]["owner"], owner);
            assert_eq!(info["editableTargetOrigin"], option["targetOrigin"]);
        }
    }
}

#[test]
fn replacing_a_package_requires_review_of_each_reused_target_even_at_the_same_name_and_key() {
    let base = compile(&[COUNTER, GROWTH, BONUS, EXTRA]);
    let newer = GROWTH.replace("n*2", "n*4");
    let explicit = json!({"retarget":"bonus::tip","target":"growth::wrap","key":"paid"});
    let edits = json!([{"remove":"growth"},{"add":newer},explicit]);
    assert!(
        base.edit(&json!([{"remove":"growth"},{"add":newer}]))
            .is_err()
    );
    let reissued = base.change(&edits).unwrap();
    let next = restore(base.derive(&reissued).unwrap());
    let report = base
        .preview_report(&json!([{"remove":"growth"},{"add":newer}]), "")
        .unwrap_err();
    let candidate = &report["selectors"][0]["candidates"][0];
    assert_eq!(candidate["owner"], "growth::wrap");
    assert_eq!(candidate["key"], "paid");
    assert_eq!(candidate["change"], json!(reissued));
    assert_eq!(
        candidate["targetOrigin"],
        next.inspect("growth::wrap").unwrap()["origin"]
    );
    assert_ne!(
        candidate["targetOrigin"],
        report["selectors"][0]["targetOrigin"]
    );
    let old = base.inspect("bonus::tip").unwrap();
    let current = next.inspect("bonus::tip").unwrap();
    assert_eq!(current["origin"], old["origin"]);
    assert_eq!(current["introducedTarget"], old["editableTarget"]);
    assert_eq!(current["editableTarget"], old["editableTarget"]);
    assert_eq!(
        current["introducedTargetOrigin"],
        base.inspect("growth::wrap").unwrap()["origin"]
    );
    assert_eq!(
        current["editableTargetOrigin"],
        next.inspect("growth::wrap").unwrap()["origin"]
    );
    assert_ne!(
        current["introducedTargetOrigin"],
        current["editableTargetOrigin"]
    );
    assert_ne!(current["revision"], old["revision"]);
    assert_eq!(run(&next, "counter::step"), 22);
    assert_eq!(run(&base, "counter::step"), 14);
    assert!(next.edit(&json!([explicit])).is_err());
    let original = base.inspect("growth::*").unwrap()["moduleEdits"][0].clone();
    assert!(
        base.edit(&json!([{"remove":"growth"},original,explicit]))
            .is_err()
    );
    let separate = base
        .change(&json!([{"revise":"counter::other","body":"{#second base(n)}"}]))
        .unwrap();
    let combined = restore(base.derive_batch(&[separate, reissued.clone()]).unwrap());
    assert_eq!(run(&combined, "counter::step"), 22);
    assert_eq!(run(&combined, "counter::other"), 2);
    let revised = base
        .change(&json!([{"revise":"bonus::tip","body":"{ #inside plus(next(x*2)) }"}]))
        .unwrap();
    assert!(
        base.derive_batch(&[revised.clone(), reissued.clone()])
            .is_err()
    );
    assert!(base.derive_batch(&[reissued.clone(), revised]).is_err());
    let mut same_edit = edits.clone();
    same_edit
        .as_array_mut()
        .unwrap()
        .push(json!({"revise":"bonus::tip","body":"{ #inside plus(next(x*2)) }"}));
    let edited = restore(base.edit(&same_edit).unwrap());
    assert_eq!(run(&edited, "counter::step"), 38);
    let added=base.change(&json!([{"patch":"fees::tax","target":"growth::wrap","key":"paid","op":"add","value":4}])).unwrap();
    assert!(base.derive_batch(&[added, reissued]).is_err());
    for suffix in [
        "fn use_old(n:i32)->i32 {growth.scale(n)}",
        "patch more on growth.wrap at #paid {map(x){x+1}}",
        "patch more when false on growth.wrap at #paid {map(x){x+1}}",
        "patch more when growth.scale(2)>0 on counter.step {map(x){x+1}}",
        "patch more on counter.step {order after growth.wrap\nmap(x){x+1}}",
    ] {
        let dependent = compile(&[COUNTER, GROWTH, &format!("{BONUS}\n{suffix}"), EXTRA]);
        assert!(dependent.edit(&edits).is_err(), "{suffix}");
    }
}

#[test]
fn withdrawing_a_parent_can_move_its_child_while_preserving_its_own_dependents() {
    let base = compile(&[COUNTER, GROWTH, BONUS, EXTRA]);
    assert_eq!(run(&base, "counter::step"), 14);
    assert!(base.remove(&["growth"]).is_err());
    let old = base.inspect("bonus::tip").unwrap();
    let parent = base.inspect("growth::wrap").unwrap();
    let edits = json!([{"remove":"growth"},{"retarget":"bonus::tip","target":"counter::step","key":"first"}]);
    let change = base.change(&edits).unwrap();
    let next = restore(base.derive(&change).unwrap());
    assert!(next.derive(&change).is_err());
    let mut invalid: Value = serde_json::from_str(&next.encode().unwrap()).unwrap();
    invalid["introductions"]["bonus"]["selectors"]["tip"]["key"] = json!("invented");
    assert!(Release::decode(&invalid.to_string()).is_err());
    invalid["introductions"]["bonus"]["selectors"]["tip"]["key"] = json!("paid");
    invalid["introductions"]["bonus"]["selectors"]["tip"]["origin"]["change"] =
        json!("0".repeat(64));
    assert!(Release::decode(&invalid.to_string()).is_err());
    invalid["introductions"]["bonus"]
        .as_object_mut()
        .unwrap()
        .remove("selectors");
    assert!(Release::decode(&invalid.to_string()).is_err());
    assert_eq!(run(&next, "counter::step"), 10);
    assert_eq!(run(&next, "counter::base"), 2);
    assert_eq!(run(&next, "counter::other"), 3);
    let tip = next.inspect("bonus::tip").unwrap();
    assert_eq!(tip["origin"], old["origin"]);
    assert_eq!(tip["editableBody"], old["editableBody"]);
    assert_ne!(tip["revision"], old["revision"]);
    assert_eq!(
        tip["editableTarget"],
        json!({"owner":"counter::step","key":"first"})
    );
    assert_eq!(tip["introducedTarget"], old["editableTarget"]);
    assert_eq!(tip["introducedTargetOrigin"], parent["origin"]);
    assert_eq!(tip["layers"], old["layers"]);
    let report = base.impact(&next);
    assert_eq!(report["reintroduced"], json!([]));
    assert!(
        report["changed"]
            .as_array()
            .unwrap()
            .contains(&json!("bonus::tip"))
    );
    Migration::default().validate_origins(&base, &next).unwrap();
    assert!(next.remove(&["bonus"]).is_err());
    let moved = restore(
        next.edit(&json!([
            {"retarget":"bonus::tip","target":"replacement::wrap","key":"paid"},
            {"add":NEW}
        ]))
        .unwrap(),
    );
    assert_eq!(run(&moved, "counter::step"), 22);
    let again = moved.inspect("bonus::tip").unwrap();
    assert_eq!(again["origin"], old["origin"]);
    assert_eq!(again["introducedTarget"], old["editableTarget"]);
    assert_eq!(again["introducedTargetOrigin"], parent["origin"]);
    let revised = restore(
        moved
            .edit(&json!([
                {"revise":"extra::times","body":"{ v*3 }"},
                {"revise":"bonus::tip","body":"{ #inside plus(next(x*2)) }"}
            ]))
            .unwrap(),
    );
    assert_eq!(run(&revised, "counter::step"), 57);
    assert_eq!(run(&revised, "replacement::scale"), 4);
    assert!(revised.remove(&["replacement"]).is_err());
    let back = restore(
        revised
            .edit(&json!([
                {"retarget":"bonus::tip","target":"counter::other","key":"$entry"},
                {"remove":"replacement"}
            ]))
            .unwrap(),
    );
    assert_eq!(run(&back, "counter::step"), 2);
    assert_eq!(run(&back, "counter::other"), 24);
    assert_eq!(run(&base, "counter::step"), 14);
}

#[test]
fn a_legacy_revision_keeps_the_original_selector_without_claiming_a_recovered_execution_key() {
    let base = compile(&[COUNTER, GROWTH, &BONUS.replace("at #paid", "at call scale")]);
    let changed = restore(
        base.edit(&json!([{
            "revise":"growth::wrap","body":"{ #newCall scale(next(n)) }",
            "targets":{"bonus::tip":"newCall"}
        }]))
        .unwrap(),
    );
    let intro = changed.inspect("bonus::tip").unwrap();
    assert_eq!(intro["introducedTarget"]["key"], "paid");
    assert_eq!(intro["editableTarget"]["key"], "newCall");
    let mut encoded: Value = serde_json::from_str(&changed.encode().unwrap()).unwrap();
    encoded["introductions"]["bonus"]
        .as_object_mut()
        .unwrap()
        .remove("selectors");
    let old = restore(Release::decode(&encoded.to_string()).unwrap());
    let next = restore(
        old.edit(&json!([
            {"retarget":"bonus::tip","target":"counter::step","key":"first"},
            {"remove":"growth"}
        ]))
        .unwrap(),
    );
    assert_eq!(run(&next, "counter::step"), 5);
    for release in [&old, &next] {
        let tip = release.inspect("bonus::tip").unwrap();
        assert_eq!(tip["introducedTarget"], Value::Null);
        assert_eq!(
            tip["introducedTargetOrigin"],
            base.inspect("growth::wrap").unwrap()["origin"]
        );
        assert_eq!(
            tip["introducedSelector"]["site"]["Call"]["callee"],
            json!(["scale"])
        );
    }
}

#[test]
fn moving_requires_an_exact_selection_type_checked_downstream_and_lexical_captures() {
    let base = compile(&[COUNTER, GROWTH, BONUS, EXTRA]);
    let jump = json!({"retarget":"bonus::tip","target":"counter::step","key":"first"});
    for edits in [
        json!([{"retarget":"bonus::tip","target":"counter::step"}]),
        json!([{"retarget":"bonus::tip","target":"counter::step","key":"missing"}]),
        json!([{"retarget":"bonus::tip","target":"counter::step","key":"first$expr"}]),
        json!([{"retarget":"bonus::tip","target":"counter::wrong","key":"$entry"}]),
        json!([{"retarget":"bonus::tip","target":"growth::wrap","key":"paid"}]),
        json!([{"retarget":"bonus::tip","target":"bonus::tip","key":"inside"}]),
        json!([{"retarget":"bonus::tip","target":"extra::times","key":"$entry"}]),
        json!([{"retarget":"counter::step","target":"bonus::tip","key":"inside"}]),
        json!([jump, jump]),
        json!([jump,{"remove":"bonus"}]),
        json!([jump,{"revise":"growth::wrap","body":"{#later scale(next(n))}","targets":{"bonus::tip":"later"}}]),
        json!([jump,{"revise":"bonus::tip","body":"{#inside plus(host.next(x))}"}]),
        json!([jump,{"revise":"bonus::tip","body":"{let cb=fn(y:i32){next(y)}; #inside plus(cb(x))}"}]),
    ] {
        assert!(base.edit(&edits).is_err(), "{edits}");
    }
    let parent = GROWTH.replace("#paid scale(next(n))", "let extra=3; #paid scale(next(n))");
    let child = BONUS.replace("plus(next(x))", "plus(next(x)+host.extra)");
    let original = compile(&[COUNTER, &parent, &child]);
    assert_eq!(run(&original, "counter::step"), 10);
    assert!(original.edit(&json!([jump,{"remove":"growth"}])).is_err());
    let repaired=restore(original.edit(&json!([jump,{"remove":"growth"},{"revise":"bonus::tip","body":"{#inside plus(next(x)+host.n)}"}])).unwrap());
    assert_eq!(run(&repaired, "counter::step"), 6);
    assert_eq!(run(&base, "counter::step"), 14);
}

#[test]
fn a_group_moves_together_and_an_independent_change_to_its_new_call_needs_confirmation() {
    let group = "module pair : sim
patch fees on growth.wrap at #paid {around(x){next(x)+1}, map(v){v*2}}";
    let base = compile(&[COUNTER, GROWTH, group]);
    let move_pair = json!({"retarget":"pair::fees@2","target":"counter::other","key":"second"});
    let rebind = base
        .change(&json!([move_pair,{"remove":"growth"}]))
        .unwrap();
    let next = restore(base.derive(&rebind).unwrap());
    for id in ["pair::fees", "pair::fees@2"] {
        let info = next.inspect(id).unwrap();
        assert_eq!(
            info["editableTarget"],
            json!({"owner":"counter::other","key":"second"})
        );
        assert_eq!(
            info["introducedTarget"],
            json!({"owner":"growth::wrap","key":"paid"})
        );
        assert_eq!(info["origin"], base.inspect(id).unwrap()["origin"]);
    }
    assert_eq!(run(&next, "counter::step"), 2);
    assert_eq!(run(&next, "counter::other"), 7);
    assert!(
        base.edit(
            &json!([move_pair,{"retarget":"pair::fees","target":"counter::step","key":"first"}])
        )
        .is_err()
    );
    let change = base
        .change(&json!([{"revise":"counter::other","body":"{#second step(n)}"}]))
        .unwrap();
    assert!(
        base.derive_batch(&[change.clone(), rebind.clone()])
            .is_err()
    );
    assert!(base.derive_batch(&[rebind.clone(), change]).is_err());
    let keep = base
        .change(&json!([{"revise":"counter::other","body":"{#second base(n+2)}"}]))
        .unwrap();
    let combined = restore(base.derive_batch(&[rebind, keep]).unwrap());
    assert_eq!(run(&combined, "counter::other"), 9);
}

#[test]
fn moving_to_or_from_a_callback_does_not_replace_the_clause_identity() {
    let base = compile(&[&COUNTER.replace(
        "#first base(n)",
        "let f=fn(x:i32){#inside (x+2)}; #first base(f(n))",
    )]);
    let owner = base.inspect("counter::step").unwrap()["anonymous"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let current = restore(
        base.edit(
            &json!([{"patch":"adjust::once","target":owner,"key":"inside","op":"add","value":2}]),
        )
        .unwrap(),
    );
    assert_eq!(run(&current, "counter::step"), 6);
    let old = current.inspect("adjust::once").unwrap();
    let nested = restore(
        current
            .edit(&json!([
                {"patch":"outer::twice","target":"adjust::once","op":"scale","value":2}
            ]))
            .unwrap(),
    );
    let promoted = restore(
        nested
            .edit(&json!([
                {"retarget":"outer::twice","target":"counter::other","key":"second"},
                {"remove":"adjust"}
            ]))
            .unwrap(),
    );
    assert_eq!(run(&promoted, "counter::other"), 6);
    assert_eq!(
        promoted.inspect("outer::twice").unwrap()["introducedTargetOrigin"],
        old["origin"]
    );
    let moved = restore(
        current
            .edit(&json!([
                {"retarget":"adjust::once","target":"counter::other","key":"second"},
                {"revise":"counter::step","body":"{ #first base(n) }"}
            ]))
            .unwrap(),
    );
    assert!(moved.inspect(&owner).is_err());
    assert_eq!(run(&moved, "counter::step"), 2);
    assert_eq!(run(&moved, "counter::other"), 5);
    let info = moved.inspect("adjust::once").unwrap();
    assert_eq!(info["origin"], old["origin"]);
    assert_eq!(info["introducedTarget"], old["editableTarget"]);
    assert_eq!(
        info["introducedTargetOrigin"],
        base.inspect(&owner).unwrap()["origin"]
    );
    let other=base.edit(&json!([{"patch":"adjust::once","target":"counter::other","key":"second","op":"add","value":2}])).unwrap();
    let back = restore(
        other
            .edit(&json!([{"retarget":"adjust::once","target":owner,"key":"inside"}]))
            .unwrap(),
    );
    assert_eq!(run(&back, "counter::step"), 6);
    assert_eq!(
        back.inspect("adjust::once").unwrap()["origin"],
        other.inspect("adjust::once").unwrap()["origin"]
    );
}

#[test]
fn a_closed_group_and_a_member_keep_their_original_targets_until_reopened() {
    let host = "module rates : sim
struct Line { price:i32 = #cost base(4) }
fn base(n:i32)->i32 {n+1}
fn make()->i32 {Line{}.price}
fn other()->i32 {#fee base(7)}";
    let patch = "module bonus : sim
patch tip when false on rates.Line.price at #cost { around(x) { next(x)+3 } }";
    let base = compile(&[host, patch]);
    let moved = restore(
        base.edit(&json!([{"retarget":"bonus::tip","target":"rates::other","key":"fee"}]))
            .unwrap(),
    );
    let info = moved.inspect("bonus::tip").unwrap();
    assert_eq!(info["active"], false);
    assert_eq!(
        info["introducedTarget"],
        json!({"owner":"rates::Line.price","key":"cost"})
    );
    assert_eq!(
        info["introducedTargetOrigin"],
        base.inspect("rates::Line.price").unwrap()["origin"]
    );
    let active = restore(
        moved
            .edit(&json!([{"revise":"bonus::tip","condition":true,"body":"{true}"}]))
            .unwrap(),
    );
    let back = restore(
        active
            .edit(&json!([{"retarget":"bonus::tip","target":"rates::Line.price","key":"cost"}]))
            .unwrap(),
    );
    for (p, make, other) in [
        (&base, 5, 8),
        (&moved, 5, 8),
        (&active, 5, 11),
        (&back, 8, 8),
    ] {
        let mut instance = p.instantiate().unwrap();
        assert_eq!(instance.invoke("rates::make", &[]).unwrap(), make);
        assert_eq!(instance.invoke("rates::other", &[]).unwrap(), other);
    }
}
