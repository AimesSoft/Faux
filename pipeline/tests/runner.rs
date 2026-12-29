#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::{SourceFile, core::Kind};
use faux_pipeline::{ExecutionLimits, load_program, release::Release};

fn scheduled(source: &str) -> Vec<SourceFile> {
    vec![
        support::runner(),
        SourceFile {
            path: "schedule.fx".into(),
            is_mod: false,
            text: source.into(),
        },
    ]
}

#[test]
fn phases_without_systems_still_reject_a_dependency_cycle() {
    let files = scheduled(
        "module phases : sim
        use std.game.*
        phase first
        phase second after first",
    );
    let mut modules = faux::emit_artifacts(&files).unwrap();
    let phases = modules.iter_mut().find(|m| m.pkg == "phases").unwrap();
    let id = phases
        .decls
        .iter()
        .find(|d| d.id.name == "second")
        .unwrap()
        .id
        .clone();
    let first = phases
        .decls
        .iter_mut()
        .find(|d| d.id.name == "first")
        .unwrap();
    assert_eq!(first.kind, Kind::Stage);
    first.after.push(id);
    let err = load_program(
        modules,
        files.len(),
        ExecutionLimits::default(),
        None,
        &Default::default(),
    )
    .err()
    .unwrap();
    assert!(err.contains("环"), "{err}");
}

#[test]
fn view_only_schedules_keep_stage_and_dependency_order_after_reloading() {
    let files = scheduled(
        "module panel : view
        use std.game.*
        phase top after empty
        phase empty after bottom
        phase bottom
        system final_pass in top after text {}
        system text in top {}
        system paint in bottom {}
        system shadow in bottom before paint {}",
    );
    let app = Release::compile(&files).unwrap();
    let restored = Release::decode(&app.encode().unwrap()).unwrap();
    let loaded = restored.load_program(Default::default()).unwrap();
    assert!(loaded.systems().is_empty());
    assert_eq!(
        loaded.views(),
        [
            "panel::shadow",
            "panel::paint",
            "panel::text",
            "panel::final_pass"
        ]
    );
}
