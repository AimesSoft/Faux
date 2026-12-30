//! 泛型状态实参是根身份的一部分，即使读写的值类型不含该实参。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::release::Release;
use serde_json::{Value, json};

const TAGS: &str = "module tags : sim\nstruct Factor { value:i32 }";
const OTHER: &str = "module tags : sim\nstruct Factor { value:i32, label:i32 }";
const GROWTH: &str = "module growth : sim
use tags.Factor
var rate<T>: i32 = 2
fn scale(n:i32)->i32 { n * rate<Factor> }
patch wrap on notebook.score { around(n){ scale(next(n)) } }";

fn base(source: &str) -> Release {
    Release::compile(&[SourceFile {
        path: "notebook.fox".into(),
        text: source.into(),
        is_mod: false,
    }])
    .unwrap()
}

fn replace_tags() -> Value {
    json!([{"remove":"tags"}, {"add":OTHER}])
}

#[test]
fn a_program_can_locate_the_read_by_its_state_argument_and_reject_silent_rebinding() {
    let base = base(include_str!("../../examples/evolving/self_edit.fox"));
    let dir = std::env::temp_dir().join(format!("faux-state-args-{}", std::process::id()));
    let add = json!([{"add":TAGS},{"add":GROWTH}]);
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        assert!(exe.report().aot.contains("notebook::score"));
        assert!(exe.report().compiled.is_empty() && exe.report().bytecode.is_empty());
        let mut live = Instance::new(exe).unwrap();
        let mut call =
            |name: &str, args: &[Value]| live.invoke(&format!("notebook::{name}"), args).unwrap();
        assert_eq!(call("compose", &[json!(add.to_string())]), 2);
        assert_eq!(call("status", &[]), "Adopted");
        for (target, id, amount, before, after) in [
            ("growth::scale", "bonus::tip", 3, 4, 7),
            ("tags::Factor", "bump::rate", 1, 7, 9),
        ] {
            let args = [json!(id), json!(target), json!("/uses/0"), json!(amount)];
            assert_eq!(call("adjust_use", &args), before);
            assert_eq!(call("status", &[]), "Adopted");
            assert_eq!(call("score", &[json!(1)]), after);
        }
        let edits = json!(replace_tags().to_string());
        let reply = call("review", &[edits.clone(), json!("growth::scale")]);
        let report: Value = serde_json::from_str(reply.as_str().unwrap()).unwrap();
        assert_eq!(report["error"], "growth 仍依赖已撤销的 tags");
        let version = call("version", &[]);
        assert_eq!(call("compose", &[edits]), 9);
        assert_eq!(call("status", &[]), "Conflict");
        assert_eq!(call("version", &[]), version);
        assert_eq!(call("score", &[json!(1)]), 9);
        assert_eq!(live.generation(), 3);
        let plan = live.executable().report();
        if profile == Profile::Interpreter {
            assert!(plan.compiled.is_empty() && plan.bytecode.contains_key("growth::scale"));
        } else {
            assert!(plan.bytecode.is_empty() && plan.compiled.contains("growth::scale"));
        }
        let reopened = Release::decode(&live.current_release().encode().unwrap()).unwrap();
        assert!(reopened.edit(&replace_tags()).is_err());
        assert_eq!(
            reopened
                .instantiate()
                .unwrap()
                .invoke("notebook::score", &[json!(1)])
                .unwrap(),
            9
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

const HOST: &str = "module notebook : sim\nfn score(n:i32)->i32 { n+1 }";

#[test]
fn a_complete_old_import_table_can_be_reopened_but_a_partial_or_modified_one_cannot() {
    let release = base(HOST)
        .edit(&json!([
            {"add":TAGS},
            {"add":GROWTH},
            {"add":"module repeat : sim\nuse tags.Factor\nvar slot<T>: i32 = 5\nfn read()->i32 { slot<Factor> }"}
        ]))
        .unwrap();
    let encoded = release.encode().unwrap();
    let current = release.modules();
    let mut old = current.to_vec();
    let archive = |modules: &[faux::core::Artifact]| {
        encoded.replace(
            &serde_json::to_string(current).unwrap(),
            &serde_json::to_string(modules).unwrap(),
        )
    };
    for module in &mut old[2..] {
        let tag = module.imports.pop().unwrap();
        assert_eq!(tag.target.pkg, "tags");
        assert_eq!(tag.target.name, "Factor");
    }
    let previous = archive(&old);
    let opened = Release::decode(&previous).unwrap();
    // 此例没有条件、通知次序或旧格式缺失的效果位，可直接核对原格式版本摘要。
    assert_eq!(
        opened.version(),
        faux_pipeline::resume::digest(previous.as_bytes())
    );
    assert_eq!(opened.encode().unwrap(), encoded);
    assert_eq!(opened.version(), release.version());
    assert_eq!(
        opened.inspect("growth::*").unwrap(),
        release.inspect("growth::*").unwrap()
    );
    let prior =
        faux_pipeline::evolution::Revision::from_modules(old.clone(), opened.hosts()).unwrap();
    assert_eq!(
        prior.loaded().program.config.session,
        opened
            .load_program(Default::default())
            .unwrap()
            .program
            .config
            .session
    );
    assert!(opened.edit(&replace_tags()).is_err());
    let detached = opened
        .edit(&json!([
            {"remove":"repeat"}, {"remove":"tags"}, {"add":OTHER},
            {"revise":"growth::scale","body":"{ n*3 }"}
        ]))
        .unwrap();
    let detached = Release::decode(&detached.encode().unwrap()).unwrap();
    assert!(
        detached.inspect("growth::*").unwrap()["bindings"]
            .get("tags")
            .is_none()
    );
    assert_eq!(
        detached
            .instantiate()
            .unwrap()
            .invoke("notebook::score", &[json!(1)])
            .unwrap(),
        6
    );
    let mut missing = old.clone();
    missing[2].imports.clear();
    assert!(Release::decode(&archive(&missing)).is_err());
    old[3] = current[3].clone();
    assert!(Release::decode(&archive(&old)).is_err());
    let mut changed = current.to_vec();
    changed[2].imports.last_mut().unwrap().target.name = "wrong".into();
    assert!(Release::decode(&archive(&changed)).is_err());
}

#[test]
fn default_arguments_writes_and_disabled_clauses_bind_the_type_provider() {
    let root = base(HOST);
    for (body, owner, uses, active) in [
        (
            "fn scale(n:i32, x:i32=rate<Map<i32,Factor?>>)->i32 { n*x }",
            "growth::scale",
            1,
            true,
        ),
        (
            "fn scale(n:i32)->i32 { rate<[Factor]> = 2; n*rate<[Factor]> }",
            "growth::scale",
            2,
            true,
        ),
        (
            "fn scale(n:i32)->i32 { n*2 }\npatch conditional when false on growth.scale { after { rate<Factor> = 3 } }",
            "growth::conditional",
            1,
            false,
        ),
        (
            "fn scale(n:i32)->i32 { n*2 }\npatch conditional when rate<Factor> == 2 on growth.scale { after {} }",
            "growth::conditional",
            1,
            true,
        ),
    ] {
        let growth = GROWTH.replace("fn scale(n:i32)->i32 { n * rate<Factor> }", body);
        let build = |tags: &str| root.edit(&json!([{"add":tags},{"add":growth}])).unwrap();
        let first = build(TAGS);
        let release = Release::decode(&first.encode().unwrap()).unwrap();
        let provider = release.inspect("tags::*").unwrap();
        let package = release.inspect("growth::*").unwrap();
        assert_eq!(package["bindings"]["tags"], provider["origin"]);
        assert_ne!(
            package["origin"],
            build(OTHER).inspect("growth::*").unwrap()["origin"]
        );
        let found = release.inspect("tags::Factor").unwrap();
        let references = found["uses"].as_array().unwrap();
        assert_eq!(references.len(), uses);
        let consumer = release.inspect(owner).unwrap();
        assert_eq!(consumer["active"], active);
        for use_site in references {
            assert_eq!(use_site["owner"], owner);
            let site = consumer["sites"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["key"] == use_site["key"])
                .unwrap();
            assert_eq!(site["references"], json!(["growth::rate", "tags::Factor"]));
        }
        let imports = &release.modules().last().unwrap().imports;
        assert_eq!(
            imports.iter().filter(|i| i.target.pkg == "tags").count(),
            usize::from(active)
        );
        assert!(release.edit(&replace_tags()).is_err());
        assert_eq!(
            release
                .instantiate()
                .unwrap()
                .invoke("notebook::score", &[json!(1)])
                .unwrap(),
            4
        );
    }
}

#[test]
fn generic_call_and_state_use_share_an_existing_import() {
    let growth = format!(
        "{GROWTH}\nfn take<T>(n:T)->i32 {{ 2 }}\nfn local()->i32 {{ take(Factor {{ value:1 }}) }}"
    );
    let release = base(HOST)
        .edit(&json!([{"add":TAGS},{"add":growth}]))
        .unwrap();
    let imports = &release.modules().last().unwrap().imports;
    assert_eq!(imports.iter().filter(|i| i.target.pkg == "tags").count(), 1);
    let mut stored: Value = serde_json::from_str(&release.encode().unwrap()).unwrap();
    stored["modules"][2]["imports"]
        .as_array_mut()
        .unwrap()
        .retain(|i| i["target"]["pkg"] != "tags");
    assert!(Release::decode(&stored.to_string()).is_err());
    let caller = release.inspect("growth::local").unwrap();
    let apply = caller["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["op"]["apply"].is_object())
        .unwrap();
    assert_eq!(apply["references"], json!(["growth::take", "tags::Factor"]));
}
