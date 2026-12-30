use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

fn restored(release: Release) -> Release {
    let bytes = release.encode().unwrap();
    let reopened = Release::decode(&bytes).unwrap();
    assert_eq!(bytes, reopened.encode().unwrap());
    reopened
}

fn base() -> Release {
    restored(
        Release::compile(&[SourceFile {
            path: "missing/service.fox".into(),
            text: "module service : sim
            private const unit:i32 = 1
            private fn inner(n:i32)->i32 { n+unit }
            fn step(n:i32)->i32 { inner(n) }"
                .into(),
            is_mod: false,
        }])
        .unwrap(),
    )
}

#[test]
fn editing_can_bind_an_internal_definition_without_making_it_an_entry() {
    let base = base();
    let inspect = base.inspect("service::inner").unwrap();
    assert_eq!(inspect["definition"]["private"], true);
    assert_eq!(inspect["uses"][0]["owner"], "service::step");
    let delta = base
        .change(&json!([
            {"revise":"service::inner", "body":"{ n+unit*2 }"},
            {"patch":"more::tip","target":"service::inner","op":"add","value":4}
        ]))
        .unwrap();
    let edited = restored(base.derive(&delta).unwrap());
    assert!(edited.derive(&delta).is_err());
    let after = edited.inspect("service::inner").unwrap();
    assert_eq!(after["origin"], inspect["origin"]);
    assert_eq!(after["introducedBody"], inspect["editableBody"]);
    assert_eq!(after["layers"][0]["id"], "more::tip");
    assert_ne!(after["revision"], inspect["revision"]);
    let again = restored(
        edited
            .edit(&json!([{"revise":"service::inner", "body":after["introducedBody"]}]))
            .unwrap(),
    );
    for (release, value) in [(base, 2), (edited, 7), (again, 6)] {
        let mut instance = release.instantiate().unwrap();
        assert!(instance.invoke("service::inner", &[json!(1)]).is_err());
        assert_eq!(
            instance.invoke("service::step", &[json!(1)]).unwrap(),
            value
        );
        assert!(
            release
                .edit(&json!([{"add":"module bad : sim\nfn f()->i32 { service.inner(1) }"}]))
                .is_err()
        );
    }
}

#[test]
fn private_implementation_and_advice_keep_their_lexical_scopes() {
    let base = base();
    let patch = "module update : sim\nprivate const unit:i32=3\npatch edit on service.step at call inner { map(x) { x+unit } }";
    let edited = restored(base.edit(&json!([{"add":patch}])).unwrap());
    assert_eq!(
        edited
            .instantiate()
            .unwrap()
            .invoke("service::step", &[json!(1)])
            .unwrap(),
        5
    );
    for edits in [
        json!([{"revise":"service::inner","body":"{ n+update.unit }"}]),
        json!([{"revise":"update::edit","body":"{ x+service.unit }"}]),
        json!([{"revise":"service::inner","body":"{ true }"}]),
        json!([{"revise":"service::inner","body":"{ unit=5; n }"}]),
        json!([{"add":"module bad : sim\nuse service.inner"}]),
        json!([{"add":"module bad : sim\npatch edit on service.inner { map(x) { x+service.unit } }"}]),
    ] {
        assert!(edited.edit(&edits).is_err(), "{edits}");
    }
}
