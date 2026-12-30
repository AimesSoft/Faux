use faux::{SourceFile, code::Value, emit_artifacts, run::Session};

fn files(body: &str) -> [SourceFile; 2] {
    let library = "
        private const unit:i32 = 1
        private var bias:i32 = 0
        private fn inner(n:i32)->i32 { n + unit + bias }
        private fn pass<T>(n:T)->T { n }
        private struct Raw { amount:i32 }
        struct Item { amount:i32 }
        private fn Item.adjust(self:Item)->i32 { pass(inner(self.amount)) }
        fn step(n:i32)->i32 { let item = Item { amount:n }; item.adjust() }";
    [("lib.rules", library), ("client", body)].map(|(name, text)| SourceFile {
        path: format!("{name}.fox"),
        text: format!("module {name} : sim\n{text}"),
        is_mod: name == "client",
    })
}

#[test]
fn ordinary_lookups_and_host_calls_respect_module_visibility() {
    let files = files("use lib.rules.*\nfn inner()->i32 { step(1) }");
    let mut session = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
    assert_eq!(
        session.call("client::inner", vec![]).unwrap(),
        Value::Int(2)
    );
    assert!(
        session
            .call("lib.rules::inner", vec![Value::Int(1)])
            .is_err()
    );
    assert!(session.call("lib.rules::Item.adjust", vec![]).is_err());
    let artifacts = emit_artifacts(&files).unwrap();
    for decl in &artifacts[0].decls {
        let private = !matches!(decl.id.name.as_str(), "step" | "Item");
        assert_eq!(decl.private, private, "{}", decl.id.name);
        let json = serde_json::to_value(decl).unwrap();
        assert_eq!(json.get("private").is_some(), private);
    }
}

#[test]
fn private_names_are_not_imported_or_exposed_by_receiver_syntax() {
    for source in [
        "use lib.rules.inner",
        "use lib.rules.{step, unit}",
        "use lib.rules.*\nfn f()->i32 { inner(1) }",
        "use lib.rules\nfn f()->i32 { rules.pass(2) }",
        "fn f()->i32 { lib.rules.inner(1) }",
        "fn f() { let g = lib.rules.inner }",
        "fn f() { lib.rules.bias = 3 }",
        "fn f(x:lib.rules.Raw)->i32 { x.amount }",
        "use lib.rules.*\nfn f(x:Item)->i32 { Item.adjust(x) }",
        "use lib.rules.*\nfn f(x:Item)->i32 { x.adjust() }",
        "patch edit on lib.rules.inner { around(n) { lib.rules.inner(n) } }",
        "patch edit on lib.rules.inner { around(n) { next(n) + unit } }",
    ] {
        let files = files(source);
        assert!(emit_artifacts(&files).is_err(), "{source}");
        assert!(faux::build(&files).is_err(), "{source}");
    }
}

#[test]
fn editing_an_internal_target_does_not_require_importing_its_name() {
    for target in ["lib.rules.inner", "lib.rules.Item.adjust"] {
        let files = files(&format!("patch edit on {target} {{ map(x) {{ x+5 }} }}"));
        emit_artifacts(&files).unwrap();
        let mut session = Session::new(faux::build(&files).unwrap().code, &[]).unwrap();
        assert_eq!(
            session
                .call("lib.rules::step", vec![Value::Int(1)])
                .unwrap(),
            Value::Int(7)
        );
    }
}
