//! 走 C 函数表使用的同一 JSON 命令。宿主只能请求受检逻辑位置，不能读写内部地址。
use faux::SourceFile;
use faux_host::Host;
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::{Value, json};

fn call(host: &mut Host, request: Value) -> Result<Value, Error> {
    host.dispatch(serde_json::from_value(request).unwrap(), None)
}

fn profiles(base: &Release, mut run: impl FnMut(&mut Host)) {
    run(&mut Host::open(base.clone()).unwrap());
    #[cfg(feature = "native")]
    {
        use faux_native::delivery::{Executable, Profile};
        let cache = std::env::temp_dir().join(format!(
            "faux-host-handles-{}-{}",
            std::process::id(),
            base.version()
        ));
        for mode in [Profile::Interpreter, Profile::Jit] {
            let built =
                Executable::build_program(base.clone(), Default::default(), &cache, mode).unwrap();
            run(&mut Host::native(built).unwrap());
        }
        std::fs::remove_dir_all(cache).unwrap();
    }
}

#[test]
fn tracked_handles_follow_an_adoption_but_borrows_pin_it_and_stale_references_stay_dead() {
    let sources = faux::library::complete(vec![SourceFile {
        path: "ledger.fx".into(),
        text: r#"
module ledger : sim
struct Account { payments:[i32] }
var account:Account=default
fn record(n:i32) { account.payments.push(n) }
fn reset() { account.payments.clear(); record(12) }
"#
        .into(),
        is_mod: false,
    }]);
    let base = Release::compile(&sources).unwrap();
    let change=base.change(&json!([{"add":"module audit : sim\nuse ledger.*\nextend Account { fee:i32=7 }\nfn charge(){ account.payments[0]+=account.fee }"}])).unwrap();
    let track =
        json!({"track":{"name":"ledger::account","path":[{"Field":"payments"},{"Index":0}]}});
    let record = json!({"invoke":{"entry":"ledger::record","args":[12]}});
    let mut other = Host::open(base.clone()).unwrap();
    call(&mut other, record.clone()).unwrap();
    let other_id = call(&mut other, track.clone()).unwrap();
    profiles(&base, |host| {
        call(host, record.clone()).unwrap();
        let id = call(host, track.clone()).unwrap();
        assert_ne!(id, other_id);
        let read = json!({"read":{"id":id}});
        let borrow = json!({"borrow":{"id":id,"origin":"ledger-worker"}});
        assert_eq!(call(&mut other, read.clone()), Err(Error::Stale));
        assert_eq!(call(host, read.clone()).unwrap(), 12);
        let lease = call(host, borrow.clone()).unwrap();
        assert_ne!(lease, id);
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["handles"], json!([id]));
        assert_eq!(status["borrows"], json!([lease]));
        assert_eq!(
            status["blockers"],
            json!(["Borrow → ledger-worker → ledger::account.payments[0]"])
        );
        let adopt = json!({"adopt":change});
        assert!(matches!(call(host, adopt.clone()), Err(Error::Blocked(_))));
        assert!(matches!(
            call(host, json!("export")),
            Err(Error::Blocked(_))
        ));
        let release = json!({"release":{"id":lease}});
        assert_eq!(call(host, release.clone()).unwrap(), Value::Null);
        assert_eq!(call(host, release), Err(Error::Stale));
        assert_eq!(call(host, adopt).unwrap()["generation"], 1);
        call(host, json!({"invoke":{"entry":"audit::charge","args":[]}})).unwrap();
        assert_eq!(call(host, read.clone()).unwrap(), 19);
        call(host, json!({"invoke":{"entry":"ledger::reset","args":[]}})).unwrap();
        assert_eq!(call(host, read.clone()), Err(Error::Stale));
        assert_eq!(call(host, borrow), Err(Error::Stale));
        let fresh = call(host, track.clone()).unwrap();
        assert_eq!(call(host, json!({"read":{"id":fresh}})).unwrap(), 12);
        let held = call(host, json!({"borrow":{"id":fresh,"origin":"closing"}})).unwrap();
        for n in [id.clone(), fresh.clone()] {
            call(host, json!({"release":{"id":n}})).unwrap();
        }
        assert!(matches!(
            call(host, json!("export")),
            Err(Error::Blocked(_))
        ));
        call(host, json!({"release":{"id":held}})).unwrap();
        assert_eq!(call(host, read), Err(Error::Stale));
        let end = call(host, json!("status")).unwrap();
        for name in ["handles", "borrows", "blockers"] {
            assert_eq!(end[name], json!([]));
        }
    });
}
