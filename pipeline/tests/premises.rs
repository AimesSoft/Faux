#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux_exec::{
    abi::{Domain, EntryKey, EntryKind, Fact, Fields, Layout, Meter, Names},
    ir::{Config, Program},
};
use faux_mid::facts::NoFacts;
use faux_pipeline::premises;

fn config() -> Config {
    let layouts: Names<Layout> = [
        ("bool".to_owned(), Layout::Bool),
        ("i32".to_owned(), Layout::I32),
        ("i64".to_owned(), Layout::I64),
        ("Ints".to_owned(), Layout::Array("i32".to_owned())),
        (
            "Pair".to_owned(),
            Layout::Record(Fields::from([
                ("x".to_owned(), "i32".to_owned()),
                ("y".to_owned(), "i32".to_owned()),
            ])),
        ),
        (
            "Sum".to_owned(),
            Layout::Sum(Names::from([
                ("none".to_owned(), "unit".to_owned()),
                ("some".to_owned(), "i32".to_owned()),
            ])),
        ),
        (
            "Nest".to_owned(),
            Layout::Record(Fields::from([
                ("p".to_owned(), "Pair".to_owned()),
                ("bag".to_owned(), "Ints".to_owned()),
                ("maybe".to_owned(), "Sum".to_owned()),
                ("id".to_owned(), "Id<base::Stock>".to_owned()),
            ])),
        ),
        ("unit".to_owned(), Layout::Record(Fields::new())),
        (
            "Id<base::Stock>".to_owned(),
            Layout::RegistryId(vec!["base::Stock::coin".to_owned()]),
        ),
    ]
    .into_iter()
    .collect();
    Config {
        session: "facts".into(),
        entry: "main".into(),
        layouts,
        closure_targets: None,
        order: Names::new(),
        transient: Default::default(),
        resources: Names::new(),
        components: Names::new(),
        installed: vec![],
        before_resume: None,
        budget: 8,
        fuel: 4,
    }
}

fn program() -> Program {
    let text = r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",0]
main:1 - Return "n""#;
    format!("{}\n{text}", serde_json::to_string(&config()).unwrap())
        .parse()
        .unwrap()
}

#[test]
fn recursion_is_an_opt_in_backend_fact_recomputed_after_a_callee_edit() {
    use faux_exec::abi::{Binding, Premise, SessionPlan, Version};
    use faux_pipeline::{premises::Flavor, release::Release};

    let release = Release::compile(&[faux::SourceFile {
        path: "chain.fox".into(),
        text: "module chain : sim
               fn probe(n:i32) -> i32 { step(n) }
               fn step(n:i32) -> i32 { tail(n) }
               fn tail(n:i32) -> i32 { n }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let edited = release
        .edit(&serde_json::json!([{
            "revise":"chain::tail", "body":"{ if n == 0 { 0 } else { step(n - 1) + 1 } }"
        }]))
        .unwrap();
    let before = release.load_program(Default::default()).unwrap();
    let mut after = edited.load_program(Default::default()).unwrap();
    let step = Fact::Recursive("chain::step".into());
    let probe = Fact::Recursive("chain::probe".into());
    assert!(faux_pipeline::backend_fact(&step));
    assert_eq!(
        before.schemas()["chain::step"],
        after.schemas()["chain::step"]
    );
    assert_eq!(
        premises::fact_value(&before.program, &step).as_deref(),
        Some("false")
    );
    assert_eq!(
        premises::fact_value(&after.program, &step).as_deref(),
        Some("true")
    );
    let absent = Fact::Recursive("chain::removed".into());
    assert_eq!(premises::fact_value(&after.program, &absent), None);
    for flavor in [Flavor::Full, Flavor::Open] {
        let all = after.version_premises(flavor).unwrap();
        assert!(
            !all.values()
                .flatten()
                .any(|s| matches!(s.premise.key, Fact::Recursive(_)))
        );
    }

    let entry = EntryKey {
        region: "chain::probe".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    };
    let plan = SessionPlan {
        session: after.program.config.session.clone(),
        entries: vec![(entry.clone(), Binding::Signed("signed".into()))],
    };
    let version = Version {
        symbol: "signed".into(),
        entry,
        requires: vec![
            Premise::new(step.clone(), "false".into()),
            Premise::new(probe.clone(), "false".into()),
        ],
        direct_edges: vec![],
    };
    let mut versions = Names::from([("signed".into(), version)]);
    assert_eq!(before.derived_backend_facts(&versions)[&step], "false");
    let facts = after.derived_backend_facts(&versions);
    assert_eq!(facts[&step], "true");
    assert_eq!(facts[&probe], "false");
    assert!(premises::semantic_values(&after, &versions).is_empty());
    let publish = |loaded: &mut faux_pipeline::Loaded, versions: &Names<Version>| {
        loaded.publish_backend(
            plan.clone(),
            &Names::new(),
            &Names::new(),
            &Default::default(),
            versions,
            "edit",
        )
    };
    assert!(
        publish(&mut after, &versions)
            .unwrap_err()
            .contains("Recursive")
    );
    assert!(after.backend_plan().is_none());
    versions.get_mut("signed").unwrap().requires[0].expected = "true".into();
    publish(&mut after, &versions).unwrap();
    versions
        .get_mut("signed")
        .unwrap()
        .requires
        .push(Premise::new(absent.clone(), "false".into()));
    assert!(!after.derived_backend_facts(&versions).contains_key(&absent));
    assert!(publish(&mut after, &versions).is_err());
    assert_eq!(after.published_backend().unwrap().1.values()[&step], "true");
}

#[test]
fn whole_causes_include_nested_layouts_and_sum_variants() {
    let program = program();
    let facts = premises::whole_because(&program, &"Nest".into());
    for expected in [
        Fact::Layout("Nest".into()),
        Fact::Layout("Pair".into()),
        Fact::Layout("Ints".into()),
        Fact::Variants("Sum".into()),
        Fact::Layout("unit".into()),
    ] {
        assert!(facts.contains(&expected), "{expected:?}: {facts:?}");
    }
    assert!(!facts.contains(&Fact::Layout("Sum".into())));
    // 注册表编号占一字，条目增减不改平铺；条目清单由折叠位点的 `Registry` 前提承担。
    assert!(!facts.contains(&Fact::Registry("base::Stock".into())));
    let unique: std::collections::BTreeSet<_> = facts.iter().collect();
    assert_eq!(unique.len(), facts.len());
}

#[test]
fn recursive_environment_facts_still_include_siblings_and_the_captured_layout() {
    let mut program = program();
    let fields = |data: &str| Layout::Record(Fields::from([
        ("callback".into(), "Sum".into()),
        ("data".into(), data.into()),
    ]));
    program.config.layouts.extend([
        ("Sum".into(), Layout::Sum(Names::from([
            ("wrap".into(), "Environment".into()),
            ("zero".into(), "Pair".into()),
        ]))),
        ("Environment".into(), Layout::Array("Captures".into())),
        ("Captures".into(), fields("i32")),
    ]);
    let fact = Fact::Whole("Sum".into());
    let before = premises::fact_value(&program, &fact).unwrap();
    let causes = premises::whole_because(&program, &"Sum".into());
    for name in ["Pair", "Captures"] {
        assert!(causes.contains(&Fact::Layout(name.into())));
    }
    program.config.layouts.insert("Captures".into(), fields("i64"));
    let after = premises::fact_value(&program, &fact).unwrap();
    assert_ne!(before, after);
    program.config.layouts.insert("Pair".into(), Layout::I32);
    assert_ne!(after, premises::fact_value(&program, &fact).unwrap());
}

#[test]
fn whole_value_ignores_registry_entries() {
    let program = program();
    let before = premises::fact_value(&program, &Fact::Whole("Nest".into())).unwrap();
    let mut changed = program.clone();
    changed.config.layouts.insert(
        "Id<base::Stock>".into(),
        Layout::RegistryId(vec!["base::Stock::coin".into(), "addon::Stock::gem".into()]),
    );
    let after = premises::fact_value(&changed, &Fact::Whole("Nest".into())).unwrap();
    assert_eq!(before, after);
}

#[test]
fn unit_enum_records_take_variants_as_causes() {
    let mut program = program();
    program.config.layouts.insert(
        "Mood".into(),
        Layout::Record(Fields::from([("$tag".to_owned(), "i32".to_owned())])),
    );
    let facts = premises::whole_because(&program, &"Mood".into());
    assert!(facts.contains(&Fact::Variants("Mood".into())), "{facts:?}");
    assert!(!facts.contains(&Fact::Layout("Mood".into())), "{facts:?}");
    let variants = Fact::Variants("Mood".into());
    for names in [["Low", "High"], ["High", "Low"]] {
        program.config.layouts.insert(
            "Mood".into(),
            Layout::Record(Fields::unit_enum(names.map(str::to_owned))),
        );
        assert_eq!(premises::fact_value(&program, &variants), Some(serde_json::to_string(&names).unwrap()));
    }
}

#[test]
fn whole_value_includes_nested_member_changes() {
    let program = program();
    let before = premises::fact_value(&program, &Fact::Whole("Nest".into())).unwrap();
    let mut changed = program.clone();
    let Layout::Record(fields) = changed.config.layouts.get_mut("Pair").unwrap() else {
        panic!()
    };
    fields.insert("z".into(), "i64".into());
    let after = premises::fact_value(&changed, &Fact::Whole("Nest".into())).unwrap();
    assert_ne!(before, after);
}

#[test]
fn offset_field_and_closed_causes_follow_their_dependencies() {
    let program = program();
    // `Nest` 的成员按声明序是 p、bag、maybe、id：排在 maybe 前面的是 p 与 bag。
    let offset = premises::offset_because(&program, &"Nest".into(), &"maybe".into());
    assert!(offset.contains(&Fact::Layout("Nest".into())));
    assert!(offset.contains(&Fact::Layout("Pair".into())));
    assert!(offset.contains(&Fact::Layout("Ints".into())));
    assert!(!offset.contains(&Fact::Variants("Sum".into())));
    assert_eq!(
        premises::field_because(&"Pair".into(), &"x".into()),
        vec![
            Fact::Field("Pair".into(), "x".into()),
            Fact::Layout("Pair".into())
        ]
    );
    assert_eq!(
        premises::closed_because(&"Sum".into()),
        vec![Fact::Variants("Sum".into())]
    );
}

#[test]
fn offset_value_requires_a_fixed_word_layout() {
    let program = program();
    assert_eq!(
        premises::fact_value(&program, &Fact::Offset("Pair".into(), "x".into())),
        Some(serde_json::to_string(&(0u64, "i32".to_owned())).unwrap())
    );
    assert_eq!(
        premises::fact_value(&program, &Fact::Offset("Pair".into(), "y".into())),
        Some(serde_json::to_string(&(1u64, "i32".to_owned())).unwrap())
    );
    assert_eq!(
        premises::fact_value(&program, &Fact::Offset("Nest".into(), "p".into())),
        None
    );
}

#[test]
fn instantiated_region_causes_use_declaration_facts() {
    let mut program = program();
    let mut region = program.regions["main"].clone();
    let instantiated = "base::id#[\"i32\"]";
    for step in &mut region.steps {
        step.site.node = serde_json::json!(["base::id", step.site.node, []]).to_string();
    }
    program.regions.insert(instantiated.to_owned(), region);
    let (_, record) =
        faux_mid::build::function_with(&program, instantiated, &NoFacts);
    let expanded = premises::expand(&program, &instantiated.to_owned(), &record, |_| {
        Some("value".to_owned())
    });
    let identity = expanded
        .iter()
        .find(|premise| matches!(premise.key, Fact::Region(_)))
        .unwrap();
    let entry = EntryKey {
        region: instantiated.to_owned(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    };
    let callee = premises::callee_because(&program, &entry);
    for fact in [
        Fact::Body("base::id".into()),
        Fact::Layers("base::id".into()),
        Fact::Effects("base::id".into()),
    ] {
        assert!(identity.because.contains(&fact), "{fact:?}: {:?}", identity.because);
        assert!(callee.contains(&fact), "{fact:?}: {callee:?}");
    }
    assert!(!identity.because.contains(&Fact::Body(instantiated.to_owned())));
    assert!(!callee.contains(&Fact::Body(instantiated.to_owned())));
}

#[test]
fn lowered_sites_and_region_identities_use_declarations() {
    let directory = std::env::temp_dir().join(format!("faux-facts-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    faux::emit::write(
        &[support::runner(), faux::SourceFile {
            path: "base.fox".into(),
            is_mod: false,
            text: r#"module base : sim; use std.game.*
phase p
const step: fix = 0.5
struct Item { n: i32 }
registry Stock: Item
define Stock.coin = Item { n: 2 }
struct OutState { n: fix, m: i32 }; var out: OutState = default
fn lookup(id: Id<Stock>) -> i32 { Stock[id].n }
system folded in p { out.n = step; out.m = lookup(Stock.coin) }
system plain in p { out.m = 1 }
"#
            .into(),
        }],
        &directory,
    )
    .unwrap();
    let host =
        faux::core::decode(&std::fs::read_to_string(directory.join("base.json")).unwrap()).unwrap();
    let script = serde_json::from_value(serde_json::json!({"frames":0})).unwrap();
    let loaded = faux_pipeline::load(vec![host], &script).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();

    let sites = loaded.folded_sites();
    assert!(
        sites
            .values()
            .any(|fact| matches!(fact, Fact::Constant(id) if id == "base::step")),
        "{sites:?}"
    );
    assert!(
        sites
            .values()
            .any(|fact| matches!(fact, Fact::Registry(id) if id == "base::Stock")),
        "{sites:?}"
    );

    let expanded = loaded.premises(None).unwrap();
    let folded = expanded
        .iter()
        .find(|(name, _)| name.ends_with("::folded"))
        .map(|(_, list)| list)
        .unwrap();
    let identity = folded
        .iter()
        .find(|premise| matches!(premise.key, Fact::Region(_)))
        .unwrap();
    assert!(
        identity
            .because
            .contains(&Fact::Constant("base::step".into()))
    );
    assert!(
        identity
            .because
            .contains(&Fact::Registry("base::Stock".into()))
    );

    let plain = expanded
        .iter()
        .find(|(name, _)| name.ends_with("::plain"))
        .map(|(_, list)| list)
        .unwrap();
    assert!(
        plain
            .iter()
            .any(|premise| matches!(&premise.key, Fact::Shape(name) if name.ends_with("::plain")))
    );
    assert!(
        !plain
            .iter()
            .any(|premise| matches!(premise.key, Fact::Region(_)))
    );
}

/// 记录按声明序平铺：偏移按成员的声明顺序累加，不按字段名。
#[test]
fn offsets_follow_declaration_order() {
    let mut program = program();
    program.config.layouts.insert(
        "Late".into(),
        Layout::Record(Fields::from([
            ("z".to_owned(), "i32".to_owned()),
            ("p".to_owned(), "Pair".to_owned()),
            ("a".to_owned(), "i32".to_owned()),
        ])),
    );
    let offset = |program: &faux_exec::ir::Program, field: &str| {
        premises::fact_value(program, &Fact::Offset("Late".into(), field.into())).unwrap()
    };
    let encode = |words: u64| serde_json::to_string(&(words, "i32".to_owned())).unwrap();
    assert_eq!(offset(&program, "z"), encode(0));
    assert_eq!(offset(&program, "a"), encode(3));
    let before = premises::offset_because(&program, &"Late".into(), &"a".into());
    assert!(before.contains(&Fact::Layout("Pair".into())), "{before:?}");
    assert!(!premises::offset_because(&program, &"Late".into(), &"z".into()).contains(&Fact::Layout("Pair".into())));

    // 末尾接一个扩展字段：前面字段的偏移不变。
    let mut appended = program.clone();
    let Layout::Record(fields) = appended.config.layouts.get_mut("Late").unwrap() else { panic!() };
    fields.insert("b".into(), "i64".into());
    assert_eq!(offset(&appended, "a"), encode(3));
    assert_ne!(
        premises::fact_value(&appended, &Fact::Whole("Late".into())),
        premises::fact_value(&program, &Fact::Whole("Late".into()))
    );

    // 排在前面的成员自己被扩展：后面字段的偏移移动。
    let mut nested = program.clone();
    let Layout::Record(fields) = nested.config.layouts.get_mut("Pair").unwrap() else { panic!() };
    fields.insert("w".into(), "i32".into());
    assert_eq!(offset(&nested, "z"), encode(0));
    assert_eq!(offset(&nested, "a"), encode(4));
}

/// 成员顺序本身是布局的一部分：同样的成员换了顺序，整份布局的值不同。
#[test]
fn whole_values_distinguish_member_order() {
    let program = program();
    let mut swapped = program.clone();
    swapped.config.layouts.insert(
        "Pair".into(),
        Layout::Record(Fields::from([
            ("y".to_owned(), "i32".to_owned()),
            ("x".to_owned(), "i32".to_owned()),
        ])),
    );
    assert_ne!(
        premises::fact_value(&program, &Fact::Whole("Pair".into())),
        premises::fact_value(&swapped, &Fact::Whole("Pair".into()))
    );
}
