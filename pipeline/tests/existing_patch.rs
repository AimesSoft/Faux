//! 独立追加的子句应属于原扩展文件，且不会重新引入原有声明。
use faux::SourceFile;
use faux_pipeline::{
    evolution::{Error, Migration},
    release::Release,
};
use serde_json::{Value, json};

const BASE: &str = "module base : sim\nfn amount()->i32 { 2 }\n";
const FEE: &str = "module fee : sim\r\n// 手续费\r\nfn factor()->i32 {\r\n\t3\r\n}\r\npatch existing on base.amount { map(v) { v + factor() } }\r\n";

fn base(project: bool) -> Release {
    let files =
        [("base.fox", BASE, false), ("extras/fee.fox", FEE, true)].map(|(path, text, is_mod)| {
            SourceFile {
                path: path.into(),
                text: text.into(),
                is_mod,
            }
        });
    if project {
        Release::compile_project(&files)
    } else {
        Release::compile(&files)
    }
    .unwrap()
}

fn raise() -> Value {
    json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":4}])
}

fn amount(program: &Release) -> Value {
    program
        .instantiate()
        .unwrap()
        .invoke("base::amount", &[])
        .unwrap()
}

fn origin(program: &Release, name: &str) -> Value {
    let value = program.inspect(name).unwrap()["origin"].clone();
    assert!(value.is_object(), "{name}");
    value
}

fn reopen(program: &Release) -> Release {
    let encoded = program.encode().unwrap();
    let decoded = Release::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);
    if program.project_revision().is_none() {
        return decoded;
    }
    let rebuilt = Release::decode_project(&decoded.encode_project().unwrap()).unwrap();
    assert_eq!(rebuilt.encode().unwrap(), encoded);
    rebuilt
}

#[test]
fn a_later_patch_can_extend_an_existing_module() {
    for project in [false, true] {
        let original = base(project);
        assert_eq!(amount(&original), 5);
        let next = reopen(&original.edit(&raise()).unwrap());
        assert_eq!(amount(&next), 9);
        assert_eq!(next.modules().len(), 2);
        for name in ["base::amount", "fee::factor", "fee::existing"] {
            assert_eq!(origin(&next, name), origin(&original, name));
        }
        let layers = next.inspect("base::amount").unwrap()["layers"].clone();
        assert_eq!(layers[0]["id"], "fee::existing");
        assert_eq!(layers[1]["id"], "fee::raise");
        if project {
            let files = next.project_files().unwrap();
            assert_eq!(files.len(), 2);
            assert_eq!(files[0].text, BASE);
            assert_eq!(files[1].path, "extras/fee.fox");
            assert!(files[1].text.starts_with(FEE));
            assert!(files[1].text.contains("patch raise on base.amount"));
            assert!(!files[1].text.replace("\r\n", "").contains('\n'));
        }
    }
}

#[test]
fn separately_appended_patches_have_distinct_origins_and_can_be_revised() {
    for project in [false, true] {
        let original = base(project);
        let first = original.edit(&raise()).unwrap();
        let mut alternative = raise();
        alternative[0]["value"] = json!(8);
        let fork = original.edit(&alternative).unwrap();
        assert_eq!(amount(&fork), 13);
        assert_ne!(origin(&first, "fee::raise"), origin(&fork, "fee::raise"));
        assert_eq!(
            origin(&first, "fee::existing"),
            origin(&fork, "fee::existing")
        );

        let more = json!([{"patch":"fee::extra","target":"base::amount","op":"add","value":1}]);
        let second = reopen(&first.edit(&more).unwrap());
        assert_eq!(amount(&second), 10);
        assert_eq!(origin(&first, "fee::raise"), origin(&second, "fee::raise"));
        assert_ne!(origin(&second, "fee::raise"), origin(&second, "fee::extra"));
        let revised = reopen(
            &second
                .edit(&json!([
                    {"revise":"base::amount","body":"{ 7 }"},
                    {"revise":"fee::existing","body":"{ v + factor() + 2 }"},
                    {"revise":"fee::raise","body":"{ arg0 + 6 }"},
                    {"revise":"fee::extra","body":"{ arg0 + 9 }"}
                ]))
                .unwrap(),
        );
        assert_eq!(amount(&revised), 27);
        for name in ["base::amount", "fee::existing", "fee::raise", "fee::extra"] {
            let before = second.inspect(name).unwrap();
            let after = revised.inspect(name).unwrap();
            assert_eq!(origin(&second, name), origin(&revised, name));
            assert_eq!(after["introducedBody"], before["editableBody"], "{name}");
            assert_ne!(after["editableBody"], before["editableBody"], "{name}");
        }
        assert_eq!(amount(&first), 9);
        assert_eq!(amount(&fork), 13);
    }
}

#[test]
fn preview_pins_the_base_and_reports_the_exact_file_to_be_extended() {
    let original = base(true);
    let report = original.preview_report(&raise(), "fee::raise").unwrap();
    let (change, preview) = original.preview(&raise()).unwrap();
    let result = reopen(&original).derive(&change).unwrap();
    assert_eq!(preview.encode().unwrap(), result.encode().unwrap());
    assert_eq!(
        report["projectRevision"],
        original.project_revision().unwrap()
    );
    assert_eq!(
        report["targetProjectRevision"],
        result.project_revision().unwrap()
    );
    assert_eq!(report["candidate"]["origin"], origin(&result, "fee::raise"));
    let diff = &report["projectDiff"];
    assert_eq!(diff.as_array().unwrap().len(), 1);
    assert_eq!(diff[0]["before"], FEE);
    assert_eq!(diff[0]["after"], result.project_files().unwrap()[1].text);
    assert_eq!(original.project_files().unwrap()[1].text, FEE);
    assert_eq!(amount(&original), 5);

    let mut draft = original.project_files().unwrap();
    draft[1].text.push_str("// 新注释\r\n");
    let moved = original
        .with_project_files(&draft, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(moved.version(), original.version());
    assert!(moved.derive(&change).is_err());
    let same = moved.edit(&raise()).unwrap();
    assert_eq!(same.version(), result.version());
    assert!(
        same.project_files().unwrap()[1]
            .text
            .starts_with(&draft[1].text)
    );
}

#[test]
fn collisions_and_host_patches_fail_atomically_and_removal_withdraws_the_whole_extension() {
    for project in [false, true] {
        let original = base(project);
        let encoded = original.encode().unwrap();
        let mut collision = raise();
        for name in ["fee::existing", "fee::factor", "base::raise"] {
            collision[0]["patch"] = json!(name);
            assert!(original.edit(&collision).is_err(), "{name}");
            let batch = json!([raise()[0], collision[0]]);
            assert!(original.preview_with_conflicts(&batch).is_err(), "{name}");
        }
        assert_eq!(original.encode().unwrap(), encoded);
        let appended = original.edit(&raise()).unwrap();
        assert!(appended.edit(&raise()).is_err());
        let withdrawn = reopen(&appended.remove(&["fee"]).unwrap());
        assert_eq!(amount(&withdrawn), 2);
        for name in ["fee::existing", "fee::raise", "fee::factor"] {
            assert!(withdrawn.inspect(name).is_err(), "{name}");
        }
        if project {
            assert_eq!(withdrawn.project_files().unwrap().len(), 1);
        }
        assert_eq!(amount(&appended), 9);
    }
}

#[test]
fn original_and_appended_patches_must_each_confirm_a_recreated_target() {
    for project in [false, true] {
        let first = base(project).edit(&raise()).unwrap();
        let mut edits = json!([
            {"remove":"base"},
            {"add":BASE.replace("{ 2 }","{ 12 }"), "path":"base.fox"},
            {"retarget":"fee::existing","target":"base::amount","key":"$entry"}
        ]);
        assert!(first.edit(&edits).is_err());
        edits.as_array_mut().unwrap().push(json!(
            {"retarget":"fee::raise","target":"base::amount","key":"$entry"}
        ));
        let next = reopen(&first.edit(&edits).unwrap());
        assert_eq!(amount(&next), 19);
        let before = origin(&first, "base::amount");
        let after = origin(&next, "base::amount");
        assert_ne!(before, after);
        for name in ["fee::existing", "fee::raise"] {
            let patch = next.inspect(name).unwrap();
            assert_eq!(patch["origin"], origin(&first, name));
            assert_eq!(patch["introducedTargetOrigin"], before);
            assert_eq!(patch["editableTargetOrigin"], after);
        }
    }
}

#[test]
fn a_revised_extension_can_take_a_new_patch_and_then_edit_its_source() {
    let original = base(true);
    let revised = original
        .edit(&json!([{"revise":"fee::factor","body":"{ 6 }"}]))
        .unwrap();
    let first = reopen(&revised.edit(&raise()).unwrap());
    assert_eq!(amount(&first), 12);
    let mut draft = first.project_files().unwrap();
    let expected = FEE.replace("\t3", "\t6");
    assert!(draft[1].text.starts_with(&expected));
    let suffix = draft[1].text.strip_prefix(&expected).unwrap();
    assert_eq!(suffix.matches('4').count(), 1);
    draft[1].text = expected + &suffix.replace('4', "7");
    let second = reopen(
        &first
            .with_project_files(&draft, &Default::default(), &json!([]))
            .unwrap(),
    );
    assert_eq!(second.project_files().unwrap(), draft);
    assert_eq!(amount(&second), 15);
    assert_eq!(
        origin(&original, "fee::factor"),
        origin(&second, "fee::factor")
    );
    assert_eq!(origin(&first, "fee::raise"), origin(&second, "fee::raise"));
    assert_eq!(
        second.inspect("fee::raise").unwrap()["introducedBody"],
        first.inspect("fee::raise").unwrap()["editableBody"]
    );
}

fn standalone() -> Release {
    Release::compile_project(
        &[
            ("base.fox", BASE, false),
            ("fee.fox", "module fee : sim\nfn factor()->i32 { 3 }", true),
        ]
        .map(|(name, text, is_mod)| SourceFile {
            path: name.into(),
            text: text.into(),
            is_mod,
        }),
    )
    .unwrap()
}

#[test]
fn additional_bindings_can_target_unrelated_packages_and_be_targeted_in_turn() {
    let original = standalone();
    let first = reopen(&original.edit(&raise()).unwrap());
    assert_eq!(amount(&first), 6);
    assert_eq!(
        origin(&first, "fee::factor"),
        origin(&original, "fee::factor")
    );
    let outer = json!([{"patch":"tax::outer","target":"fee::raise","op":"scale","value":2}]);
    let second = reopen(&first.edit(&outer).unwrap());
    assert_eq!(amount(&second), 12);
    let fork = original
        .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":5}]))
        .unwrap()
        .edit(&outer)
        .unwrap();
    assert_eq!(amount(&fork), 14);
    assert_ne!(origin(&second, "tax::outer"), origin(&fork, "tax::outer"));

    let third = reopen(
        &second
            .edit(&json!([
                {"retarget":"fee::raise","target":"fee::factor","key":"$entry"},
                {"retarget":"tax::outer","target":"base::amount","key":"$entry"},
            ]))
            .unwrap(),
    );
    assert_eq!(amount(&third), 4);
    for (patch, target) in [("fee::raise", "base::amount"), ("tax::outer", "fee::raise")] {
        assert_eq!(origin(&second, patch), origin(&third, patch));
        assert_eq!(
            third.inspect(patch).unwrap()["introducedTargetOrigin"],
            origin(&second, target)
        );
    }
}

#[test]
fn batches_append_in_edit_order_and_do_not_recreate_a_removed_module() {
    let original = standalone();
    let raise = original.change(&raise()).unwrap();
    let twice = original
        .change(&json!([{"patch":"fee::twice","target":"base::amount","op":"scale","value":2}]))
        .unwrap();
    let remove = original.change(&json!([{"remove":"fee"}])).unwrap();
    assert!(
        original
            .derive_batch(&[raise.clone(), remove.clone()])
            .is_err()
    );
    assert!(original.derive_batch(&[remove, raise.clone()]).is_err());
    let (change, ordered) = original
        .preview_batch(&[raise.clone(), twice.clone()])
        .unwrap();
    let reversed = original.derive_batch(&[twice, raise]).unwrap();
    assert_eq!(
        original.derive(&change).unwrap().encode().unwrap(),
        ordered.encode().unwrap()
    );
    assert_eq!(amount(&reopen(&ordered)), 8);
    assert_eq!(amount(&reopen(&reversed)), 12);
    let replaced = original
        .change(&json!([{"remove":"base"},{"add":BASE.replace("{ 2 }","{ 3 }"),"path":"base.fox"}]))
        .unwrap();
    assert!(original.derive_batch(&[change, replaced]).is_err());
}

#[test]
fn invalid_addition_records_cannot_supply_new_origins_for_existing_declarations() {
    let first = standalone().edit(&raise()).unwrap();
    for encoded in [first.encode().unwrap(), first.encode_project().unwrap()] {
        let stored: Value = serde_json::from_str(&encoded).unwrap();
        let mut wrong_site = stored["introductions"]["fee"]["additions"][0]["decl"].clone();
        let site = &mut wrong_site["kind"]["Patch"]["site"];
        assert_eq!(*site, "Boundary");
        *site = json!({"Node":{"id":1,"whole":true}});
        for (field, forged) in [
            ("decl", wrong_site),
            ("binding", json!("0".repeat(64))),
            ("owner", json!("fee::factor")),
            (
                "decl",
                stored["introductions"]["fee"]["file"]["decls"][0].clone(),
            ),
            ("nodes", json!(0)),
        ] {
            let mut value = stored.clone();
            value["introductions"]["fee"]["additions"][0][field] = forged;
            let data = value.to_string();
            assert!(Release::decode(&data).is_err(), "{field}");
            assert!(Release::decode_project(&data).is_err(), "{field}");
        }
    }
}

#[test]
fn replacement_arity_and_adjustment_expressions_survive_republication() {
    let original = standalone();
    let first = reopen(
        &original
            .edit(&json!([
                {"revise":"fee::factor","body":"{ 7 }"},
                {"patch":"fee::rep","target":"base::sum","op":"replace","value":6},
                {"patch":"fee::floor","target":"base::amount","op":"atLeast","value":7},
                {"remove":"base"},
                {"add":format!("{BASE}fn sum(a:i32,b:i32)->i32 {{ a+b }}\n"),"path":"base.fox"},
            ]))
            .unwrap(),
    );
    assert_eq!(amount(&first), 7);
    let sum = |program: &Release| {
        program
            .instantiate()
            .unwrap()
            .invoke("base::sum", &[json!(5), json!(2)])
            .unwrap()
    };
    assert_eq!(sum(&first), 6);
    let second = reopen(
        &first
            .edit(&json!([
                {"revise":"fee::rep","body":"{ arg0 * arg1 + factor() }"},
                {"revise":"fee::floor","body":"{ 9 }"}
            ]))
            .unwrap(),
    );
    assert_eq!(sum(&second), 17);
    assert_eq!(amount(&second), 9);
    for name in ["fee::rep", "fee::floor"] {
        assert_eq!(origin(&first, name), origin(&second, name));
        assert_eq!(
            first.inspect(name).unwrap()["editableBody"],
            second.inspect(name).unwrap()["introducedBody"]
        );
    }
}

fn nested_id(program: &Release, owner: &str) -> String {
    program.inspect(owner).unwrap()["sites"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|site| site["references"].as_array().unwrap())
        .find_map(|name| name.as_str().filter(|n| n.contains("#derived")))
        .unwrap()
        .to_owned()
}

#[test]
fn identical_closures_in_indirect_advice_follow_their_own_clause_origin() {
    let root = standalone().without_project();
    let fork = |n| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let outer = first
            .edit(&json!([{"patch":"tax::outer","target":"fee::raise","op":"scale","value":2}]))
            .unwrap();
        let changed = reopen(&outer.edit(&json!([{"revise":"tax::outer","body":"{ let f = fn(x:i32) { x+10 }; f(arg0) }"}])).unwrap());
        assert_eq!(amount(&changed), 12 + n);
        let nested = nested_id(&changed, "tax::outer");
        let revised = reopen(
            &changed
                .edit(&json!([{"revise":nested,"body":"{ x+15 }"}]))
                .unwrap(),
        );
        assert_eq!(amount(&revised), 17 + n);
        let moved = reopen(
            &revised
                .edit(&json!([{"retarget":"tax::outer","target":"base::amount","key":"$entry"}]))
                .unwrap(),
        );
        assert_eq!(origin(&changed, &nested), origin(&revised, &nested));
        assert_eq!(origin(&changed, &nested), origin(&moved, &nested));
        (
            origin(&changed, "tax::outer"),
            nested.clone(),
            origin(&changed, &nested),
        )
    };
    let (left, left_key, left_nested) = fork(4);
    let (right, right_key, right_nested) = fork(8);
    assert_eq!(left_key, right_key);
    assert_ne!(left, right);
    assert_ne!(left_nested["change"], right_nested["change"]);
}

#[test]
fn nested_closures_in_appended_advice_keep_their_lexical_origin() {
    let root = standalone();
    let fork = |n| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let changed = reopen(&first.edit(&json!([{"revise":"fee::raise","body":"{ let f = fn(x:i32) { x+10 }; f(arg0) }"}])).unwrap());
        assert_eq!(amount(&changed), 12);
        let nested = nested_id(&changed, "fee::raise");
        let revised = reopen(
            &changed
                .edit(&json!([{"revise":nested,"body":"{ x+15 }"}]))
                .unwrap(),
        );
        assert_eq!(amount(&revised), 17);
        assert_eq!(origin(&changed, &nested), origin(&revised, &nested));
        origin(&changed, &nested)
    };
    assert_ne!(fork(4), fork(8));
}

#[test]
fn indirect_users_keep_their_branch_across_moves_and_reopening() {
    let root = standalone();
    let fork = |n| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let stacked = reopen(
            &first
                .edit(&json!([
                    {"patch":"adjust::end","target":"tax::outer","op":"add","value":1},
                    {"patch":"tax::outer","target":"fee::raise","op":"scale","value":2},
                ]))
                .unwrap(),
        );
        assert_eq!(amount(&stacked), (2 + n) * 2 + 1);
        let moved = reopen(
            &stacked
                .edit(&json!([
                    {"retarget":"adjust::end","target":"fee::factor","key":"$entry"},
                    {"remove":"tax"},
                ]))
                .unwrap(),
        );
        assert_eq!(amount(&moved), 2 + n);
        assert_eq!(
            origin(&stacked, "adjust::end"),
            origin(&moved, "adjust::end")
        );
        origin(&moved, "adjust::end")
    };
    assert_ne!(fork(4), fork(5));
}

#[test]
fn advice_on_a_nested_closure_distinguishes_its_indirect_users_across_branches() {
    let root = standalone().without_project();
    let fork = |n| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let revised = first
            .edit(&json!([{
                "revise":"fee::raise","body":"{ let f=fn(x:i32){ #seed (x+10) }; f(arg0) }"
            }]))
            .unwrap();
        let nested = nested_id(&revised, "fee::raise");
        let outer = revised
            .edit(&json!([{
                "patch":"tax::outer","target":nested,"key":"seed","op":"scale","value":2
            }]))
            .unwrap();
        let stacked = reopen(
            &outer
                .edit(&json!([{
                    "patch":"adjust::end","target":"tax::outer","key":"$entry","op":"add","value":1
                }]))
                .unwrap(),
        );
        assert_eq!(amount(&stacked), 25);
        let moved = reopen(
            &stacked
                .edit(&json!([
                    {"retarget":"adjust::end","target":"fee::factor","key":"$entry"},
                    {"remove":"tax"}
                ]))
                .unwrap(),
        );
        assert_eq!(amount(&moved), 12);
        assert_eq!(
            origin(&moved, "adjust::end"),
            origin(&stacked, "adjust::end")
        );
        assert_eq!(
            moved.inspect("adjust::end").unwrap()["introducedTargetOrigin"],
            origin(&stacked, "tax::outer")
        );
        [nested.as_str(), "tax::outer", "adjust::end"].map(|name| origin(&stacked, name))
    };
    let left = fork(4);
    let right = fork(8);
    for (i, name) in ["nested", "tax::outer", "adjust::end"].iter().enumerate() {
        assert_ne!(left[i], right[i], "{name}");
    }
}

#[test]
fn module_and_state_origins_include_the_selected_append_without_changing_old_roots() {
    let root = standalone()
        .without_project()
        .edit(&json!([
            {"remove":"fee"},
            {"add":"module fee : sim\nvar saved:i32=0\nfn factor()->i32 { 3 }","path":"fee.fox"}
        ]))
        .unwrap();
    let fork = |n| {
        let added = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let fresh = reopen(&added.edit(&json!([{"add":"module tax : sim\nvar counter:i32=0\npatch outer on fee.raise { map(v){v*2} }","path":"tax.fox"}])).unwrap());
        assert_eq!(origin(&fresh, "fee::saved"), origin(&root, "fee::saved"));
        Migration::default()
            .validate_origins(&root, &fresh)
            .unwrap();
        let moved = reopen(
            &fresh
                .edit(&json!([{"retarget":"tax::outer","target":"base::amount","key":"$entry"}]))
                .unwrap(),
        );
        Migration::default()
            .validate_origins(&fresh, &moved)
            .unwrap();
        for name in ["tax::*", "tax::counter", "tax::outer"] {
            assert_eq!(
                fresh.inspect(name).unwrap()["origin"],
                moved.inspect(name).unwrap()["origin"]
            );
        }
        fresh
    };
    let left = fork(4);
    let right = fork(8);
    assert!(
        matches!(Migration::default().validate_origins(&left,&right), Err(Error::Blocked(why)) if why.len()==1 && why[0].contains("tax::counter"))
    );
    assert_ne!(
        left.inspect("tax::*").unwrap()["origin"],
        right.inspect("tax::*").unwrap()["origin"]
    );
    assert_ne!(
        origin(&left, "tax::counter"),
        origin(&right, "tax::counter")
    );
}

#[test]
fn order_dependencies_see_the_selected_append_but_ignore_unrelated_ones() {
    let root = standalone().without_project();
    let fork = |x, y| {
        let added = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":x}]))
            .unwrap();
        let more = added
            .edit(&json!([{"patch":"fee::other","target":"fee::factor","op":"add","value":y}]))
            .unwrap();
        let next=reopen(&more.edit(&json!([
            {"add":"module tax : sim\npatch late on base.amount { order after fee.raise\n map(v){ v*2 } }","path":"tax.fox"},
            {"add":"module charge : sim\nfn rate()->i32 { fee.factor() }","path":"charge.fox"}
        ])).unwrap());
        (origin(&next, "tax::late"), origin(&next, "charge::rate"))
    };
    let left = fork(4, 5);
    let right = fork(8, 5);
    let other = fork(4, 6);
    assert_eq!(left, other);
    assert_eq!(left.1, right.1);
    assert_ne!(left.0, right.0);
}

#[test]
fn a_single_batch_can_bind_new_modules_and_appended_targets_both_ways() {
    let root = standalone().without_project();
    let fork = |value| {
        let next = reopen(&root.edit(&json!([
            {"patch":"fee::bonus","target":"tax::total","op":"add","value":3},
            {"add":"module tax : sim\nfn total()->i32 { 9 }\npatch outer on fee.raise {map(v){v*2}}","path":"tax.fox"},
            {"patch":"fee::raise","target":"base::amount","op":"add","value":value}
        ])).unwrap());
        assert_eq!(amount(&next), (2 + value) * 2);
        assert_eq!(
            next.instantiate()
                .unwrap()
                .invoke("tax::total", &[])
                .unwrap(),
            12
        );
        let moved = reopen(
            &next
                .edit(&json!([
                    {"retarget":"fee::bonus","target":"base::amount","key":"$entry"},
                    {"retarget":"tax::outer","target":"tax::total","key":"$entry"}
                ]))
                .unwrap(),
        );
        assert_eq!(amount(&moved), 5 + value);
        let detached = reopen(&moved.remove(&["fee"]).unwrap());
        assert_eq!(
            detached
                .instantiate()
                .unwrap()
                .invoke("tax::total", &[])
                .unwrap(),
            18
        );
        for name in ["tax::total", "tax::outer"] {
            assert_eq!(origin(&detached, name), origin(&next, name));
        }
        origin(&detached, "tax::total")
    };
    assert_ne!(fork(4), fork(8));
}

#[test]
fn inactive_advice_still_binds_the_selected_addition() {
    let root = standalone().without_project();
    let fork = |value| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":value}]))
            .unwrap();
        let inactive=reopen(&first.edit(&json!([{"add":"module tax : sim\nvar counter:i32=0\npatch outer when false on fee.raise { map(v){v*2} }","path":"tax.fox"}])).unwrap());
        assert_eq!(amount(&inactive), 2 + value);
        let active = reopen(
            &inactive
                .edit(&json!([{"revise":"tax::outer","condition":true,"body":"{ true }"}]))
                .unwrap(),
        );
        assert_eq!(amount(&active), (2 + value) * 2);
        assert_eq!(
            origin(&inactive, "tax::counter"),
            origin(&active, "tax::counter")
        );
        origin(&active, "tax::counter")
    };
    assert_ne!(fork(4), fork(8));
}

#[test]
fn consumers_without_an_explicit_group_keep_their_published_origin() {
    let first = standalone().edit(&raise()).unwrap();
    let current = first
        .edit(&json!([{"patch":"tax::outer","target":"fee::raise","op":"scale","value":2}]))
        .unwrap();
    let mut stored: Value =
        serde_json::from_str(&current.without_project().encode().unwrap()).unwrap();
    let explicit = stored["introductions"]
        .as_object_mut()
        .unwrap()
        .remove("tax")
        .unwrap();
    assert_eq!(
        explicit["group"][0]["additions"]["fee::raise"],
        stored["introductions"]["fee"]["additions"][0]["batch"]
    );
    let implicit = Release::decode(&stored.to_string()).unwrap();
    assert_ne!(implicit.version(), current.version());
    assert_ne!(origin(&implicit, "tax::outer"), origin(&current, "tax::outer"));

    // 用 3c71427 对同一批编辑调用 without_project().encode()，保留当时的 .fx 路径。
    let old = Release::decode(include_str!("fixtures/consumer-3c71427.json")).unwrap();
    assert_eq!(
        old.version(),
        "9548fb96249a7122b072d5e37e51238d48c220d494c41652b193c0baee8a1d95"
    );
    assert_eq!(
        old.inspect("tax::*").unwrap()["origin"],
        "16df2754ac9768b36ec986481a08daa7937b4b935f9a0afa6cfe86136c588047"
    );
    assert_eq!(
        origin(&old, "tax::outer")["change"],
        "e2885f2d728e4db5973a2a098d98e26f93b5899b6030b354e04ab36edf170d2f"
    );
    for release in [&old, &implicit] {
        let added = reopen(
            &release
                .edit(&json!([{"patch":"fee::extra","target":"tax::outer","op":"add","value":1}]))
                .unwrap(),
        );
        assert_eq!(amount(&added), 13);
        assert_eq!(origin(&added, "tax::outer"), origin(release, "tax::outer"));
    }
}

#[test]
fn an_initial_mutual_group_keeps_its_append_binding_as_a_whole() {
    let root = standalone().without_project();
    let fork = |n| {
        let first = root
            .edit(&json!([{"patch":"fee::raise","target":"base::amount","op":"add","value":n}]))
            .unwrap();
        let linked = reopen(&first.edit(&json!([
            {"add":"module scale : sim\nfn cost()->i32 { tax.one()+1 }","path":"scale.fox"},
            {"add":"module tax : sim\nfn one()->i32 { 1 }\npatch outer on fee.raise { map(v){v*scale.cost()} }","path":"tax.fox"}
        ])).unwrap());
        let revised = reopen(
            &linked
                .edit(&json!([{"revise":"tax::one","body":"{ 2 }"}]))
                .unwrap(),
        );
        assert_eq!(amount(&linked), (2 + n) * 2);
        assert_eq!(amount(&revised), (2 + n) * 3);
        assert_eq!(
            origin(&linked, "scale::cost"),
            origin(&revised, "scale::cost")
        );
        origin(&linked, "scale::cost")
    };
    assert_ne!(fork(4), fork(8));
}
