#[allow(dead_code)]
#[path = "../examples/frameworks.rs"]
mod examples;

#[test]
fn late_presentation_and_clicks_cannot_replace_a_newer_panel() {
    examples::delayed_panel().unwrap();
}

#[test]
fn plain_modules_can_be_loaded_called_and_extended_without_a_scheduler() {
    use faux::{SourceFile, build};
    use faux_pipeline::{
        ExecutionLimits,
        evolution::{Error, Hold},
        release::Release,
    };
    use serde_json::json;

    // 这里故意使用几个可选库的名称，均按本地声明求值。
    let source = |name: &str, body: &str| SourceFile {
        path: format!("{name}.fox"),
        text: format!("module {name} : sim\n{body}"),
        is_mod: name != "mail",
    };
    let sources = [source(
        "mail",
        "var count: i32 = 0
         fn events(x: i32) -> i32 { x }
         fn schedule(x: i32) -> i32 { events(x) }
         fn system(phase: i32) -> i32 { count += schedule(phase); count }",
    )];
    let compiled = build(&sources).unwrap();
    assert_eq!(compiled.program.files.len(), 1);
    let encoded = Release::compile(&sources).unwrap().encode().unwrap();
    drop(compiled);
    drop(sources);
    let published = Release::decode(&encoded).unwrap();
    assert_eq!(published.modules().len(), 1);
    assert_eq!(published.modules()[0].pkg, "mail");
    assert_eq!(
        published.inspect("mail::schedule").unwrap()["uses"][0]["owner"],
        "mail::system"
    );
    let limits = ExecutionLimits {
        budget: 987,
        fuel: 654,
    };
    let loaded = published.load_program(limits).unwrap();
    assert_eq!(loaded.program.config.budget, limits.budget);
    assert_eq!(loaded.program.config.fuel, limits.fuel);
    assert!(loaded.systems().is_empty() && loaded.views().is_empty());
    assert!(loaded.program.config.components.is_empty());
    assert!(!loaded.program.config.layouts.contains_key("entity"));

    let mut instance = published.instantiate().unwrap();
    let changed = published
        .append(&[
            source("rate", "fn apply(x: i32) -> i32 { x * 3 }"),
            source(
                "install",
                "patch triple on mail.system at call schedule { around(x) { rate.apply(next(x)) } }",
            ),
        ])
        .unwrap();
    drop(published);
    let next = instance
        .revision()
        .derive_release(&Release::decode(&changed.encode().unwrap()).unwrap())
        .unwrap();
    let old = instance.hold(Hold::Callback, "mail.receive");
    let plan = instance.prepare(&next).unwrap();
    assert!(matches!(instance.adopt(&plan), Err(Error::Blocked(_))));
    assert_eq!(instance.invoke("mail::system", &[json!(2)]).unwrap(), 2);
    drop(old);
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.generation(), 1);
    assert_eq!(instance.invoke("mail::system", &[json!(2)]).unwrap(), 8);
    assert_eq!(instance.invoke("mail::schedule", &[json!(2)]).unwrap(), 2);
    assert!(matches!(
        instance.revision().derive_release(&changed),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_replaced_framework_can_publish_ordinary_tables_under_the_old_names() {
    use faux::{SourceFile, build, run::Session};
    use faux_pipeline::{ExecutionLimits, release::Release};
    use serde_json::json;
    let source = SourceFile {
        path: "custom.fox".into(),
        is_mod: false,
        text: "module std.game : sim
            struct Phase { after:i32, before:i32 }
            registry Phases: Phase
            struct System { value:i32 }
            registry Systems: System
            define Phases.start = Phase { after:7, before:8 }
            define Systems.run = System { value:9 }
            fn read()->i32 { Phases[Phases.start].after + Systems[Systems.run].value }"
            .into(),
    };
    let expected = json!({"Phases":{"start":{"after":7,"before":8}},"Systems":{"run":{"value":9}}});
    let sources = [source];
    let built = build(&sources).unwrap();
    assert_eq!(built.program.files.len(), 1);
    let session = Session::new(built.code, &[]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"], expected);
    let encoded = Release::compile(&sources).unwrap().encode().unwrap();
    let release = Release::decode(&encoded).unwrap();
    let loaded = release.load_program(ExecutionLimits::default()).unwrap();
    assert!(loaded.systems().is_empty());
    assert_eq!(
        serde_json::Value::Object(loaded.dump_registries().unwrap()),
        expected
    );
    assert_eq!(
        release
            .instantiate()
            .unwrap()
            .invoke("std.game::read", &[])
            .unwrap(),
        16
    );
}

#[test]
fn methods_and_associated_types_keep_replaced_markers_on_ordinary_dispatch() {
    use faux::{SourceFile, build, code::Value, library::column_role, run::Session};
    use faux_pipeline::release::Release;
    use serde_json::json;

    let files = [SourceFile {
        path: "pricing.fox".into(),
        is_mod: false,
        text: "module std.game : sim
            extern struct Entity
            interface Component { fn score(self)->i32 }
            interface Event { type Key }
            extern fn emit<T:Event>(value:T)
            impl Component for i32 as Price { fn score(self)->i32 { self * 3 } }
            impl Event for i32 as Notice { type Key = bool }
            fn apply<T:Component>(value:T)->i32 { value.score() }
            fn sample()->i32 { let n=apply(7); emit(n); n }"
            .into(),
    }];
    let built = build(&files).unwrap();
    for name in ["Component", "Event"] {
        assert_eq!(column_role(&built.program.files[0].1, name), None);
    }
    let mut source = Session::new(built.code, &[]).unwrap();
    assert_eq!(
        source.call("std.game.sample", vec![]).unwrap(),
        Value::Int(21)
    );
    assert_eq!(source.host_requests.len(), 1);
    assert_eq!(source.host_requests[0].name, "std.game.emit");
    assert_eq!(source.host_requests[0].args, [Value::Int(21)]);
    let release = Release::decode(&Release::compile(&files).unwrap().encode().unwrap()).unwrap();
    let revised = release
        .edit(&json!([{
            "revise":"std.game::apply", "body":"{ value.score()+2 }"
        }]))
        .unwrap();
    for (version, expected) in [(release, 21), (revised, 23)] {
        let mut instance = version.instantiate().unwrap();
        assert_eq!(instance.invoke("std.game::sample", &[]).unwrap(), expected);
        let requests = instance.take_host_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].call, "std.game::emit");
        assert_eq!(requests[0].args, [json!(expected)]);
    }
}

#[test]
fn a_framework_can_keep_its_own_fields_and_choose_when_to_run_a_callback() {
    use faux::{SourceFile, build, code::Value, run::Session};
    use faux_pipeline::{ExecutionLimits, release::Release};
    use serde_json::json;

    for callback in ["sim fn()", "escaping sim fn()"] {
        let sources = [SourceFile {
            path: "queue.fox".into(),
            text: "module std.game : sim
                struct Phase { before:[Id<Phases>], after:[Id<Phases>], cost:i32 }
                registry Phases: Phase
                struct System { run:Callback, phase:Id<Phases>, before:[Id<Systems>], after:[Id<Systems>] }
                registry Systems: System
                define Phases.tick = Phase { before:[], after:[], cost:9 }
                var total:i32 = 0
                fn update() { total += Phases[Phases.tick].cost }
                define Systems.show = System { before:[], after:[], phase:Phases.tick, run:update }
                fn read()->i32 { Systems[Systems.show].run(); total }"
                .replace("Callback", callback),
            is_mod: false,
        }];
        let built = build(&sources).unwrap();
        assert!(built.code.systems.is_empty());
        let mut source = Session::new(built.code, &[]).unwrap();
        assert_eq!(source.call("std.game.read", vec![]).unwrap(), Value::Int(9));
        let release =
            Release::decode(&Release::compile(&sources).unwrap().encode().unwrap()).unwrap();
        let loaded = release.load_program(ExecutionLimits::default()).unwrap();
        assert!(loaded.systems().is_empty());
        let tables = loaded.dump_registries().unwrap();
        assert_eq!(tables["Phases"]["tick"]["cost"], 9);
        assert_eq!(tables["Systems"]["show"]["phase"], "tick");
        let mut instance = release.instantiate().unwrap();
        assert_eq!(instance.invoke("std.game::read", &[]).unwrap(), json!(9));
        assert_eq!(instance.invoke("std.game::read", &[]).unwrap(), json!(18));
    }
}

#[test]
fn an_extension_cannot_turn_an_ordinary_registry_into_a_scheduler_table() {
    use faux::{SourceFile, build, run::Session};
    use faux_pipeline::{ExecutionLimits, release::Release};
    use serde_json::{Value, json};

    let base = SourceFile {
        path: "queue.fox".into(),
        text: "module std.game : sim
            struct Phase { after:[Id<Phases>] }
            registry Phases: Phase
            define Phases.tick = Phase { after:[] }"
            .into(),
        is_mod: false,
    };
    let extra = SourceFile {
        path: "order.fox".into(),
        text: "module order : sim
            use std.game.*
            extend Phase { before:[Id<Phases>] = [] }"
            .into(),
        is_mod: true,
    };
    let original = Release::compile(std::slice::from_ref(&base)).unwrap();
    let updated = original.append(std::slice::from_ref(&extra)).unwrap();
    let source = Session::new(build(&[base, extra]).unwrap().code, &[]).unwrap();
    let snapshot: Value = serde_json::from_str(&source.snapshot()).unwrap();
    let expected = json!({"Phases":{"tick":{"before":[],"after":[]}}});
    assert_eq!(snapshot["registries"], expected);
    let release = Release::decode(&updated.encode().unwrap()).unwrap();
    let loaded = release.load_program(ExecutionLimits::default()).unwrap();
    assert_eq!(Value::Object(loaded.dump_registries().unwrap()), expected);
}

#[test]
fn service_preserves_one_connection_across_two_releases() {
    examples::service().unwrap();
}

#[test]
fn ui_rebuilds_explicitly_and_rejects_stale_events() {
    examples::panel().unwrap();
}

#[test]
fn a_revised_system_table_leaves_its_referenced_phase_entries_intact() {
    use faux::{SourceFile, build, code::Value, run::Session};
    use faux_pipeline::release::Release;
    use serde_json::json;

    for fields in ["run:escaping sim fn()", "run:sim fn(), priority:i32 = 0"] {
        let files = [SourceFile {
            path: "panel.fox".into(),
            is_mod: false,
            text: "module std.game : sim
                struct Phase { before:[Id<Phases>], after:[Id<Phases>] }
                registry Phases: Phase
                struct System { CALLBACK, phase:Id<Phases>, after:[Id<Systems>], before:[Id<Systems>] }
                registry Systems: System
                define Phases.tick = Phase { before:[], after:[] }
                var total:i32 = 0
                fn update() { total += 2 }
                define Systems.render = System { before:[], after:[], phase:Phases.tick, run:update }
                fn poll()->i32 { Systems[Systems.render].run(); total }"
                .replace("CALLBACK", fields),
        }];
        let built = build(&files).unwrap();
        assert!(built.code.systems.is_empty());
        let mut source = Session::new(built.code, &[]).unwrap();
        assert_eq!(source.call("std.game.poll", vec![]).unwrap(), Value::Int(2));
        let snapshot: serde_json::Value = serde_json::from_str(&source.snapshot()).unwrap();
        let original = Release::compile(&files).unwrap();
        let release = Release::decode(&original.encode().unwrap()).unwrap();
        let loaded = release.load_program(Default::default()).unwrap();
        assert!(loaded.systems().is_empty());
        let tables = loaded.dump_registries().unwrap();
        assert_eq!(tables["Phases"]["tick"], json!({"before":[], "after":[]}));
        assert_eq!(tables["Systems"]["render"]["phase"], "tick");
        assert_eq!(snapshot["registries"]["Phases"], tables["Phases"]);
        let mut instance = release.instantiate().unwrap();
        assert_eq!(instance.invoke("std.game::poll", &[]).unwrap(), 2);
        let change = release
            .change(&json!([{"revise":"std.game::update", "body":"{ total += 5 }"}]))
            .unwrap();
        let changed = release.derive(&change).unwrap();
        let candidate = faux_pipeline::evolution::Revision::from_release(&changed).unwrap();
        let plan = instance
            .prepare_change(&release, &change, &candidate, Default::default())
            .unwrap();
        instance.adopt(&plan).unwrap();
        assert_eq!(instance.invoke("std.game::poll", &[]).unwrap(), 7);
    }
}

#[test]
fn a_phase_only_library_still_schedules_and_checks_its_order() {
    use faux::{SourceFile, build, core::Kind};
    use faux_pipeline::release::Release;
    let source = SourceFile {
        path: "order.fox".into(),
        is_mod: false,
        text: "module std.game : sim
            struct Phase { before:[Id<Phases>], after:[Id<Phases>] }
            registry Phases: Phase
            define Phases.first = Phase { before:[], after:[] }
            define Phases.last = Phase { before:[], after:[Phases.first] }"
            .into(),
    };
    let built = build(std::slice::from_ref(&source)).unwrap();
    assert!(built.code.registries.is_empty());
    let release = Release::compile(std::slice::from_ref(&source)).unwrap();
    let reopened = Release::decode(&release.encode().unwrap()).unwrap();
    let loaded = reopened.load_program(Default::default()).unwrap();
    assert!(loaded.dump_registries().unwrap().is_empty());
    let stages = reopened.modules()[0]
        .decls
        .iter()
        .filter(|d| d.kind == Kind::Stage)
        .map(|d| d.id.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(stages, ["first", "last"]);
    let cycle = SourceFile {
        text: source.text.replace("after:[]", "after:[Phases.last]"),
        ..source
    };
    assert!(build(&[cycle]).err().unwrap().join(" ").contains("环"));
}
