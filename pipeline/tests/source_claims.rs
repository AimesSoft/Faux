use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

#[test]
fn editing_rechecks_the_source_contract_while_woven_effects_follow_current_behavior() {
    let original = Release::compile(&[SourceFile {
        path: "account.fox".into(),
        is_mod: false,
        text: "module account : sim
            var state:i32 = 0
            var log:i32 = 0
            fn price(n:i32)->i32 pure { n+1 }
            fn buy()->i32 touches state { state=price(state); state }
            fn count()->i32 touches log { log }"
            .into(),
    }])
    .unwrap();
    let updated = original.edit(&json!([{
        "add":"module logger : sim\nuse account.*\npatch trace on account.price { before { log+=1 } }"
    }])).unwrap();
    let opened = Release::decode(&updated.encode().unwrap()).unwrap();
    let effect = |r: &Release| {
        r.modules()[0]
            .decls
            .iter()
            .find(|d| d.id.name == "price")
            .unwrap()
            .effects
            .write
    };
    assert!(!effect(&original));
    assert!(effect(&opened));
    for (target, body, diagnostic) in [
        ("account::price", "{ n+log }", "pure"),
        ("account::buy", "{ log+=1; price(state) }", "touches"),
    ] {
        let error = opened
            .edit(&json!([{"revise":target,"body":body}]))
            .err()
            .unwrap();
        assert!(error.contains(diagnostic), "{error}");
    }
    let revised = opened
        .edit(&json!([{"revise":"account::price","body":"{ n+3 }"}]))
        .unwrap();
    let restored = Release::decode(&revised.encode().unwrap()).unwrap();
    let mut instance = restored.instantiate().unwrap();
    assert_eq!(instance.invoke("account::buy", &[]).unwrap(), 3);
    assert_eq!(instance.invoke("account::count", &[]).unwrap(), 1);
    let mut unchanged = opened.instantiate().unwrap();
    assert_eq!(unchanged.invoke("account::buy", &[]).unwrap(), 1);
}

fn source(pkg: &str, body: &str, is_mod: bool) -> SourceFile {
    SourceFile {
        path: format!("{pkg}.fox"),
        is_mod,
        text: format!("module {pkg} : sim\n{body}"),
    }
}

#[test]
fn external_summaries_are_recomputed_for_old_releases_without_reidentifying_the_program() {
    let file = source(
        "client",
        "
        extern fn clock()->i32
        extern fn increment(n:i32)->i32 pure
        fn value()->i32 { clock()+increment(1) }
        fn unchanged()->i32 { 3 }",
        false,
    );
    let release = Release::compile(&[file]).unwrap();
    let mut stored: serde_json::Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
    let mut altered = stored.clone();
    altered["modules"][0]["decls"][0]["effects"]["external"] = json!(false);
    assert!(Release::decode(&altered.to_string()).is_err());
    for module in stored["modules"].as_array_mut().unwrap() {
        for d in module["decls"].as_array_mut().unwrap() {
            d["effects"].as_object_mut().unwrap().remove("external");
        }
        for import in module["imports"].as_array_mut().unwrap() {
            import["allowed"]
                .as_object_mut()
                .unwrap()
                .remove("external");
        }
    }
    let change = release
        .change(&json!([{"revise":"client::unchanged","body":"{ 8 }"}]))
        .unwrap();
    let old = Release::decode(&stored.to_string()).unwrap();
    assert_eq!(old.version(), release.version());
    assert_eq!(old.modules(), release.modules());
    assert_eq!(
        old.inspect("client::value").unwrap()["definition"]["effects"]["external"],
        true
    );
    let updated = old.derive(&change).unwrap();
    let mut instance = updated.instantiate().unwrap();
    assert_eq!(instance.invoke("client::unchanged", &[]).unwrap(), 8);
}

#[test]
fn independently_built_layers_cannot_hide_an_external_operation_from_a_callback() {
    let host = source(
        "host",
        "
        extern fn clock()->i32
        fn step()->i32 pure { 3 }
        fn work()->i32 { step() }",
        false,
    );
    let callback = source(
        "user",
        "
        use host.*
        fn call(cb:fn()->i32)->i32 { cb() }
        fn run()->i32 { call(work) }",
        false,
    );
    let wrapper = source(
        "edit",
        "
        use host.*
        patch change on host.work at call step { around() { next()+clock() } }",
        true,
    );
    let first = Release::compile(&[host.clone(), callback.clone()]).unwrap();
    let why = first.append(std::slice::from_ref(&wrapper)).err().unwrap();
    assert!(why.contains("效果上限"), "{why}");
    let changed = Release::compile(&[host, wrapper]).unwrap();
    assert_eq!(
        changed.inspect("host::work").unwrap()["definition"]["effects"]["external"],
        true
    );
    let mut modules = first.modules().to_vec();
    modules.push(changed.modules()[1].clone());
    let why = faux_pipeline::link::link(modules, None).err().unwrap();
    assert!(why.contains("外调效果上限"), "{why}");
    let mut sim = callback;
    sim.text = sim.text.replace("cb:fn()", "cb:sim fn()");
    let sim = Release::compile(&[
        source(
            "host",
            "
        extern fn clock()->i32
        fn step()->i32 pure { 3 }
        fn work()->i32 { step() }",
            false,
        ),
        sim,
    ])
    .unwrap();
    let mut modules = sim.modules().to_vec();
    modules.push(changed.modules()[1].clone());
    faux_pipeline::link::link(modules, None).unwrap();
}

#[test]
fn only_omitted_arguments_inherit_default_services_including_queued_calls() {
    let pricing = source(
        "pricing",
        "
        extern fn clock()->i32
        fn read(n:i32=clock(),m:i32=4)->i32 { n+m }
        fn explicit()->i32 { read(5) }
        fn call(cb:fn()->i32)->i32 { cb() }
        fn run()->i32 { call(explicit) }
        task submit(n:i32=clock()) {}
        fn enqueue() { start submit() }
        fn bypass() { start submit(4) }",
        false,
    );
    let release = Release::compile(&[pricing]).unwrap();
    let mut instance = release.instantiate().unwrap();
    assert_eq!(instance.invoke("pricing::run", &[]).unwrap(), 9);
    let external =
        |name| release.inspect(name).unwrap()["definition"]["effects"]["external"] == true;
    assert!(!external("pricing::explicit") && !external("pricing::bypass"));
    assert!(external("pricing::enqueue"));
    let why = release
        .edit(&json!([{"revise":"pricing::explicit", "body":"{ read() }"}]))
        .err()
        .unwrap();
    assert!(why.contains("效果上限"), "{why}");
}

#[test]
fn an_external_operation_added_to_one_default_only_affects_its_users() {
    use faux_exec::abi::Fact;
    let host = source(
        "price",
        "
        extern fn clock()->i32
        fn value(n:i32=#cost 4)->i32 { n }
        fn fixed()->i32 { value(2) }
        fn variable()->i32 { value() }
        fn call(cb:fn()->i32)->i32 { cb() }
        fn run()->i32 { call(fixed) }",
        false,
    );
    let patch = source(
        "update",
        "
        patch sample on price.value at #cost { around() { next()+price.clock() } }",
        true,
    );
    let base = Release::compile(std::slice::from_ref(&host)).unwrap();
    let changed = base.append(std::slice::from_ref(&patch)).unwrap();
    let mut instance = changed.instantiate().unwrap();
    assert_eq!(instance.invoke("price::run", &[]).unwrap(), 2);
    for (name, expected) in [("value", false), ("fixed", false), ("variable", true)] {
        let info = changed.inspect(&format!("price::{name}")).unwrap();
        assert_eq!(
            info["definition"]["effects"]["external"] == true,
            expected,
            "{name}"
        );
    }
    let mut modules = base.modules().to_vec();
    modules.push(changed.modules()[1].clone());
    let linked = faux_pipeline::link::link(modules, None).unwrap();
    let effects = linked
        .changes
        .iter()
        .filter_map(|change| {
            if let Fact::Effects(id) = &change.key
                && change.after.contains("external")
            {
                Some((id.as_str(), change.patch.as_str()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(effects, [("price::variable", "update::sample")]);
    let mut unsafe_host = host;
    unsafe_host.text = unsafe_host.text.replace("call(fixed)", "call(variable)");
    let error = Release::compile(&[unsafe_host, patch]).err().unwrap();
    assert!(error.contains("效果上限"), "{error}");
}
