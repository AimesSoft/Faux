#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, emit_artifacts};
use faux_exec::abi::{Binding, Names};
use faux_native::{
    bundle::StaticBundle,
    program::{
        lower_shared_hosted,
        publication::{audit_session_tables_with_regions, lower_session_tables},
    },
};
use faux_pipeline::load_modules;
use serde_json::json;

#[test]
fn static_catalog_and_live_audit_choose_the_same_versions_for_a_late_patch() {
    let base = SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module base : sim; use std.game.*
phase tick
struct OutState { n: i32 }; var out: OutState = default
fn value() -> i32 { 1 }
system left in tick { out.n = value() }
system right in tick { out.n += 2 }"
            .into(),
    };
    let script = serde_json::from_value(json!({"frames":1})).unwrap();
    let mut hosts = vec![support::runner(), base];
    let host_count = hosts.len();
    let artifacts = emit_artifacts(&hosts).unwrap();
    let baseline = load_modules(artifacts.clone(), host_count, &script).unwrap();
    let domains = Names::new();
    let (bundle, _) = StaticBundle::build(&baseline, None, &domains).unwrap();
    let symbols = bundle.symbols();
    let bytes = serde_json::to_vec(&bundle).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["image"]["ll"], "");
    assert!(
        data["image"]["hosted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["source"] == "" && symbols.contains(item["symbol"].as_str().unwrap()))
    );
    let extra = SourceFile {
        path: "extra.fox".into(),
        is_mod: true,
        text: "module extra : sim
use base.*
fn changed() -> i32 { 3 }
patch replace_value on value { around() { changed() } }"
            .into(),
    };
    let mut modules = artifacts;
    hosts.push(extra);
    modules.push(emit_artifacts(&hosts).unwrap().pop().unwrap());
    for size in [host_count, modules.len()] {
        let load = || load_modules(modules[..size].to_vec(), host_count, &script).unwrap();
        let mut current = load();
        let bundle: StaticBundle = serde_json::from_slice(&bytes).unwrap();
        let selected = bundle.publish(&mut current, &domains).unwrap();
        let roots = baseline.systems();
        let image = lower_shared_hosted(&baseline.program, roots, true).unwrap();
        let table = lower_session_tables(&baseline, roots, &image).unwrap();
        let audit = audit_session_tables_with_regions(
            &baseline,
            &mut load(),
            &image,
            &table,
            &domains,
            true,
        )
        .unwrap();
        let plan = current.backend_plan().unwrap();
        assert_eq!(json!(plan), json!(audit.plan));
        assert!(selected.symbols.contains_key("base::right"));
        assert_eq!(selected.symbols.contains_key("base::value"), size == host_count);
        for (key, binding) in &plan.entries {
            if let Binding::Signed(symbol) = binding {
                assert!(symbols.contains(symbol));
                assert!(!key.region.starts_with("extra::"));
            }
        }
    }
}
