//! 常量和状态初值只在装载期求值。初值中的某个位置和声明边界分别接受变更。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

fn base(text: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "absent/config.fox".into(),
        text: text.into(),
        is_mod: false,
    }])
    .unwrap()
}
fn edited(old: &Release, edits: Value) -> Release {
    Release::decode(&old.edit(&edits).unwrap().encode().unwrap()).unwrap()
}
fn read(program: &Release) -> Value {
    program
        .instantiate()
        .unwrap()
        .invoke("config::read", &[])
        .unwrap()
}

const CALC: &str = "module config : sim
fn part(n:i32)->i32 { n+1 }
const amount:i32 = #leaf part(1) * 2
var count:i32 = #initial part(amount)
fn read()->i32 { count }";

#[test]
fn local_adjustments_do_not_also_adjust_the_whole_initial_value() {
    let root = base(CALC);
    let next = edited(
        &root,
        json!([{"add":"module pricing : sim
patch term on config.amount at #leaf { add 3 }
patch offset on config.count at #initial { add 4 }"}]),
    );
    assert_eq!(read(&root), 5);
    assert_eq!(read(&next), 15);
    let further = edited(
        &next,
        json!([{"add":"module shipping : sim
patch total on config.amount { add 1 }"}]),
    );
    assert_eq!(read(&further), 16);
}

#[test]
fn expression_call_and_definition_layers_nest_in_the_declared_order() {
    let root = base(CALC);
    let wrap = "module pricing : sim
fn scale(x:i32)->i32 { x*2 }
patch term on config.amount at call part { around(n) { scale(next(n)) } }
patch total on config.count { around { next()+10 } }";
    let first = edited(&root, json!([{"add":wrap}]));
    let second = edited(
        &first,
        json!([{"add":"module cart : sim
patch plus on pricing.term at call scale { around(x) { next(x)+3 } }"}]),
    );
    assert_eq!(read(&first), 19);
    assert_eq!(read(&second), 25);
    assert!(second.remove(&["pricing"]).is_err());
}

#[test]
fn a_folded_value_waits_for_its_new_dependencies_before_becoming_visible() {
    let root = base(
        "module config : sim
const amount:i32 = 2
fn extra()->i32 { 4 }
const fee:i32 = extra()
var count:i32 = amount+1
fn read()->i32 { count }",
    );
    let first = edited(
        &root,
        json!([{"add":"module pricing : sim
patch term on config.amount { around { next()+config.fee } }"}]),
    );
    assert_eq!(read(&first), 7);
    let second = edited(&first, json!([{"revise":"config::extra","body":"{ 9 }"}]));
    assert_eq!(read(&second), 12);
    assert_eq!(read(&second.remove(&["pricing"]).unwrap()), 3);
}

#[test]
fn declaration_advice_can_skip_a_faulting_initializer() {
    let root = base(
        "module config : sim
const amount:i32 = 2
var count:i32 = amount+1
fn read()->i32 { count }",
    );
    let revised = edited(
        &root,
        json!([
            {"revise":"config::amount","body":"{ 4 / 0 }"},
            {"add":"module pricing : sim
        patch intercept on config.amount { replace { 8 } }"}
        ]),
    );
    assert_eq!(read(&revised), 9);
}

#[test]
fn typed_structural_selectors_can_open_a_folded_record_and_a_boolean() {
    let root = base(
        "module config : sim
struct Options { tax:i32, fee:i32 }
var options:Options = Options { tax:3, fee:4 }
const enabled:bool = false
fn read()->i32 { if enabled { options.tax*10+options.fee } else { 0 } }",
    );
    let edits = json!([{"add":"module pricing : sim
patch term on config.options at record > field tax > lit 3 { add 5 }
patch active on config.enabled { map(flag) { flag == false } }"}]);
    let revised = edited(&root, edits);
    assert_eq!(read(&root), 0);
    assert_eq!(read(&revised), 84);
    assert_eq!(read(&revised.remove(&["pricing"]).unwrap()), 0);
}

#[test]
fn a_generic_state_initializer_uses_the_same_patch_for_each_concrete_root() {
    let root = base(
        "module config : sim
var count<T>:i32 = 3
fn read()->i32 { count<i32>*10+count<bool> }",
    );
    let revised = edited(
        &root,
        json!([{"add":"module pricing : sim
patch double on config.count { around { 2 * next() } }"}]),
    );
    assert_eq!(read(&root), 33);
    assert_eq!(read(&revised), 66);
}

#[test]
fn applying_a_new_initializer_does_not_replay_it_on_an_existing_instance() {
    use faux_pipeline::evolution::{Migration, Revision};
    let root = base(
        "module config : sim
var count:i32 = 2
fn increment()->i32 { count+=1; count }
fn read()->i32 { count }",
    );
    let delta = root
        .change(&json!([{"add":"module pricing : sim
patch term on config.count { around { next()*10 } }"}]))
        .unwrap();
    let target = root.derive(&delta).unwrap();
    let revision = Revision::from_release(&target).unwrap();
    for (migration, expected) in [
        (Migration::default(), 3),
        (Migration::default().initialize("config::count"), 20),
    ] {
        let mut instance = root.instantiate().unwrap();
        assert_eq!(instance.invoke("config::increment", &[]).unwrap(), 3);
        let plan = instance
            .prepare_change(&root, &delta, &revision, migration)
            .unwrap();
        instance.adopt(&plan).unwrap();
        assert_eq!(instance.invoke("config::read", &[]).unwrap(), expected);
    }
    assert_eq!(read(&target), 20);
}

#[test]
fn loading_an_initializer_rechecks_the_woven_effects_from_the_typed_graph() {
    let root = base(
        "module config : sim
const amount:i32 = 2
var count:i32 = 1
fn get()->i32 { 7 }",
    );
    for (operation, expected) in [("yield", "不可挂起入口"), ("config.count+=1", "世界效果")]
    {
        let change =
            format!("module update : sim\npatch term on config.get {{ before {{ {operation} }} }}");
        let edited = edited(&root, json!([{"add":change}]));
        for destination in ["amount", "count"] {
            let mut modules = edited.modules().to_vec();
            modules[1].patches[0].target.decl.name = destination.into();
            let binding = modules[1]
                .imports
                .iter_mut()
                .find(|i| i.anchor.is_some())
                .unwrap();
            binding.target.name = destination.into();
            binding.kind = match destination {
                "count" => faux::core::Kind::Resource,
                _ => faux::core::Kind::Constant,
            };
            let error = faux_pipeline::link::link(modules, None).err().unwrap();
            assert!(
                error.contains(expected) && error.contains(destination),
                "{error}"
            );
        }
    }
}

#[test]
fn state_bodies_can_switch_between_defaults_and_checked_expressions() {
    use faux_pipeline::evolution::{Migration, Revision};
    let root = base(
        "module config : sim
var count:i32 = default
fn part(n:i32)->i32 { n+1 }
fn increment()->i32 { count+=1; count }
fn read()->i32 { count }",
    );
    let initial = root.inspect("config::count").unwrap();
    assert_eq!(initial["editableBody"], json!({"default":true}));
    let edits = json!([{"revise":"config::count","body":"{ #seed part(6) }"},
        {"add":"module pricing : sim\npatch term on config.count at #seed { around(n) { next(n)*2 } }"}]);
    let delta = root.change(&edits).unwrap();
    let revised = edited(&root, edits);
    let revision = Revision::from_release(&revised).unwrap();
    assert_eq!(read(&root), 0);
    assert_eq!(read(&revised), 14);
    let body = revised.inspect("config::count").unwrap();
    assert_eq!(body["origin"], initial["origin"]);
    assert_ne!(body["revision"], initial["revision"]);
    assert_eq!(body["introducedBody"], initial["editableBody"]);
    assert!(body["editableBody"]["block"].is_object());
    assert!(
        revised
            .edit(&json!([{"revise":"config::count","body":body["introducedBody"]}]))
            .is_err()
    );
    let restored = edited(
        &revised,
        json!([{"remove":"pricing"},{"revise":"config::count","body":body["introducedBody"]}]),
    );
    assert_eq!(read(&restored), 0);
    let again = edited(
        &restored,
        json!([{"revise":"config::count","body":body["editableBody"]}]),
    );
    assert_eq!(read(&again), 7);
    for (migration, expected) in [
        (Migration::default(), 1),
        (Migration::default().initialize("config::count"), 14),
    ] {
        let mut instance = root.instantiate().unwrap();
        assert_eq!(instance.invoke("config::increment", &[]).unwrap(), 1);
        let plan = instance
            .prepare_change(&root, &delta, &revision, migration)
            .unwrap();
        instance.adopt(&plan).unwrap();
        assert_eq!(instance.invoke("config::read", &[]).unwrap(), expected);
    }
    for invalid in [
        json!({"default":true}),
        json!({"default":false}),
        json!({"default":true,"other":1}),
        json!("{ false }"),
        json!("{ read() }"),
        json!("{ count=2; 5 }"),
        json!("{ yield; 4 }"),
    ] {
        assert!(
            root.edit(&json!([{"revise":"config::count","body":invalid}]))
                .is_err(),
            "{invalid}"
        );
    }
    assert!(
        root.edit(&json!([{"revise":"config::part","body":initial["editableBody"]}]))
            .is_err()
    );
}

#[test]
fn initializer_revisions_preserve_generic_roots_and_lexical_dependencies() {
    let root = base(
        "module config : sim
var count<T>:i32 = 3
fn part(n:i32)->i32 { n+1 }
fn read()->i32 { count<i32>*10+count<bool> }",
    );
    let first = edited(
        &root,
        json!([{"revise":"config::count","body":"{ part(6) }"}]),
    );
    let second = edited(&first, json!([{"revise":"config::part","body":"{ n-1 }"}]));
    let state = second.inspect("config::count").unwrap();
    let back = edited(
        &second,
        json!([{"revise":"config::count","body":state["introducedBody"]}]),
    );
    for (program, expected) in [(&root, 33), (&first, 77), (&second, 55), (&back, 33)] {
        assert_eq!(read(program), expected);
        assert_eq!(
            program.inspect("config::count").unwrap()["origin"],
            state["origin"]
        );
    }
}

#[test]
fn querying_one_resource_read_names_the_editable_value_and_never_retargets_another_root() {
    let source = "module config : sim
var count:i32=3
var other:i32=9
fn read()->i32 {count}
fn tagged()->i32 { #fee count }
fn put(n:i32){count=n}";
    let root = base(source);
    let info = root.inspect("config::count").unwrap();
    for target in ["config::read", "config::tagged"] {
        let uses = info["uses"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|site| site["owner"] == target)
            .collect::<Vec<_>>();
        assert_eq!(uses.len(), 1, "{info}");
        let site = uses[0];
        let patch = json!([{"patch":"extras::fee","target":site["owner"],"key":site["key"],"op":"add","value":2}]);
        let revised = root.edit(&patch).unwrap_or_else(|e| panic!("{patch} {e}"));
        let mut instance = revised.instantiate().unwrap();
        assert_eq!(instance.invoke(target, &[]).unwrap(), 5);
        instance.invoke("config::put", &[json!(6)]).unwrap();
        assert_eq!(instance.invoke(target, &[]).unwrap(), 8);
        let mut revise = json!([{"revise":target,"body":"{ #fee other }"}]);
        let report = revised
            .preview_with_conflicts(&revise)
            .err()
            .unwrap_or_else(|| panic!("silent rebind {target}"));
        let proposal = report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["valid"] == true)
            .unwrap_or_else(|| panic!("{report}"));
        assert_eq!(proposal["references"], json!(["config::other"]));
        revise[0]["targets"] = proposal["targets"].clone();
        let moved = edited(&revised, revise);
        assert_eq!(
            moved.instantiate().unwrap().invoke(target, &[]).unwrap(),
            11
        );
        let mut anonymous = json!([{"revise":target,"body":"{ count }"}]);
        let report = moved.preview_with_conflicts(&anonymous).err().unwrap();
        let proposal = report["selectors"][0]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["valid"] == true)
            .unwrap_or_else(|| panic!("{report}"));
        assert_eq!(proposal["references"], json!(["config::count"]));
        anonymous[0]["targets"] = proposal["targets"].clone();
        assert_eq!(
            edited(&moved, anonymous)
                .instantiate()
                .unwrap()
                .invoke(target, &[])
                .unwrap(),
            5
        );
    }
    assert_eq!(read(&root), 3);
}

#[test]
fn a_tag_on_a_generic_resource_read_keeps_its_type_argument() {
    let source = "module config : sim
var count<T>:i32=1
fn read()->i32 {#fee count<i32>}
fn run()->i32 {count<i32> = 3; count<bool> = 9; read()}";
    let program = base(source);
    let with_fee = edited(
        &program,
        json!([{"patch":"more::fee","target":"config::read","key":"fee","op":"add","value":2}]),
    );
    let run = |p: &Release| p.instantiate().unwrap().invoke("config::run", &[]).unwrap();
    assert_eq!(run(&with_fee), 5);
    let mut edit = json!([{"revise":"config::read","body":"{ #fee count<bool> }"}]);
    let conflict = with_fee.preview_with_conflicts(&edit).err().unwrap();
    let candidate = conflict["selectors"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["valid"] == true && c["key"] == "fee")
        .unwrap_or_else(|| panic!("{conflict}"));
    edit[0]["targets"] = candidate["targets"].clone();
    assert_eq!(run(&edited(&with_fee, edit)), 11);
}
