//! 结构化补丁引用的是变更前查得的登记位置。同文件追加、独立合批都可能改变展开号。
use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const FIRST: &str = "fee::$Stock.item";
const SECOND: &str = "fee::$Stock.other";

fn base(project: bool) -> Release {
    let files = [
        ("base.fox", "module base : sim\nfn idle()->i32 { 0 }", false),
        (
            "fee.fox",
            "module fee : sim
registry Stock:i32
define Stock.item=2
define Stock.other=10
fn read()->i32 { var n=0; for (_,item) in Stock { n+=item }; n }",
            true,
        ),
    ]
    .map(|(path, text, is_mod)| SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod,
    });
    if project {
        Release::compile_project(&files)
    } else {
        Release::compile(&files)
    }
    .unwrap()
}

fn root(base: &Release, target: &str) -> Value {
    let key = base.inspect(target).unwrap()["definition"]["body"]["root"].clone();
    assert!(key.as_str().unwrap().starts_with('b'));
    key
}

fn patch(base: &Release, id: &str, target: &str, op: &str, n: i32) -> Value {
    json!({"patch":id,"target":target,"key":root(base,target),"op":op,"value":n})
}

fn bound(next: &Release, id: &str, target: &str) {
    assert_eq!(
        next.inspect(id).unwrap()["editableTarget"],
        json!({"owner":target,"key":root(next,target)})
    );
}

fn reopen(next: Release, expected: i32) -> Release {
    let check = |r: &Release| {
        assert_eq!(
            r.instantiate().unwrap().invoke("fee::read", &[]).unwrap(),
            expected
        );
    };
    let encoded = next.encode().unwrap();
    let decoded = Release::decode(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);
    check(&decoded);
    if decoded.project_revision().is_none() {
        return decoded;
    }
    let rebuilt = Release::decode_project(&decoded.encode_project().unwrap()).unwrap();
    assert_eq!(rebuilt.encode().unwrap(), encoded);
    check(&rebuilt);
    check(&Release::compile(&rebuilt.project_files().unwrap()).unwrap());
    rebuilt
}

#[test]
fn appending_moves_new_and_existing_selectors_with_their_own_registration() {
    for project in [false, true] {
        let original = base(project);
        let raise = patch(&original, "fee::raise", FIRST, "add", 3);
        let first = reopen(original.edit(&json!([raise])).unwrap(), 15);
        assert_ne!(root(&first, FIRST), root(&original, FIRST));
        bound(&first, "fee::raise", FIRST);

        let double = patch(&first, "fee::twice", SECOND, "scale", 2);
        let outside = patch(&first, "external_fee::extra", FIRST, "add", 4);
        for edits in [json!([double, outside]), json!([outside, double])] {
            let next = reopen(first.edit(&edits).unwrap(), 29);
            assert_ne!(root(&next, FIRST), root(&first, FIRST));
            bound(&next, "fee::raise", FIRST);
            bound(&next, "external_fee::extra", FIRST);
            bound(&next, "fee::twice", SECOND);
            assert_eq!(
                next.inspect("fee::raise").unwrap()["origin"],
                first.inspect("fee::raise").unwrap()["origin"]
            );
        }
    }
}

#[test]
fn separately_compiled_patches_bind_to_the_same_site_in_batch_order() {
    for project in [false, true] {
        let original = base(project);
        let raise = patch(&original, "fee::raise", FIRST, "add", 3);
        let twice = patch(&original, "fee::twice", FIRST, "scale", 2);
        for (a, b, n) in [(&raise, &twice, 17), (&twice, &raise, 20)] {
            let direct = original.edit(&json!([a, b])).unwrap();
            let changes = [a, b].map(|e| original.change(&json!([e])).unwrap());
            let (merged, next) = original.preview_batch(&changes).unwrap();
            assert_eq!(next.encode().unwrap(), direct.encode().unwrap());
            assert_eq!(
                original.derive(&merged).unwrap().encode().unwrap(),
                next.encode().unwrap()
            );
            let next = reopen(next, n);
            bound(&next, "fee::raise", FIRST);
            bound(&next, "fee::twice", FIRST);
        }
    }
}

#[test]
fn a_changed_registration_requires_an_explicit_new_site() {
    for project in [false, true] {
        let original = base(project);
        let raise = patch(&original, "fee::raise", FIRST, "add", 3);
        let revise = json!({"revise":FIRST,"body":"{5}"});
        let before = original.encode().unwrap();
        let err = original.edit(&json!([revise, raise])).err().unwrap();
        assert!(err.contains("无唯一对应"), "{err}");
        assert_eq!(original.encode().unwrap(), before);

        let first = original.edit(&json!([raise])).unwrap();
        let extra = json!({"patch":"fee::extra","target":"fee::read","op":"add","value":7});
        assert!(first.edit(&json!([revise, extra])).is_err());
        let other = first
            .edit(&json!([
                revise, extra, {"retarget":"fee::raise","target":"fee::read","key":"$entry"}
            ]))
            .unwrap();
        let selected = root(&other, FIRST);
        let next = reopen(
            first
                .edit(&json!([
                    revise, extra, {"retarget":"fee::raise","target":FIRST,"key":selected}
                ]))
                .unwrap(),
            25,
        );
        bound(&next, "fee::raise", FIRST);
        assert_eq!(
            next.inspect("fee::raise").unwrap()["introducedTarget"]["key"],
            root(&first, FIRST)
        );
    }
}
