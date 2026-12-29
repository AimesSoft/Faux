use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

#[test]
fn editing_rechecks_the_source_contract_while_woven_effects_follow_current_behavior() {
    let original = Release::compile(&[SourceFile {
        path: "account.fx".into(),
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
