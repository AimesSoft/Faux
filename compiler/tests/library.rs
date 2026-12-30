use faux::{SourceFile, build, library, run::Session};

fn file(name: &str, body: &str) -> SourceFile {
    SourceFile {
        path: format!("{name}.fox"),
        is_mod: false,
        text: format!("module {name} : sim\n{body}"),
    }
}

#[test]
fn embedded_modules_match_the_selected_standard_library() {
    let mut listed: Vec<_> = library::MODULES
        .iter()
        .map(|(name, _)| format!("{name}.fox"))
        .collect();
    let mut present: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../std"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".fox"))
        .filter(|name| cfg!(feature = "embedded-game") || !matches!(name.as_str(),
            "game.fox" | "voxel.fox" | "worldgen.fox" | "motion.fox" | "canvas.fox" | "rig.fox" |
            "cloth.fox" | "toys.fox" | "assets.fox" | "channel.fox" | "shell.fox" | "tide.fox"))
        .collect();
    listed.sort();
    present.sort();
    assert_eq!(listed, present, "std/ 中的模块与内嵌列表不一致");
}

#[test]
fn an_application_uses_only_the_requested_modules() {
    let sources = library::complete(vec![file("plain", "fn step(x: i32) -> i32 { x + 1 }")]);
    let built = build(&sources).unwrap();
    let names: Vec<_> = built
        .program
        .files
        .iter()
        .map(|(_, module)| module.module.join("."))
        .collect();
    assert_eq!(names, ["std.core", "plain"]);

    let app = file("consumer", "use std.game.*\nphase sample");
    if cfg!(feature = "embedded-game") {
        build(&[app]).unwrap();
    } else {
        assert!(!library::MODULES.iter().any(|(name, _)| *name == "game"));
        assert!(build(&[app]).err().unwrap().join(" ").contains("std.game"));
    }
}

#[test]
fn an_application_can_supply_a_library_even_with_embedding_disabled() {
    let app = file("service", "use std.canvas.*\nfn report()->i32 { count() }");
    let supplied = file("std.canvas", "fn count()->i32 { 42 }");
    let files = library::complete(vec![supplied.clone(), app.clone()]);
    assert_eq!(files[1..], [supplied, app.clone()]);
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(session.call("service.report", vec![]).unwrap(), faux::code::Value::Int(42));

    let implicit = library::complete(vec![app]);
    assert_eq!(implicit.iter().any(|s| s.path == "std/canvas.fox"), cfg!(feature = "embedded-game"));
    if !cfg!(feature = "embedded-game") {
        assert!(build(&implicit).err().unwrap().join(" ").contains("std.canvas"));
    }
}

#[test]
fn a_supplied_catalog_resolves_transitive_imports_without_an_implicit_runtime() {
    let modules = [
        ("canvas", "module std.canvas : sim\nuse std.support.*\nfn count()->i32 { value() }"),
        ("support", "module std.support : sim\nfn value()->i32 { 17 }"),
        ("unused", "module std.unused : sim"),
    ];
    let app = file("service", "use std.canvas.*\nfn report()->i32 { count() }");
    let files = library::complete_from(vec![app], &modules);
    assert_eq!(files.iter().map(|f| &*f.path).collect::<Vec<_>>(),
        ["std/canvas.fox", "std/support.fox", "service.fox"]);
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(session.call("service.report", vec![]).unwrap(), faux::code::Value::Int(17));
}

#[test]
fn qualified_inputs_do_not_change_target_when_another_module_adds_the_same_name() {
    use faux::{code::Value, run::Json};
    let sources = [
        file("shop.stock", "struct Change { n: i32 }"),
        file("warehouse", "struct Change { n: i32 }"),
        file("audit", "enum Change { Clear }"),
    ];
    for files in [sources.to_vec(), sources.into_iter().rev().collect()] {
        let session = Session::new(build(&files).unwrap().code, &[]).unwrap();
        let input = r#"{"n":12}"#;
        let json = Json::parse(input).unwrap();
        let stock = session.input("shop.stock.Change", input).unwrap();
        let warehouse = session.input_json("warehouse.Change", &json).unwrap();
        assert_ne!(stock, warehouse);
        assert_eq!(stock, session.input_json("shop.stock::Change", &json).unwrap());
        assert!(matches!(
            session.input("audit.Change", r#""Clear""#).unwrap(),
            Value::Variant(..)
        ));
        assert!(session.input("missing.Change", input).is_err());
        assert!(session.input_json("stock.Change", &json).is_err());
        assert!(session.input("Change", input).unwrap_err().contains("不唯一"));
        assert!(session.input_json("Change", &json).unwrap_err().contains("不唯一"));
    }
}

#[test]
fn supplied_library_can_add_regular_externs_and_registries() {
    let sources = library::complete(vec![
        file(
            "std.game",
            "
            extern fn send(value: i32)
            struct Label { value: i32 }
            registry Labels: Label
            define Labels.test = Label { value: 12 }",
        ),
        file(
            "app",
            "
            use std.game.*
            fn run() { send(Labels[Labels.test].value) }",
        ),
    ]);
    let built = build(&sources).unwrap();
    let mut session = Session::new(built.code, &[]).unwrap();
    session.call("app.run", vec![]).unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(&session.snapshot()).unwrap();
    assert_eq!(snapshot["registries"]["Labels"]["test"]["value"], 12);
}

#[test]
fn cli_only_drives_a_scheduler_when_requested_or_needed() {
    let path = std::env::temp_dir().join(format!("faux-plain-{}.fox", std::process::id()));
    std::fs::write(
        &path,
        "module plain : sim
        fn answer() -> i32 { 42 }
        task job() { yield }
        fn run() { start job() }",
    )
    .unwrap();
    let run = |name: &str, extra: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_fauxc"))
            .arg("run")
            .arg(&path)
            .args(["--call", name])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let answer = run("plain.answer", &[]);
    assert_eq!(answer.lines().last(), Some("42"));
    assert!(run("plain.answer", &["--frames", "2"]).contains("运行到第 2 帧"));
    assert!(run("plain.run", &[]).contains("运行到第 60 帧"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ordinary_functions_cannot_be_mistaken_for_framework_operations() {
    let valid = file(
        "app",
        "fn query1(x:i32) -> [i32] { [x] }
         fn total() -> i32 {
             var n = 0
             for x in query1(4) { n += x }
             n
         }",
    );
    let built = build(std::slice::from_ref(&valid)).unwrap();
    let mut session = Session::new(built.code, &[]).unwrap();
    assert_eq!(
        session.call("app.total", vec![]).unwrap(),
        faux::code::Value::Int(4)
    );
    faux::emit_artifacts(&[valid]).unwrap();

    for iter in ["query1(4)", "[2,3]"] {
        let sources = [
            file("std.game", "extern fn pairs()"),
            file(
                "app",
                &format!(
                    "use std.game.pairs
                     fn query1(x:i32) -> [i32] {{ [x] }}
                     fn run() {{ for (a,b) in pairs({iter}) {{ let _ = a+b }} }}"
                ),
            ),
        ];
        let errors = faux::emit_artifacts(&sources).unwrap_err();
        assert!(errors.join(" ").contains("组件查询"), "{errors:?}");
    }

    for name in ["inputs", "events", "query1", "transform"] {
        let sources = [file(
            "app",
            &format!(
                "fn echo(x:i32) -> i32 {{ x }}
                 fn run() -> i32 {{ let {name} = echo; {name}::<12>(3) }}"
            ),
        )];
        let errors = faux::emit_artifacts(&sources).unwrap_err();
        assert!(errors.join(" ").contains("显式常量实参"), "{errors:?}");
    }
}

#[test]
fn schedule_can_be_a_function_or_a_module_without_changing_legacy_timers() {
    use faux::{code::Value, core::Op};
    let files = [
        file(
            "calendar",
            "
            fn schedule(n:i32)->i32 { n+1 }
            fn local()->i32 { schedule(1) }",
        ),
        file("schedule", "fn tomorrow(n:i32)->i32 { n+7 }"),
        file(
            "client",
            "
            use calendar.schedule
            fn run()->i32 { schedule(4) }
            fn indirect()->i32 { let callback = schedule; callback(9) }",
        ),
        file(
            "timer",
            "
            var total:i32 = 0
            action add(n:i32) { total += n }
            fn later() { schedule(add(schedule.tomorrow(3)), frames: 1) }
            fn read()->i32 { total }",
        ),
    ];
    let modules = faux::emit_artifacts(&files).unwrap();
    let mut timers = vec![];
    for module in &modules {
        for decl in &module.decls {
            for node in decl.body.iter().flat_map(|body| &body.nodes) {
                if matches!(node.op, Op::Schedule { .. }) {
                    timers.push((module.pkg.as_str(), decl.id.name.as_str()));
                }
            }
        }
    }
    assert_eq!(timers, [("timer", "later")]);
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    for (entry, result) in [
        ("calendar.local", 2),
        ("client.run", 5),
        ("client.indirect", 10),
    ] {
        assert_eq!(session.call(entry, vec![]).unwrap(), Value::Int(result));
    }
    session.call("timer.later", vec![]).unwrap();
    for amount in [0, 10] {
        assert!(session.step(vec![]));
        assert_eq!(
            session.call("timer.read", vec![]).unwrap(),
            Value::Int(amount)
        );
    }
    for source in [
        "fn schedule() {} fn schedule() {}",
        "fn schedule(n:i32)->i32 { n } action pending() {} fn wrong() { schedule(pending(), frames:1) }",
        "fn wrong() { schedule(1, frames:1) }",
    ] {
        assert!(faux::emit_artifacts(&[file("bad", source)]).is_err());
    }
}

#[test]
fn only_real_imports_of_a_parent_module_request_its_embedded_library() {
    let plain = file(
        "plain",
        r#"// uses; use std.game.*
        fn note()->Text { "a; use std.math.*" }"#,
    );
    let complete = library::complete(vec![plain]);
    assert_eq!(complete.len(), 2);
    build(&complete).unwrap();

    let tools = file("std.game.tools", "fn price()->i32 { 42 }");
    for import in [
        "use std.game.tools",
        "use std.game.tools.*",
        "use std.game.tools.price",
        "use std.game.tools.{price}",
    ] {
        let call = if import.ends_with(".tools") {
            "tools.price()"
        } else {
            "price()"
        };
        let files = [
            file("shop", &format!("{import}\nfn read()->i32 {{ {call} }}")),
            tools.clone(),
        ];
        let built = build(&files).unwrap();
        assert_eq!(built.program.files.len(), 2);
        let mut session = Session::new(built.code, &[]).unwrap();
        assert_eq!(
            session.call("shop.read", vec![]).unwrap(),
            faux::code::Value::Int(42)
        );
        let complete = library::complete(files.to_vec());
        assert_eq!(complete.len(), 3);
        build(&complete).unwrap();
    }

    let mut supplied = file("std.math", "fn value()->i32 { 7 }");
    supplied.text = supplied
        .text
        .replace("module std.math", "  module  std . math");
    let consumer = file("user", "use std.math.value\nfn result()->i32 { value() }");
    let files = library::complete(vec![consumer, supplied]);
    assert_eq!(files.len(), 3);
    build(&files).unwrap();

    let consumer = file(
        "user",
        "use   std . math . {\n unit,\n}\nfn result()->fix { unit(1.25) }",
    );
    build(&library::complete(vec![consumer])).unwrap();
}

#[test]
fn scheduler_tables_follow_the_resolved_registry_and_record_declarations() {
    let framework = file(
        "std.game",
        "struct Phase { before:[Id<Phases>], after:[Id<Phases>] }
         registry Phases: Phase
         form phase for Phases { before:before, after:after }
         struct System { run:sim fn(), phase:Id<Phases>, after:[Id<Systems>], before:[Id<Systems>] }
         registry Systems: System
         form system for Systems { body:run, in:phase, after:after, before:before }",
    );
    let tables = file(
        "mail",
        "struct Route { port:i32 }
        registry Phases: Route
        registry Systems: Route",
    );
    for imports in [
        "use std.game.*\nuse mail.{Phases, Systems, Route}",
        "use mail.*\nuse std.game.*",
    ] {
        let client = file(
            "app",
            &format!(
                "{imports}
            define Systems.first = Route {{ port:10 }}
            define Phases.begin = Route {{ port:20 }}
            fn read()->i32 {{ Systems[Systems.first].port + Phases[Phases.begin].port }}
            phase tick
            system count in tick {{ let _ = read() }}"
            ),
        );
        let files = [framework.clone(), tables.clone(), client];
        let built = build(&files).unwrap();
        assert_eq!(built.code.systems.len(), 1);
        let mut session = Session::new(built.code, &[]).unwrap();
        assert_eq!(
            session.call("app.read", vec![]).unwrap(),
            faux::code::Value::Int(30)
        );
        assert!(session.step(vec![]));
        faux::emit_artifacts(&files).unwrap();
    }
    let via_module = file("app", "use std.game
        define game.Phases.tick = game.Phase { before:[], after:[] }
        define game.Phases.ready = game.Phase { before:[game.Phases.tick], after:[] }
        define game.Systems.poll = game.System { run:poll, phase:game.Phases.tick, before:[], after:[game.Systems.begin] }
        define game.Systems.begin = game.System { run:begin, phase:game.Phases.tick, before:[], after:[] }
        fn poll() {}
        fn begin() {}");
    let built = build(&[framework.clone(), via_module]).unwrap();
    assert_eq!(
        built
            .code
            .systems
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["begin", "poll"]
    );
    let wrong = file(
        "app",
        "use std.game.*
        use mail.Phases
        define Phases.tick = mail.Route { port:7 }
        phase tick
        fn poll() {}
        define Systems.poll = System { run:poll, phase:Phases.tick, before:[], after:[] }",
    );
    let error = faux::emit_artifacts(&[framework.clone(), tables, wrong])
        .unwrap_err()
        .join(" ");
    assert!(error.contains("条目需要来自 std.game.Phases"), "{error}");
    let external = file(
        "app",
        "use std.game.*
        phase tick
        extern fn poll()
        define Systems.poll = System { run:poll, phase:Phases.tick, before:[], after:[] }",
    );
    assert!(faux::emit_artifacts(&[framework.clone(), external]).is_err());
    let local = file(
        "app",
        "use std.game.*
        struct Phase { before:[i32], after:[i32] }
        define Phases.tick = Phase { before:[], after:[] }",
    );
    let error = faux::emit_artifacts(&[framework, local])
        .unwrap_err()
        .join(" ");
    assert!(error.contains("条目应为 Phase"), "{error}");
}

#[test]
fn changing_the_library_protocol_releases_the_old_primitive_names() {
    use faux::core::{Kind, Op, PlanTarget};

    let files = library::complete(vec![
        file("std.game", "
            interface Event {}
            interface Component {}
            struct Entity { n:i32 }
            impl Event for Entity {}
            impl Component for Entity {}
            var components<T: Component>: Map<i32, T> = Map()
            impl<T: Component> TypeIndex<T> for i32 {
                type Store = Map<i32, T>
                alias store = components<T>
            }
            extern fn spawn(n:i32)->i32
            extern fn destroy(n:i32)->i32
            extern fn inputs(n:i32)->i32
            extern fn emit(n:i32)->i32
            extern fn events(n:i32)->i32
            extern fn query1(n:i32)->i32
            extern fn query0(n:i32)->i32
            extern fn pairs(n:i32)->i32"),
        file("std.shell", "extern fn snapshot(n:i32)->i32"),
        file("app", "
            use std.game.*
            use std.shell.snapshot
            fn read(k:i32)->i32 {
                k[Entity] = Entity { n:42 }
                components<Entity>[k].n
            }
            fn request()->i32 { snapshot(pairs(query0(query1(events(emit(inputs(destroy(spawn(7))))))))) }"),
    ]);
    let built = build(&files).unwrap();
    let mut session = Session::new(built.code, &[]).unwrap();
    assert_eq!(
        session
            .call("app.read", vec![faux::code::Value::Int(3)])
            .unwrap(),
        faux::code::Value::Int(42)
    );
    let modules = faux::emit_artifacts(&files).unwrap();
    let declarations = || modules.iter().flat_map(|module| &module.decls);
    let entity = declarations()
        .find(|decl| decl.id.name == "Entity")
        .unwrap();
    assert_eq!(entity.kind, Kind::Record);
    let request = declarations()
        .find(|decl| decl.id.name == "request")
        .unwrap();
    let targets = request
        .body
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|node| {
            let Op::Apply { plan } = &node.op else {
                return None;
            };
            let PlanTarget::Decl(id) = &plan.target else {
                return None;
            };
            Some(id.name.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        targets,
        [
            "spawn", "destroy", "inputs", "emit", "events", "query1", "query0", "pairs", "snapshot"
        ]
    );
}

#[test]
fn qualified_runner_calls_use_the_same_contract_as_direct_imports() {
    use faux::{code::Value, core::Op};
    let library = file(
        "std.game",
        "
        extern struct Entity
        interface Component {}
        extern fn spawn()->Entity
        extern fn destroy(entity:Entity)
        extern fn query1<T:Component>()
        extern fn pairs()",
    );
    for (import, prefix) in [
        ("use std.game.*", ""),
        ("use std.game", "game."),
        ("", "std.game."),
    ] {
        let app = file(
            "app",
            &format!(
                "{import}
            struct Count {{ n:i32 }}
            impl {prefix}Component for Count {{}}
            fn create() {{ let id:{prefix}Entity = {prefix}spawn(Count {{ n:7 }}) }}
            fn read()->i32 {{
                var n = 0
                for (_, count) in {prefix}query1::<Count>() {{ n += count.n }}
                n
            }}
            fn clear() {{
                for (id, _) in {prefix}query1::<Count>() {{ {prefix}destroy(id) }}
            }}"
            ),
        );
        let files = [library.clone(), app];
        let modules = faux::emit_artifacts(&files).unwrap();
        let decl = |name: &str| modules[1].decls.iter().find(|d| d.id.name == name).unwrap();
        assert!(
            decl("create")
                .body
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|n| n.op == Op::Spawn)
        );
        assert!(
            decl("create").effects.write
                && decl("read").effects.read
                && decl("clear").effects.write
        );
        let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
        session.call("app.create", vec![]).unwrap();
        assert_eq!(session.call("app.read", vec![]).unwrap(), Value::Int(7));
        session.call("app.clear", vec![]).unwrap();
        assert_eq!(session.call("app.read", vec![]).unwrap(), Value::Int(0));
        let pure = file(
            "bad",
            &format!("{import}\nfn run() {{ let f = fn() {{ let _ = {prefix}spawn() }} }}"),
        );
        let error = faux::emit_artifacts(&[library.clone(), pure])
            .unwrap_err()
            .join(" ");
        assert!(error.contains("纯匿名函数"), "{error}");
    }
}

#[test]
fn explicit_external_effects_are_not_replaced_by_runner_operations() {
    use faux::{code::Value, core::Kind};

    let game = file(
        "std.game",
        "
        var last:i32=0
        var other:i32=1
        interface Event {}
        extern fn emit<T:Event>(value:T) touches last
        struct Price { n:i32 }
        impl Event for Price {}",
    );
    let client = |root: &str| {
        file(
            "app",
            &format!(
                "use std.game.*
        fn send() touches {root} {{ emit(Price {{ n:17 }}) }}"
            ),
        )
    };
    let errors = faux::emit_artifacts(&[game.clone(), client("other")])
        .unwrap_err()
        .join(" ");
    assert!(errors.contains("std.game.last"), "{errors}");
    let files = [game, client("last")];
    let modules = faux::emit_artifacts(&files).unwrap();
    assert_eq!(
        modules[0]
            .decls
            .iter()
            .find(|d| d.id.name == "Price")
            .unwrap()
            .kind,
        Kind::Record
    );
    let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
    session.call("app.send", vec![]).unwrap();
    assert_eq!(session.host_requests.len(), 1);
    assert_eq!(session.host_requests[0].name, "std.game.emit");

    let external = [
        file(
            "std.game",
            "extern struct Entity
            extern fn spawn()->Entity pure",
        ),
        file(
            "std.shell",
            "extern struct WorldSnapshot
            extern fn snapshot()->WorldSnapshot pure",
        ),
        file(
            "app",
            "fn allocate()->std.game.Entity pure { std.game.spawn() }
            fn read()->std.shell.WorldSnapshot pure { std.shell.snapshot() }",
        ),
    ];
    faux::emit_artifacts(&external).unwrap();
    build(&external).unwrap();

    // 单独声明不会挂起与同步运行器的效果一致。
    let protocol = file(
        "std.game",
        "interface Event {}
        extern fn emit<T:Event>(value:T) nosuspend
        struct Sample { n:i32 }
        impl Event for Sample {}
        fn send() { emit(Sample { n:4 }) }",
    );
    let mut session = Session::new(build(&[protocol]).unwrap().code, &[]).unwrap();
    assert_eq!(session.call("std.game.send", vec![]).unwrap(), Value::Unit);
    assert!(session.host_requests.is_empty());
}

#[test]
fn strengthening_a_runner_bound_rechecks_every_use_as_a_regular_external_call() {
    use faux::core::{Kind, Op, PlanTarget};

    let program = |bound: &str, extra: &str| {
        library::complete(vec![
            file(
                "std.game",
                &format!(
                    "
                interface Event {{}}
                interface Stamped {{}}
                extern fn emit<T: {bound}>(value:T)
            "
                ),
            ),
            file(
                "feed",
                &format!(
                    "
                use std.game.*
                struct Sample {{ n:i32 }}
                impl Event for Sample {{}}
                {extra}
                fn publish() {{ emit(Sample {{ n:2 }}) }}
            "
                ),
            ),
        ])
    };
    let role = |built: &faux::Built| {
        let runner = built
            .program
            .files
            .iter()
            .find(|(_, file)| file.module == ["std", "game"])
            .unwrap();
        library::column_role(&runner.1, "Event")
    };
    let old = build(&program("Event", "")).unwrap();
    assert_eq!(role(&old), Some(faux::ast::Record::Event));
    for strengthened in ["Event + Stamped", "Stamped + Event"] {
        let err = build(&program(strengthened, "")).err().unwrap().join("\n");
        assert!(
            err.contains("std.game.Stamped") && err.contains("Sample"),
            "{err}"
        );

        let inputs = program(strengthened, "impl Stamped for Sample {}");
        let updated = build(&inputs).unwrap();
        assert_eq!(role(&updated), None);
        let modules = faux::emit_artifacts(&inputs).unwrap();
        let feed = modules.iter().find(|m| m.pkg == "feed").unwrap();
        assert_eq!(
            feed.decls
                .iter()
                .find(|d| d.id.name == "Sample")
                .unwrap()
                .kind,
            Kind::Record
        );
        let publish = feed.decls.iter().find(|d| d.id.name == "publish").unwrap();
        assert!(publish.body.as_ref().unwrap().nodes.iter().any(|n|
            matches!(&n.op, Op::Apply { plan }
                if matches!(&plan.target, PlanTarget::Decl(id) if id.pkg=="std.game" && id.name=="emit"))));
    }
}

#[test]
fn a_constrained_external_input_uses_result_type_inference_and_checks_the_bound() {
    let sources = |implementation: &str| {
        [
            file(
                "std.game",
                "interface Stamped {}
extern fn inputs<T:Stamped>()->[T]",
            ),
            file(
                "samples",
                &format!(
                    "
            use std.game.*
            struct Reading {{ value:i32 }}
            {implementation}
            fn sum()->i32 {{
                let data:[Reading]=inputs()
                var total=0
                for incoming in data {{ total+=incoming.value }}
                total
            }}"
                ),
            ),
        ]
    };
    let missing = build(&sources("")).err().unwrap().join("\n");
    assert!(
        missing.contains("Stamped") && missing.contains("Reading"),
        "{missing}"
    );
    build(&sources("impl Stamped for Reading {}")).unwrap();
}

#[test]
fn explicit_imports_do_not_become_runner_columns_or_event_operations() {
    use faux::core::{Kind, Op, PlanTarget};
    let api = file("feed", "interface Event {}\ninterface Component {}");
    for (import, local) in [
        ("use feed.*", ""),
        ("use feed.Event\nuse feed.Component", "interface Event {}\ninterface Component {}"),
        ("use feed.{Event,Component}", "interface Component {}"),
    ] {
        let runner = file(
            "std.game",
            &format!("{import}
                {local}
                extern struct Entity
                extern fn emit<T:Event>(item:T)
                extern fn query1<T:Component>()"),
        );
        let app = file(
            "user",
            "use std.game.emit
             struct Record { n:i32 }
             impl feed.Event for Record {}
             fn post() { emit(Record { n:3 }) }",
        );
        let files = [api.clone(), runner, app];
        let built = build(&files).unwrap();
        let module = &built.program.files[1].1;
        for name in ["Component", "Event"] {
            assert_eq!(library::column_role(module, name), None);
        }
        let items = &faux::emit_artifacts(&files).unwrap()[2].decls;
        let record = items.iter().find(|item| item.id.name == "Record").unwrap();
        assert_eq!(record.kind, Kind::Record);
        let post = items.iter().find(|item| item.id.name == "post").unwrap();
        assert!(post.body.as_ref().unwrap().nodes.iter().any(|node|
            matches!(&node.op, Op::Apply { plan }
                if matches!(&plan.target, PlanTarget::Decl(id)
                    if id.pkg == "std.game" && id.name == "emit"))));
    }
}

#[test]
fn an_imported_phase_keeps_its_ordinary_registry_entries() {
    let api = file("feed", "struct Phase { key:i32 }");
    for import in ["use feed.Phase", "use feed.{Phase}"] {
        let runner = file(
            "std.game",
            &format!("{import}
                struct Phase {{ before:[Id<Phases>], after:[Id<Phases>] }}
                registry Phases: Phase
                define Phases.first = Phase {{ key:42 }}
                fn run()->i32 {{ Phases[Phases.first].key }}"),
        );
        let files = [api.clone(), runner];
        let mut session = Session::new(build(&files).unwrap().code, &[]).unwrap();
        assert_eq!(session.call("std.game.run", vec![]).unwrap(), faux::code::Value::Int(42));
        let modules = faux::emit_artifacts(&files).unwrap();
        let table = modules[1].decls.iter().find(|item| item.id.name == "Phases").unwrap();
        let record = modules[0].decls.iter().find(|item| item.id.name == "Phase").unwrap();
        assert!(!library::scheduled_registry(table, record));
    }
}

#[test]
fn a_supplied_module_name_does_not_change_cli_output() {
    let dir = std::env::temp_dir().join(format!("faux-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let evaluate = |module: &str| {
        let library = dir.join("library.fox");
        let app = dir.join("service.fox");
        std::fs::write(&library, file(module, "fn sample()->i32 { 42 }").text).unwrap();
        let code = format!("use {module}.*\nfn receive()->i32 {{ sample() }}");
        std::fs::write(&app, file("service", &code).text).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_fauxc"))
            .arg("run")
            .arg(library)
            .arg(app)
            .args(["--call", "service.receive"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let ordinary = evaluate("std.sample");
    assert_eq!(ordinary.lines().last(), Some("42"));
    assert_eq!(evaluate("std.tide"), ordinary);
    std::fs::remove_dir_all(dir).unwrap();
}
