#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::core::{Artifact, Domain};
use faux_pipeline::{
    Script,
    link::{link, topo},
    load,
    resume::Saved,
};
use serde_json::json;

fn empty(pkg: &str, base: &str) -> Artifact {
    Artifact {
        format: 1,
        base: base.into(),
        pkg: pkg.into(),
        domain: Domain::Sim,
        imports: vec![],
        decls: vec![],
        extensions: vec![],
        patches: vec![],
        patch_groups: vec![],
    }
}

#[test]
fn binding_anchor_checks_linear_advice_in_artifact() {
    use faux::core::{Advice, Op};
    let dir = std::env::temp_dir().join(format!("faux-binding-advice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sources = [
        support::runner(),
        faux::SourceFile { path: "host.fox".into(), is_mod: false,
            text: include_str!("../../conformance/patches/selector-binding-branch/host.fox").into() },
        faux::SourceFile { path: "mod_1.fox".into(), is_mod: true,
            text: include_str!("../../conformance/patches/selector-binding-branch/mod_1.fox").into() },
    ];
    faux::emit::write(&sources, &dir).unwrap();
    let artifacts: Vec<_> = ["t.json", "m.json"].iter().map(|name| {
        faux::core::decode(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
    }).collect();
    std::fs::remove_dir_all(&dir).unwrap();
    let script = serde_json::from_value(json!({"frames":2})).unwrap();
    load(artifacts.clone(), &script).unwrap();

    let mut skipped = artifacts.clone();
    let nodes = &mut skipped[1].patches[0].body.as_mut().unwrap().nodes;
    let next = nodes.iter_mut().find(|node| matches!(node.op, Op::Next { .. })).unwrap();
    next.op = Op::Block;
    next.tick = None;
    assert!(load(skipped, &script).err().unwrap().contains("恰好执行一次"));

    let mut replaced = artifacts;
    replaced[1].patches[0].advice = Advice::Replace;
    for node in &mut replaced[1].patches[0].body.as_mut().unwrap().nodes {
        if matches!(node.op, Op::Next { .. }) {
            node.op = Op::Block;
            node.tick = None;
        }
    }
    let error = load(replaced, &script).err().unwrap();
    assert!(error.contains("绑定整句锚点只接受"), "{error}");
}

#[test]
fn early_return_in_node_around_yields_the_node_result() {
    // 节点通知体里的 `return v` 交回节点结果，不是离开整个函数。
    let dir = std::env::temp_dir().join(format!("faux-node-return-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sources = [
        support::runner(),
        faux::SourceFile { path: "host.fox".into(), is_mod: false,
            text: include_str!("../../conformance/patches/around-call-early-return/host.fox").into() },
        faux::SourceFile { path: "mod_1.fox".into(), is_mod: true,
            text: include_str!("../../conformance/patches/around-call-early-return/mod_1.fox").into() },
    ];
    faux::emit::write(&sources, &dir).unwrap();
    let artifacts: Vec<_> = ["t.json", "m.json"].iter().map(|name| {
        faux::core::decode(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
    }).collect();
    std::fs::remove_dir_all(&dir).unwrap();
    let script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut states = vec![];
    load(artifacts, &script).unwrap().run(&script, |state| states.push(state)).unwrap();
    assert_eq!(states[0]["resources"]["out"], json!({"n": 2, "calls": 3}));
}

#[test]
fn legacy_array_lengths_link_with_typed_imports() {
    fn legacy_lengths(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                if let Some(array) = fields.get_mut("app")
                    && array["head"]["app"]["head"]["prim"]["name"] == "fixedArray"
                    && let Some(size) = array["arg"]["const"]["v"].as_u64()
                {
                    array["arg"] = json!({"prim": {"name": size.to_string()}});
                }
                fields.values_mut().for_each(legacy_lengths);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(legacy_lengths),
            _ => (),
        }
    }

    let dir = std::env::temp_dir().join(format!("faux-legacy-arrays-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sources = [
        support::runner(),
        faux::SourceFile { path: "host.fox".into(), is_mod: false, text: "module host : sim; use std.game.*\nphase p\nstruct ValuesState { xs: [i32; 2] }; var values: ValuesState = default\nfn sum(xs: ref [i32; 2]) -> i32 { xs[0] + xs[1] }\nsystem s in p { values.xs[0] = sum(&values.xs) }".into() },
        faux::SourceFile { path: "mod.fox".into(), is_mod: true, text: "module mod : sim\npatch plus on host.sum { around(xs) { next(&xs) + xs[1] + 1 } }".into() },
    ];
    faux::emit::write(&sources, &dir).unwrap();
    let host = std::fs::read_to_string(dir.join("host.json")).unwrap();
    let addon = std::fs::read_to_string(dir.join("mod.json")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let modern = [faux::core::decode(&host).unwrap(), faux::core::decode(&addon).unwrap()];
    let script = serde_json::from_value(json!({"frames":2})).unwrap();
    let snapshots = |artifacts: Vec<Artifact>| {
        let mut output = vec![];
        load(artifacts, &script).unwrap().run(&script, |snapshot| output.push(snapshot)).unwrap();
        output
    };
    let expected = snapshots(modern.to_vec());
    assert_eq!(expected.len(), 2);
    for index in 0..modern.len() {
        let mut legacy: serde_json::Value = serde_json::to_value(&modern[index]).unwrap();
        let before = legacy.clone();
        legacy_lengths(&mut legacy);
        assert_ne!(legacy, before);
        let mut mixed = modern.to_vec();
        mixed[index] = faux::core::decode(&legacy.to_string()).unwrap();
        assert_eq!(snapshots(mixed), expected);
    }
}
#[test]
fn backend_publication_reports_only_verified_changes() {
    use faux_exec::abi::{Binding, EntryKey, EntryKind, Fact, Meter, Names, Premise, SessionPlan, Version};
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let key = EntryKey { region: "$idle".into(), instance: vec![], domain: faux_exec::abi::Domain::Sim, meter: Meter::Base, kind: EntryKind::Root };
    let mut plan = SessionPlan { session: loaded.program.config.session.clone(), entries: vec![(key.clone(), Binding::Signed("signed".into()))] };
    let handler = Fact::Handler("print".into());
    let version = Version { symbol: "signed".into(), entry: key.clone(), requires: vec![Premise::new(handler.clone(), "shell".into())], direct_edges: vec![] };
    let versions = Names::from([("signed".into(), version)]);
    let handlers = Names::from([("print".into(), "shell".into())]);
    let count = loaded.changes.len();
    assert!(loaded.publish_backend(plan.clone(), &Names::new(), &Names::new(), &Default::default(), &versions, "first").is_err());
    assert!(loaded.backend_plan().is_none());
    assert_eq!(loaded.changes.len(), count);
    loaded.publish_backend(plan.clone(), &Names::new(), &handlers, &Default::default(), &versions, "first").unwrap();
    assert_eq!(loaded.changes.len(), count+2);
    let mut stale = versions.clone();
    stale.get_mut("signed").unwrap().direct_edges.push((key.clone(), "old".into()));
    assert!(loaded.publish_backend(plan.clone(), &Names::new(), &handlers, &Default::default(), &stale, "rejected").is_err());
    let (published, facts) = loaded.published_backend().unwrap();
    assert_eq!(published.session, plan.session);
    assert_eq!(facts.values()[&Fact::Direct(key.clone())], "signed");
    assert_eq!(facts.values()[&handler], "shell");
    assert_eq!(loaded.changes.len(), count+2);
    plan.entries[0].1 = Binding::CheckedCode("$idle".into());
    loaded.publish_backend(plan, &Names::new(), &handlers, &Default::default(), &versions, "second").unwrap();
    assert_eq!(loaded.changes.len(), count+3);
    assert_eq!(loaded.changes.last().unwrap().key, Fact::Direct(key));
}

#[test]
fn backend_publication_freezes_derived_region_facts() {
    use faux_exec::abi::{
        Binding, EntryKey, EntryKind, Fact, Meter, Names, Premise, SessionPlan, Version,
    };
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let entry = EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: faux_exec::abi::Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let region = Fact::Region("$idle".into());
    let shape = Fact::Shape("$idle".into());
    let expanded = loaded.premises(None).unwrap();
    let expected_shape = expanded["$idle"]
        .iter()
        .find(|premise| premise.key == shape)
        .unwrap()
        .expected
        .clone();
    let version = Version {
        symbol: "signed".into(),
        entry: entry.clone(),
        requires: vec![
            Premise::new(region.clone(), loaded.schemas()["$idle"].clone()),
            Premise::new(shape.clone(), expected_shape.clone()),
        ],
        direct_edges: vec![],
    };
    let versions = Names::from([("signed".into(), version)]);
    let plan = SessionPlan {
        session: loaded.program.config.session.clone(),
        entries: vec![(entry, Binding::Signed("signed".into()))],
    };
    loaded
        .publish_backend(
            plan,
            &Names::new(),
            &Names::new(),
            &Default::default(),
            &versions,
            "derived",
        )
        .unwrap();
    let (_, facts) = loaded.published_backend().unwrap();
    assert_eq!(facts.values()[&region], loaded.schemas()["$idle"]);
    assert_eq!(facts.values()[&shape], expected_shape);
}

#[test]
fn backend_publication_rejects_stale_abi_premise() {
    use faux_exec::abi::{
        AbiShape, Binding, EntryKey, EntryKind, Fact, Meter, Names, Premise, SessionPlan, Version,
    };
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let entry = EntryKey {
        region: "$idle".into(),
        instance: vec![],
        domain: faux_exec::abi::Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let plan = SessionPlan {
        session: loaded.program.config.session.clone(),
        entries: vec![(entry.clone(), Binding::Signed("signed".into()))],
    };
    let layout = "host::Item";
    let fact = Fact::Abi(layout.into());
    let mut shapes = Names::from([(
        layout.into(),
        AbiShape {
            merged_layout: layout.into(),
            target_layout: "inline".into(),
            size_bytes: 8,
            alignment_bytes: 8,
            fields: Names::new(),
            copy_plan: "copy".into(),
            drop_plan: "drop".into(),
            compare_plan: "compare".into(),
            hash_plan: "hash".into(),
            save_plan: "save".into(),
        },
    )]);
    let expected = serde_json::to_string(&shapes[layout]).unwrap();
    let versions = Names::from([(
        "signed".into(),
        Version {
            symbol: "signed".into(),
            entry,
            requires: vec![Premise::new(fact.clone(), expected.clone())],
            direct_edges: vec![],
        },
    )]);
    let handlers = Names::new();
    let semantic = Default::default();
    loaded
        .publish_backend(plan.clone(), &shapes, &handlers, &semantic, &versions, "首次装载")
        .unwrap();
    let published = serde_json::to_value(loaded.backend_plan().unwrap()).unwrap();
    let change_count = loaded.changes.len();

    shapes.get_mut(layout).unwrap().save_plan = "save_extended".into();
    let error = loaded
        .publish_backend(plan.clone(), &shapes, &handlers, &semantic, &versions, "改变布局")
        .unwrap_err();
    assert!(error.contains("缺事实：Abi"), "{error}");
    assert_eq!(loaded.changes.len(), change_count);
    let (current, facts) = loaded.published_backend().unwrap();
    assert_eq!(serde_json::to_value(current).unwrap(), published);
    assert_eq!(facts.values()[&fact], expected);

    let forged = [(fact, expected)].into_iter().collect();
    let error = loaded
        .publish_backend(plan, &shapes, &handlers, &forged, &versions, "伪造布局事实")
        .unwrap_err();
    assert!(error.contains("后端事实只能取自冻结的布局"), "{error}");
    assert_eq!(loaded.changes.len(), change_count);
}

#[test]
fn versions_need_ledger() {
    assert!(link(vec![empty("host", "1"), empty("mod", "0")], None).is_err());
    assert!(link(vec![empty("host", "1"), empty("host", "1")], None).is_err());
}

#[test]
fn reject_weave_counterexamples_before_lowering() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples");
    for (host, patch, diagnostic) in [("around", "weave-args", "类型不同"),
        ("weave-shadow", "weave-shadow", "槽身份"), ("variant", "weave-case", "变体不存在"),
        ("weave-overflow", "weave-overflow", "调整越界，补丁 mod::increment")] {
        let read = |source: String| faux::core::decode(&std::fs::read_to_string(root.join(source)).unwrap()).unwrap();
        let artifacts = vec![read(format!("{host}/base.json")), read(format!("{patch}/mod.json"))];
        let error = link(artifacts, None).err().expect("反例未被拒绝");
        assert!(error.contains(diagnostic), "{patch}：{error}");
    }
}

#[test]
fn next_transfers_owned_slots_but_not_replacements() {
    use faux::core::{Mode, Op, Ty};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples/around");
    let read = |file: &str| faux::core::decode(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap();
    let temp = std::env::temp_dir().join(format!("c22b-own-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    faux::emit::write(&[support::runner(), faux::SourceFile {
        path: "base.fox".into(), is_mod: false,
        text: "module base : sim; use std.game.*\nphase p\nstruct OutState { n: i32 }; var out: OutState = default\nfn id(x:i32) -> i32 { x }\nsystem tick in p { out.n = id(3) }".into(),
    }], &temp).unwrap();
    let mut host = faux::core::decode(&std::fs::read_to_string(temp.join("base.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(temp).unwrap();
    for decl in &mut host.decls {
        for param in &mut decl.api.params { param.mode = Mode::Own; }
        if let Some(body) = &mut decl.body { for node in &mut body.nodes {
            if let Ty::Args { slots } = &mut node.ty { slots[0].mode = Mode::Own; }
        } }
    }
    let mut module = read("mod.json");
    module.base = host.base.clone();
    module.imports[0].api.params[0].mode = Mode::Own;
    module.patches[0].api.params[0].mode = Mode::Own;
    let body = module.patches[0].body.as_mut().unwrap();
    body.nodes.retain(|node| ["1", "2", "5", "6"].contains(&node.key.as_str()));
    body.root = "6".into();
    body.nodes.last_mut().unwrap().edges[0].child = "5".into();
    body.nodes.last_mut().unwrap().edges[1].child = "1".into();
    let err = link(vec![host.clone(), module.clone()], None).err().unwrap();
    assert!(err.contains("拥有槽 x 已移交"), "{err}");
    let mut borrowed = module.clone();
    let mut alias = borrowed.patches[0].api.params[0].clone();
    let body = borrowed.patches[0].body.as_mut().unwrap();
    let mut position = body.nodes[0].clone();
    position.key = "position".into();
    position.access = faux::core::Access::Write;
    position.op = Op::LocalPos { slot: "x".into() };
    body.nodes[0].op = Op::Local { slot: "borrowed".into() };
    let mut scope = body.nodes.last().unwrap().clone();
    scope.key = "scope".into();
    alias.key = "borrowed".into();
    alias.mode = Mode::Inout;
    scope.op = Op::Alias { slot: alias };
    scope.edges[0].child = position.key.clone();
    scope.edges[0].r#use = faux::core::Use::Forward;
    scope.edges[1].child = body.root.clone();
    body.root = scope.key.clone();
    body.nodes.extend([position, scope]);
    let err = link(vec![host.clone(), borrowed], None).err().unwrap();
    assert!(err.contains("拥有槽 borrowed 已移交"), "{err}");
    let body = module.patches[0].body.as_mut().unwrap();
    let mut edge = body.nodes.last().unwrap().edges[0].clone();
    edge.child = "2".into();
    let next = body.nodes.iter_mut().find(|node| node.key == "5").unwrap();
    next.op = Op::Next { replace: vec!["x".into()] };
    next.edges.push(edge);
    let mut moved = module.clone();
    let body = moved.patches[0].body.as_mut().unwrap();
    let source = body.nodes.iter_mut().find(|node| node.key == "2").unwrap();
    source.op = Op::LocalPos { slot: "x".into() };
    source.access = faux::core::Access::Write;
    let err = link(vec![host.clone(), moved.clone()], None).err().unwrap();
    assert!(err.contains("需要消耗整个拥有槽"), "{err}");
    let body = moved.patches[0].body.as_mut().unwrap();
    body.nodes.iter_mut().find(|node| node.key == "5").unwrap().edges[0].r#use = faux::core::Use::Consume;
    let err = link(vec![host.clone(), moved], None).err().unwrap();
    assert!(err.contains("拥有槽 x 已移交"), "{err}");
    let mut spare = module.patches[0].api.params[0].clone();
    spare.key = "spare".into();
    let body = module.patches[0].body.as_mut().unwrap();
    let mut position = body.nodes[0].clone();
    position.key = "position".into();
    position.op = Op::LocalPos { slot: spare.key.clone() };
    position.access = faux::core::Access::Write;
    let mut scope = body.nodes.last().unwrap().clone();
    scope.key = "scope".into();
    scope.op = Op::Bind { slot: spare };
    scope.edges[0].child = "2".into();
    scope.edges[1].child = body.root.clone();
    body.root = scope.key.clone();
    let next = body.nodes.iter_mut().find(|node| node.key == "5").unwrap();
    next.edges[0].child = position.key.clone();
    next.edges[0].r#use = faux::core::Use::Consume;
    body.nodes.extend([position, scope]);
    let mut twice = module.clone();
    let body = twice.patches[0].body.as_mut().unwrap();
    let mut first = body.nodes.iter().find(|node| node.key == "5").unwrap().clone();
    first.key = "first".into();
    first.op = Op::Next { replace: vec![] };
    first.edges.clear();
    let root = body.nodes.iter_mut().find(|node| node.key == "6").unwrap();
    root.edges[0].child = first.key.clone();
    root.edges[1].child = "5".into();
    body.nodes.push(first);
    link(vec![host.clone(), twice.clone()], None).unwrap();
    let second = twice.patches[0].body.as_mut().unwrap().nodes.iter_mut().find(|node| node.key == "5").unwrap();
    second.op = Op::Next { replace: vec![] };
    second.edges.clear();
    let err = link(vec![host.clone(), twice], None).err().unwrap();
    assert!(err.contains("重复移交"), "{err}");
    let make_layer = |name: &str, transfer: usize, read_after: bool| {
        let mut patch = module.patches[0].clone();
        patch.id.name = name.into();
        let body = patch.body.as_mut().unwrap();
        if transfer == 0 {
            let next = body.nodes.iter_mut().find(|node| node.key == "5").unwrap();
            next.op = Op::Next { replace: vec![] };
            next.edges.clear();
        } else if transfer == 1 {
            let source = body.nodes.iter_mut().find(|node| node.key == "position").unwrap();
            source.op = Op::LocalPos { slot: "x".into() };
        }
        if !read_after {
            let root = body.nodes.iter_mut().find(|node| node.key == "6").unwrap();
            root.op = Op::Block;
            root.edges.truncate(1);
        }
        patch
    };
    for outer in 0..3 { for inner in 0..3 {
        for outer_read in [false, true] { for inner_read in [false, true] {
            let mut layers = module.clone();
            let first = make_layer("outer", outer, outer_read);
            let mut second = make_layer("inner", inner, inner_read);
            second.after = vec![first.id.clone()];
            layers.patches = vec![first, second];
            let artifacts = vec![host.clone(), layers];
            let result = link(artifacts.clone(), None);
            if (outer_read && outer != 2) || (inner_read && inner != 2) {
                let error = result.err().expect("转交后仍可读取");
                assert!(error.contains("拥有槽 x 已移交"), "{error}");
            } else {
                result.unwrap();
                let script = serde_json::from_value(json!({"frames":1})).unwrap();
                let mut loaded = load(artifacts, &script).unwrap();
                let mut states = vec![];
                loaded.run(&script, |state| states.push(state)).unwrap();
                assert_eq!(states.len(), 1);
                assert!(states[0]["fault"].is_null());
                let passed = if outer == 2 { 1 } else { 3 };
                let base = if inner == 2 { 1 } else { passed };
                let expected = base + if inner_read { passed } else { 0 } + if outer_read { 3 } else { 0 };
                assert_eq!(states[0]["resources"]["out"]["n"], json!(expected));
            }
        }}
    }}
}

#[test]
fn constant_adjustments_check_only_the_merged_result() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples/weave-overflow");
    let read = |file: &str| faux::core::decode(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap();
    let mut module = read("mod.json");
    let mut cap = module.patches[0].clone();
    cap.id.name = "cap".into();
    cap.advice = faux::core::Advice::AtMost { n: json!(7) };
    module.patches.push(cap);
    let artifacts = vec![read("base.json"), module];
    let linked = link(artifacts.clone(), None).unwrap();
    assert_eq!(linked.decls["base::limit"].initial.as_ref().unwrap().value, json!(7));
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let loaded = load(artifacts, &script).unwrap();
    assert_eq!(loaded.changes.iter().filter(|change| matches!(change.key, faux_exec::abi::Fact::Constant(_))).count(), 1);
}

#[test]
fn float_constant_uses_bits_and_blames_nonfinite_amount() {
    use faux::core::{Advice, Ty};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples/weave-overflow");
    let read = |file: &str| faux::core::decode(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap();
    let mut host = read("base.json");
    let mut module = read("mod.json");
    let ty = Ty::Prim { name: "f32".into() };
    host.decls[0].api.result = ty.clone();
    host.decls[0].initial.as_mut().unwrap().value = json!({"bits":16777216f32.to_bits()});
    module.imports[0].api.result = ty.clone();
    module.patches[0].api.result = ty;
    module.patches[0].advice = Advice::Add { n: json!({"bits":1f32.to_bits()}) };
    let mut second = module.patches[0].clone();
    second.id.name = "second".into();
    second.advice = Advice::Add { n: json!(1.0) };
    module.patches.push(second);
    for _ in 0..2 {
        let linked = link(vec![host.clone(), module.clone()], None).unwrap();
        assert_eq!(linked.decls["base::limit"].initial.as_ref().unwrap().value, json!({"bits":16777218f32.to_bits()}));
        module.patches.reverse();
    }
    module.patches[1].advice = Advice::AtMost { n: json!({"bits":f32::NAN.to_bits()}) };
    let error = link(vec![host, module], None).err().unwrap();
    assert!(error.contains("调整越界，补丁 mod::second"), "{error}");
}

#[test]
fn generator_node_layers_enter_downstream_twice() {
    use faux::core::{Advice, Body, Edge, Op, Use};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../formal/samples/stage");
    let read = |file: &str| faux::core::decode(&std::fs::read_to_string(dir.join(file)).unwrap()).unwrap();
    let mut host = read("base.json");
    host.decls.retain(|decl| !matches!(decl.kind, faux::core::Kind::System | faux::core::Kind::Resource));
    let producer = host.decls.iter().find(|decl| decl.id.name == "produce").unwrap();
    let literal = &producer.body.as_ref().unwrap().nodes[0];
    let mut module = read("mod.json");
    let mut wrap = module.patches[0].clone();
    wrap.id.name = "twice".into();
    wrap.advice = Advice::Around;
    let mut nodes = Vec::new();
    for label in ["left", "right", "sum"] {
        let mut node = literal.clone();
        node.key = label.into();
        if label != "sum" { node.tick = Some(faux::core::Tick::Next); }
        node.op = if label == "sum" { Op::Binary { name: "add".into() } } else { Op::Next { replace: vec![] } };
        if label == "sum" { node.edges = ["left", "right"].map(|key| Edge { child: key.into(), r#use: Use::Read }).into(); }
        nodes.push(node);
    }
    wrap.body = Some(Body { root: "sum".into(), nodes });
    module.patches.push(wrap);
    let script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![host, module], &script).unwrap();
    let mut rows = Vec::new();
    loaded.run(&script, |snapshot| rows.push(snapshot["registries"]["items"].clone())).unwrap();
    assert_eq!(rows, [json!({"first":12, "second":12})]);
}

#[test]
fn projection_probe_keeps_the_original_place() {
    let source = faux::SourceFile {
        path: "probes.fox".into(),
        is_mod: false,
        text: r#"
module probes : sim; use std.game.*
phase active
struct Item { n: i32 }
enum Choice { Value(i32), Empty }
struct OutState { items: Map<i32, Item>, answer: i32 }; var out: OutState = default
fn unpack(choice: Choice) -> i32 {
    match choice { Choice.Value(3) => 9, Choice.Value(n) => n, Choice.Empty => 0 }
}
system tick in active {
    out.items[1] = Item { n: 2 }
    if alias item = out.items[1]? { item.n = 3 }
    if alias missing = out.items[2]? { missing.n = 5 }
    let present = (out.items[1]? ?? Item { n: 7 }).n
    let absent = (out.items[2]? ?? Item { n: 8 }).n
    out.answer = unpack(Choice.Value(present)) * 100 + unpack(Choice.Value(absent))
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-probe-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let inputs = [support::runner(), source];
    let emitted = faux::emit::write(&inputs, &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("probes.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut reference = faux::run::Session::new(faux::build(&inputs).unwrap().code, &[]).unwrap();
    loaded.run(&script, |state| {
        assert!(reference.step(vec![]));
        let expected: serde_json::Value = serde_json::from_str(&reference.snapshot()).unwrap();
        assert_eq!(state["fault"], json!(null));
        assert_eq!(state["resources"], expected["resources"]);
        assert_eq!(state["resources"]["out"]["answer"], json!(908));
    }).unwrap();
}

#[test]
fn projection_probe_does_not_swallow_index_fault() {
    let source = faux::SourceFile {
        path: "probe_fault.fox".into(),
        is_mod: false,
        text: r#"
module probe_fault : sim; use std.game.*
phase active
struct OutState { items: Map<i32, i32>, divisor: i32, answer: i32 }; var out: OutState = default
system tick in active {
    if alias item = out.items[1 / out.divisor]? { item = 3 }
    else { out.answer = 5 }
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-probe-fault-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[support::runner(), source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("probe_fault.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded.run(&script, |state| {
        assert_eq!(state["fault"]["kind"], json!("DivideZero"));
        assert_eq!(state["resources"]["out"]["answer"], json!(0));
    }).unwrap();
}
#[test]
fn stable_topology() {
    let graph = vec![
        ("outer".into(), vec!["inner".into()]),
        ("second".into(), vec![]),
        ("inner".into(), vec![]),
    ];
    assert_eq!(
        topo(&graph, &Default::default()).unwrap(),
        ["second", "inner", "outer"]
    );
    assert!(topo(&graph[..1], &Default::default()).is_err());
}

#[test]
fn deferred_cleanup_follows_scope_exits() {
    let source = faux::SourceFile {
        path: "cleanup.fox".into(),
        is_mod: false,
        text: r#"
module cleanup : sim; use std.game.*
phase active
struct OutState { n: i32 }; var out: OutState = default
fn digit(n: i32) { out.n = out.n * 10 + n }
fn work() -> i32 {
    defer { digit(8) }
    var index = 0
    loop {
        defer { digit(index) }
        index += 1
        if index == 1 { continue }
        break
    }
    defer { digit(4) }
    { defer { digit(3) } }
    return 5
}
task run() {
    defer { digit(7) }
    yield
    digit(work())
}
system tick in active { if out.n == 0 { start run(); digit(9) } }
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-cleanup-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let inputs = [support::runner(), source];
    let emitted = faux::emit::write(&inputs, &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("cleanup.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":3})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut reference = faux::run::Session::new(faux::build(&inputs).unwrap().code, &[]).unwrap();
    let mut values = vec![];
    loaded
        .run(&script, |state| {
            assert!(reference.step(vec![]));
            let expected: serde_json::Value = serde_json::from_str(&reference.snapshot()).unwrap();
            assert_eq!(state["fault"], json!(null));
            assert_eq!(state["resources"], expected["resources"]);
            values.push(state["resources"]["out"]["n"].clone());
        })
        .unwrap();
    assert_eq!(values, [json!(9), json!(91234857), json!(91234857)]);
}

#[test]
fn fault_does_not_run_deferred_cleanup() {
    let source = faux::SourceFile {
        path: "cleanup_fault.fox".into(),
        is_mod: false,
        text: r#"
module cleanup_fault : sim; use std.game.*
phase active
struct OutState { n: i32, zero: i32 }; var out: OutState = default
system tick in active {
    defer { out.n = 1 / out.zero }
    out.n = 2147483647
    out.n += 1
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-cleanup-fault-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[support::runner(), source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("cleanup_fault.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"]["kind"], json!("Overflow"));
            assert_eq!(state["resources"]["out"]["n"], json!(0));
        })
        .unwrap();
}

#[test]
fn tuple_patterns_skip_failed_arms_before_binding() {
    let source = faux::SourceFile {
        path: "patterns.fox".into(),
        is_mod: false,
        text: r#"
module patterns : sim; use std.game.*
phase active
struct OutState { n: i32 }; var out: OutState = default
fn pick(x: (i32, (bool, i32))) -> i32 {
    match x { (0, (true, n)) => n, (0, (false, n)) => n + 1, _ => 9 }
}
system tick in active {
    out.n = pick((0, (true, 3))) * 100 + pick((0, (false, 5))) * 10 + pick((2, (true, 4)))
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-pattern-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[support::runner(), source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("patterns.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"], json!(null));
            assert_eq!(state["resources"]["out"]["n"], json!(369));
        })
        .unwrap();
}
#[test]
fn integer_adjustments_apply_overflow_policy_once() {
    let sources = [
        support::runner(),
        faux::SourceFile {
            path: "adjust.fox".into(),
            is_mod: false,
            text: r#"
module adjust : sim; use std.game.*
phase active
struct OutState { wrapped: Wrap<i8>, saturated: Sat<i8>, unsigned: u64 }; var out: OutState = default
fn wrap_value(value: Wrap<i8>) -> Wrap<i8> { value }
fn saturate_value(value: Sat<i8>) -> Sat<i8> { value }
fn unsigned_value(value: u64) -> u64 { value }
system tick in active {
    out.wrapped = wrap_value(120)
    out.saturated = saturate_value(120)
    out.unsigned = unsigned_value(18446744073709551614)
}
"#
            .into(),
        },
        faux::SourceFile {
            path: "adjust_mod.fox".into(),
            is_mod: true,
            text: r#"
module adjust_mod : sim
use adjust.*
patch wrap_patch on wrap_value { add 10 }
patch saturate_patch on saturate_value { add 10
scale 2 }
patch unsigned_patch on unsigned_value { add 1 }
"#
            .into(),
        },
    ];
    let dir = std::env::temp_dir().join(format!("N10-adjust-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&sources, &dir).and_then(|()| {
        ["adjust", "adjust_mod"]
            .into_iter()
            .map(|module| {
                let text = std::fs::read_to_string(dir.join(format!("{module}.json"))).unwrap();
                faux::core::decode(&text)
            })
            .collect::<Result<Vec<_>, _>>()
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut loaded = load(emitted.unwrap(), &script).unwrap();
    loaded
        .run(&script, |state| {
            assert_eq!(state["fault"], json!(null));
            assert_eq!(
                state["resources"]["out"],
                json!({
                    "wrapped": -126, "saturated": 127, "unsigned": u64::MAX,
                })
            );
        })
        .unwrap();
}
#[test]
fn records_layers_at_each_anchor() {
    let sources = [
        faux::SourceFile {
            path: "layer_facts.fox".into(),
            text: "module layer_facts : sim\nfn score() -> i32 { let left_value = #left (1); left_value + #right (2) }".into(),
            is_mod: false,
        },
        faux::SourceFile {
            path: "layer_change.fox".into(),
            text: "module layer_change : sim\nuse layer_facts.*\npatch left on score at expr #left { map(value) { value + 1 } }\npatch right on score at expr #right { map(value) { value * 2 } }".into(),
            is_mod: true,
        },
    ];
    let dir = std::env::temp_dir().join(format!("N10-layer-facts-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    faux::emit::write(&sources, &dir).unwrap();
    let modules = ["layer_facts", "layer_change"].into_iter().map(|name| {
        faux::core::decode(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()
    }).collect::<Vec<_>>();
    std::fs::remove_dir_all(dir).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let anchors = modules[1].patches.iter().map(|patch| {
        (format!("layer_facts::score/{}", patch.target.key), format!("layer_change::{}", patch.id.name))
    }).collect::<Vec<_>>();
    let loaded = load(modules, &script).unwrap();
    let body = loaded.changes.iter().find(|change| change.key == faux_exec::abi::Fact::Body("layer_facts::score".into())).unwrap();
    let before: serde_json::Value = serde_json::from_str(&body.before).unwrap();
    let after: serde_json::Value = serde_json::from_str(&body.after).unwrap();
    assert_eq!(before[1], after[1]);
    assert_eq!(before[2], json!([]));
    assert_eq!(after[2].as_array().unwrap().len(), 2);
    for (anchor, patch) in anchors {
        let fact = loaded.changes.iter().find(|change| change.key == faux_exec::abi::Fact::Layers(anchor.clone())).unwrap();
        assert_eq!(fact.before, "[]");
        assert_eq!(fact.after, json!([patch]).to_string());
        assert_eq!(fact.patch, patch);
    }
}

#[test]
fn records_extension_fallback_in_the_using_body() {
    let sources = [
        support::runner(),
        faux::SourceFile {
            path: "host.fox".into(),
            text: concat!(
                include_str!("../../conformance/patches/fallback-expression/host.fox"),
                "\nfn keep(mood: Mood) -> i32 { match mood { _ => 0 } }\n",
            ).into(),
            is_mod: false,
        },
        faux::SourceFile {
            path: "mod_1.fox".into(),
            text: include_str!("../../conformance/patches/fallback-expression/mod_1.fox").into(),
            is_mod: true,
        },
    ];
    let dir = std::env::temp_dir().join(format!("N10-fallback-facts-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    faux::emit::write(&sources, &dir).unwrap();
    let modules = ["t", "m"].into_iter().map(|name| {
        faux::core::decode(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()
    }).collect();
    std::fs::remove_dir_all(dir).unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let loaded = load(modules, &script).unwrap();
    let body = |name: &str| loaded.changes.iter().find(|change| {
        change.key == faux_exec::abi::Fact::Body(name.into())
    });
    let evaluation = body("t::evaluate").unwrap();
    let before: serde_json::Value = serde_json::from_str(&evaluation.before).unwrap();
    let after: serde_json::Value = serde_json::from_str(&evaluation.after).unwrap();
    assert_eq!(before[2], json!([]));
    assert_eq!(after[2][0][0], "fallback");
    assert_eq!(after[2][0][3], "t::Mood");
    assert_eq!(after[2][0][4], "New");
    assert!(body("t::keep").is_none());
}

#[test]
fn static_overlap_is_rejected_in_both_windows() {
    use faux::core::Op;
    let files = [support::runner(), faux::SourceFile { path: "source.fox".into(), is_mod: false, text: r#"module source : sim; use std.game.*
phase active
struct ValuesState { left: i32, right: i32 }; var values: ValuesState = default
fn bump(a: inout i32, b: inout i32) { a += 1; b += 1 }
system tick in active { bump(&values.left, &values.right) }
"#.into() }, faux::SourceFile { path: "addon.fox".into(), is_mod: true, text: r#"module addon : sim
use source.*
patch wrap on tick at call bump { around(a, b) { next(&values.left, &values.right) } }
"#.into() }];
    let dir = std::env::temp_dir().join(format!("N11-static-overlap-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    faux::emit::write(&files, &dir).unwrap();
    let modules: Vec<_> = ["source", "addon"].map(|name| faux::core::decode(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()).into();
    std::fs::remove_dir_all(dir).unwrap();
    link(modules.clone(), None).unwrap();
    for index in [0, 1] {
        let mut broken = modules.clone();
        let body = if index == 0 { broken[0].decls.iter_mut().find(|decl| decl.id.name == "tick").unwrap().body.as_mut() }
                   else { broken[1].patches[0].body.as_mut() }.unwrap();
        let member = body.nodes.iter_mut().find(|node| matches!(&node.op, Op::Field { name } if name == "right")).unwrap();
        member.op = Op::Field { name: "left".into() };
        let err = link(broken, None).err().unwrap();
        assert!(err.contains("可写实参位置重叠"), "{err}");
    }
}

#[test]
fn inline_call_layers_check_both_windows() {
    let host = faux::SourceFile {
        path: "inline_window.fox".into(),
        is_mod: false,
        text: r#"
module inline_window : sim; use std.game.*
phase active
struct OutState { left: [i32], right: [i32], index: i32 }; var out: OutState = default
fn bump(a: inout i32, b: inout i32) { a += 1; b += 2 }
system tick in active {
    out.left = [1, 2]
    out.right = [3, 4]
    let i = out.index
    bump(&out.left[0], &out.left[i + OFFSET])
}
"#.into(),
    };
    let addon = faux::SourceFile {
        path: "inline_advice.fox".into(),
        is_mod: true,
        text: r#"
module inline_advice : sim
use inline_window.*
patch wrap on tick at call bump {
    around(a, b) { let i = out.index; next(&out.right[0], &out.right[i]) }
}
"#.into(),
    };
    let script = serde_json::from_value(json!({"frames":1})).unwrap();
    let dir = std::env::temp_dir().join(format!("N10-inline-window-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (offset, fault_package) in [("0", "inline_window"), ("1", "inline_advice")] {
        let source = faux::SourceFile {
            path: host.path.clone(),
            text: host.text.replace("OFFSET", offset),
            is_mod: false,
        };
        let addon = faux::SourceFile { path: addon.path.clone(), text: addon.text.clone(), is_mod: true };
        faux::emit::write(&[support::runner(), source, addon], &dir).unwrap();
        let modules = ["inline_window", "inline_advice"].into_iter().map(|module| {
            faux::core::decode(&std::fs::read_to_string(dir.join(format!("{module}.json"))).unwrap()).unwrap()
        }).collect::<Vec<_>>();
        load(modules, &script).unwrap().run(&script, |state| {
            assert_eq!(state["fault"]["kind"], json!("Overlap"));
            assert_eq!(state["fault"]["semanticSite"]["decl"]["pkg"], json!(fault_package));
            assert_eq!(state["frame"], json!(0));
        }).unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn frame_and_resume_identity() {
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut loaded = load(vec![empty("host", "1")], &script).unwrap();
    let mut frames = vec![];
    loaded
        .run(&script, |state| frames.push(state["frame"].clone()))
        .unwrap();
    assert_eq!(frames, vec![json!(1), json!(2)]);
    let task = loaded.program.start().unwrap().task;
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    assert_eq!(saved.restore(&loaded.program).unwrap(), task);
    let saved = Saved::capture(&task, &loaded.program).unwrap();
    loaded.program.regions.get_mut("$idle").unwrap().steps[0].op =
        faux_exec::ir::Op::Int("zero".into(), 2);
    assert!(saved.restore(&loaded.program).is_err());
}

#[test]
fn suspended_task_checks_content_before_resuming() {
    let source = faux::SourceFile {
        path: "suspended.fox".into(),
        is_mod: false,
        text: r#"
module suspended : sim
struct OutState { n: i32 }; var out: OutState = default
task later() { out.n = 1; yield; out.n = 2 }
fn setup() { start later() }
"#.into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-suspended-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    faux::emit::write(&[source], &dir).unwrap();
    let artifact = faux::core::decode(&std::fs::read_to_string(dir.join("suspended.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let script = serde_json::from_value(json!({"call":"suspended.setup", "frames":2})).unwrap();
    let mut loaded = load(vec![artifact], &script).unwrap();
    let mut results = vec![];
    loaded.run(&script, |frame| results.push(frame["resources"]["out"]["n"].clone())).unwrap();
    assert_eq!(results, vec![json!(1), json!(2)]);

    use faux_exec::reference::{FrameMeter, Session};
    let mut session = Session::new(&loaded.program).unwrap();
    let meter = || FrameMeter { budget: 100, fuel: 100 };
    session.root("suspended::setup", 0, false, meter()).unwrap().unwrap();
    session.step(&[], vec![], meter()).unwrap().unwrap();
    let mut changed = loaded.program.clone();
    changed.regions.get_mut("suspended::later").unwrap().steps.iter_mut().find_map(|step| match &mut step.op {
        faux_exec::ir::Op::Int(_, literal) if *literal == 2 => Some(literal),
        _ => None,
    }).map(|literal| *literal = 3).unwrap();
    assert_eq!(session.task_count(), 1);
    let saved = session.save_suspended(|task| Saved::capture(task, &loaded.program)?.encode()).unwrap();
    assert_eq!(session.task_count(), 0);
    assert_eq!(saved.len(), 1);
    assert_eq!(Saved::decode(&saved[0]).unwrap().restore(&changed).unwrap_err(), "恢复格式与当前函数执行形不符");
    let queue = saved.iter().map(|bytes| Saved::decode(bytes)?.restore(&loaded.program)).collect::<Result<Vec<_>, _>>().unwrap();
    session.restore_suspended(queue).unwrap();
    session.step(&[], vec![], meter()).unwrap().unwrap();
    assert_eq!(session.task_count(), 0);
}

#[test]
fn registry_cursor_and_map_follow_registration_order() {
    let source = faux::SourceFile {
        path: "registry.fox".into(),
        is_mod: false,
        text: r#"
module registry_test : sim; use std.game.*
stage content
phase active
struct Item { n: i32 }
registry Stock: Item
define Stock.z = Item { n: 1 }
define Stock.a = Item { n: 2 }
struct ResultState { order: i32, amounts: Map<Id<Stock>, i32> }; var result: ResultState = default
system count in active {
    for (id, item) in Stock {
        result.order = result.order * 10 + item.n
        result.amounts[id] = (result.amounts[id]? ?? 0) + Stock[id].n
    }
}
"#
        .into(),
    };
    let dir = std::env::temp_dir().join(format!("N10-registry-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let emitted = faux::emit::write(&[support::runner(), source], &dir).and_then(|()| {
        let text = std::fs::read_to_string(dir.join("registry_test.json")).unwrap();
        faux::core::decode(&text)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    let script: Script = serde_json::from_value(json!({"frames":2})).unwrap();
    let mut loaded = load(vec![emitted.unwrap()], &script).unwrap();
    let mut states = vec![];
    loaded.run(&script, |state| states.push(state)).unwrap();
    assert_eq!(
        states[0]["resources"]["result"],
        json!({"order":12,"amounts":[["z",1],["a",2]]})
    );
    assert_eq!(
        states[1]["resources"]["result"],
        json!({"order":1212,"amounts":[["z",2],["a",4]]})
    );
}
