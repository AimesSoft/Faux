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
        path: "ledger.fox".into(),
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
        let borrow = json!({"borrow":{"id":fresh,"origin":"closing"}});
        let held = call(host, borrow.clone()).unwrap();
        let second = call(host, borrow).unwrap();
        for n in [id.clone(), fresh.clone()] {
            call(host, json!({"release":{"id":n}})).unwrap();
        }
        let origin = "closing → ledger::account.payments[0]";
        let first = json!({"id":held,"handle":fresh,"generation":1,"origin":origin});
        let last = json!({"id":second,"handle":fresh,"generation":1,"origin":origin});
        assert_eq!(
            call(host, json!("status")).unwrap()["borrow_details"],
            json!([first, last])
        );
        call(host, json!({"release":{"id":held}})).unwrap();
        assert_eq!(
            call(host, json!("status")).unwrap()["borrow_details"],
            json!([last])
        );
        assert!(matches!(
            call(host, json!("export")),
            Err(Error::Blocked(_))
        ));
        call(host, json!({"release":{"id":second}})).unwrap();
        assert_eq!(call(host, read), Err(Error::Stale));
        let end = call(host, json!("status")).unwrap();
        for name in ["handles", "borrows", "borrow_details", "blockers"] {
            assert_eq!(end[name], json!([]));
        }
    });
}

#[test]
fn registered_messages_follow_body_revisions_but_check_identity_and_nested_layouts() {
    let handlers = r#"
module handlers : sim
struct Sample { n:i32 }
struct Listener { on_event:escaping fn(i32)->i32 }
fn add(n:i32)->i32 { n+1 }
fn read(items:[Sample])->i32 { 17 }
fn make()->[Sample] { [] }
fn run(listener:Listener)->i32 { 0 }
"#;
    let base = Release::compile(&[
        SourceFile {
            text: "module svc : sim\nfn ready()->bool { true }".into(),
            path: "svc.fox".into(),
            is_mod: false,
        },
        SourceFile {
            text: handlers.into(),
            path: "events.fox".into(),
            is_mod: true,
        },
    ])
    .unwrap();
    let patch = base
        .change(&json!([
            {"revise":"handlers::add","body":"{ n+2 }"},
            {"add":"module schema : sim\nuse handlers.*\nextend Sample { price:i32=1 }"}
        ]))
        .unwrap();
    let next = base.derive(&patch).unwrap();
    let replace = next
        .change(&json!([
            {"remove":"schema"}, {"remove":"handlers"}, {"add":handlers.replace("n+1","n+8")}
        ]))
        .unwrap();
    let register = |entry, params: Value, result| json!({"register":{"entry":entry,"params":params,"result":result}});
    let int = register("handlers::add", json!(["i32"]), "i32");
    let mut other = Host::open(base.clone()).unwrap();
    let deliver = |id: &Value, args: Value| json!({"deliver":{"id":id,"args":args}});
    profiles(&base, |host| {
        for invalid in [
            register("handlers::add", json!(["bool"]), "i32"),
            register("handlers::add", json!([]), "i32"),
            register("handlers::add", json!(["i32"]), "bool"),
            register("handlers::run", json!(["handlers::Listener"]), "i32"),
        ] {
            assert!(matches!(call(host, invalid), Err(Error::Failed(_))));
        }
        let add = call(host, int.clone()).unwrap();
        let input = call(
            host,
            register("handlers::read", json!(["array<handlers::Sample>"]), "i32"),
        )
        .unwrap();
        let output = call(
            host,
            register("handlers::make", json!([]), "array<handlers::Sample>"),
        )
        .unwrap();
        let message = deliver(&add, json!([2]));
        assert_eq!(call(&mut other, message.clone()), Err(Error::Stale));
        assert_eq!(call(host, message.clone()).unwrap(), 3);
        assert_eq!(call(host, deliver(&input, json!([[]]))).unwrap(), 17);
        assert_eq!(call(host, deliver(&output, json!([]))).unwrap(), json!([]));
        let adopted = call(host, json!({"adopt":patch})).unwrap();
        assert_eq!(adopted["blockers"], json!([]));
        assert_eq!(adopted["registrations"], json!([add, input, output]));
        assert_eq!(call(host, message.clone()).unwrap(), 4);
        assert_eq!(call(host, deliver(&input, json!([[]]))), Err(Error::Stale));
        assert_eq!(call(host, deliver(&output, json!([]))), Err(Error::Stale));
        call(host, json!({"adopt":replace})).unwrap();
        assert_eq!(call(host, message.clone()), Err(Error::Stale));
        let fresh = call(host, int.clone()).unwrap();
        assert_eq!(call(host, deliver(&fresh, json!([2]))).unwrap(), 10);
        for id in [add, input, output, fresh] {
            call(host, json!({"release":{"id":id}})).unwrap();
        }
        assert_eq!(call(host, message), Err(Error::Stale));
        assert_eq!(
            call(host, json!("status")).unwrap()["registrations"],
            json!([])
        );
    });
}

#[test]
fn a_reintroduced_variant_cannot_receive_messages_bound_to_the_old_extension() {
    let base = Release::compile(&[SourceFile {
        path: "inventory.fox".into(),
        text: r#"
module inventory : sim
enum Grade { Base, Plus(i32) }
fn show(g:Grade)->i32 { match g { Grade.Base => 0, Grade.Plus(n) => n } }
fn echo(items:[Grade])->[Grade] { items.clone() }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let extension =
        "module extras : sim\nuse inventory.*\nextend Grade { Beta(x:i32) else Grade.Plus(x+3) }";
    let original = base.edit(&json!([{"add":extension}])).unwrap();
    let revise = original
        .change(&json!([{"revise":"inventory::Grade.Beta","body":"{ Grade.Plus(x+4) }"}]))
        .unwrap();
    let revised = original.derive(&revise).unwrap();
    let replace = revised
        .change(&json!([{"remove":"extras"},{"add":extension.replace("x+3","x+6")}]))
        .unwrap();
    let replaced = revised.derive(&replace).unwrap();
    let origin =
        |release: &Release| release.inspect("inventory::Grade.Beta").unwrap()["origin"].clone();
    assert_eq!(origin(&original), origin(&revised));
    assert_ne!(origin(&original), origin(&replaced));
    profiles(&original, |host| {
        let register = json!({"register":{"entry":"inventory::show","params":["inventory::Grade"],"result":"i32"}});
        let direct = call(host, register.clone()).unwrap();
        let list = "array<inventory::Grade>";
        let nested = call(
            host,
            json!({"register":{"entry":"inventory::echo","params":[list],"result":list}}),
        )
        .unwrap();
        let deliver = |id: &Value| json!({"deliver":{"id":id,"args":[{"Beta":7}]}});
        let empty = json!({"deliver":{"id":nested,"args":[[]]}});
        assert_eq!(call(host, deliver(&direct)).unwrap(), 10);
        call(host, json!({"adopt":revise})).unwrap();
        assert_eq!(call(host, deliver(&direct)).unwrap(), 11);
        assert_eq!(call(host, empty.clone()).unwrap(), json!([]));
        call(host, json!({"adopt":replace})).unwrap();
        assert_eq!(call(host, deliver(&direct)), Err(Error::Stale));
        assert_eq!(call(host, empty), Err(Error::Stale));
        let fresh = call(host, register.clone()).unwrap();
        assert_eq!(call(host, deliver(&fresh)).unwrap(), 13);
    });
}

#[test]
fn old_closures_cannot_be_reinterpreted_as_the_current_revision() {
    let base = Release::compile(&[SourceFile {
        path: "closures.fox".into(),
        text: r#"
module closures : sim
fn calc(x:i32,n:i32)->i32 { x+n }
fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { calc(x,n) } }
fn apply(f:escaping fn(i32)->i32,x:i32)->i32 { f(x) }
fn zero(f:escaping fn()->i32)->i32 { f() }
fn constant()->escaping fn()->i32 { fn() { 42 } }
struct Row { items:[escaping fn(i32)->i32] }
enum Reply { Some(Row), Empty }
fn batch()->Reply { Reply.Some(Row { items:[make(7),make(8)] }) }
extern fn fetch()->Reply
extern fn consume(row:Reply)->i32
fn received()->Reply { fetch() }
fn outgoing()->i32 { consume(Reply.Some(Row { items:[make(4)] })) }
fn run(r:Reply)->i32 {
    match r {
        Reply.Some(row) => apply(row.items[0],2) + apply(row.items[1],3),
        Reply.Empty => 0
    }
}
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"closures::calc","body":"{ x*n }"}]))
        .unwrap();
    let invoke = |entry: &str, args: Value| json!({"invoke":{"entry":format!("closures::{entry}"),"args":args}});
    let mut other = Host::open(base.clone()).unwrap();
    // 从同一版本的低层执行器取得完全符合布局的闭包。复制出来的环境不能绕过编号。
    use faux_exec::reference::{FrameMeter, Session};
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let loaded = base.load(&script).unwrap();
    let mut raw = Session::new(&loaded.program).unwrap();
    let forged = raw
        .root_values(
            "closures::make",
            &[json!(4)],
            0,
            false,
            FrameMeter {
                budget: loaded.program.config.budget,
                fuel: loaded.program.config.fuel,
            },
        )
        .unwrap()
        .unwrap()
        .unwrap();
    profiles(&base, |host| {
        // 与当前布局相符的原始函数仍携带创建版本，不能用重放记录传过分支边界。
        let row = json!({"Some":{"items":[forged]}});
        let empty = json!({"Some":{"items":[]}});
        for (entry, service, args, result) in [
            ("received", "fetch", json!([]), row.clone()),
            ("outgoing", "consume", json!([row]), json!(9)),
            ("received", "fetch", json!([]), empty.clone()),
        ] {
            let replay = json!([{"entry":format!("closures::{service}"),"args":args,"result":{"Ok":result}}]);
            let id = call(
                host,
                json!({"trial":{"change":change,"generation":0,"replay":replay}}),
            )
            .unwrap();
            let response = call(
                host,
                json!({"trial_work":{"id":id,"entry":format!("closures::{entry}"),"args":[]}}),
            );
            let status = call(host, json!({"trial_status":{"id":id}})).unwrap();
            if result == empty {
                assert_eq!(response.unwrap()["value"], empty);
                assert_eq!(status["remaining"], 0);
            } else {
                assert!(
                    matches!(&response,Err(Error::Unavailable(why)) if why.contains("可复制")),
                    "{response:?}"
                );
                assert_eq!(status["remaining"], 1);
                assert!(matches!(
                    call(host, json!({"promote":{"id":id}})),
                    Err(Error::Unavailable(_))
                ));
            }
            assert_eq!(status["closures"], json!([]));
            call(host, json!({"release":{"id":id}})).unwrap();
        }
        let outgoing = serde_json::from_value(invoke("outgoing", json!([]))).unwrap();
        let response = host.dispatch(
            outgoing,
            Some(std::sync::Arc::new(|entry, args| {
                assert_eq!(entry, "closures::consume");
                assert!(args[0]["Some"]["items"][0]["$closure"].is_u64());
                Some(Ok(json!(9)))
            })),
        );
        assert_eq!(response.unwrap(), 9);
        let status = call(host, json!("status")).unwrap();
        let external = status["closures"][0].as_u64().unwrap();
        let path = format!("closures::consume 参数[0].Some.items[0] → {external} →");
        assert!(
            status["blockers"][0].as_str().unwrap().contains(&path),
            "{status}"
        );
        call(host, json!({"release":{"id":external}})).unwrap();
        let make = invoke("make", json!([4]));
        let old = call(host, make.clone()).unwrap();
        let id = old["$closure"].as_u64().unwrap();
        assert_eq!(old, json!({"$closure":id}));
        let apply = invoke("apply", json!([old, 3]));
        assert_eq!(call(host, apply.clone()).unwrap(), 7);
        assert_eq!(call(&mut other, apply.clone()), Err(Error::Stale));
        assert!(matches!(
            call(host, invoke("zero", json!([old]))),
            Err(Error::Failed(_))
        ));
        assert!(matches!(
            call(host, invoke("calc", json!([old, 1]))),
            Err(Error::Failed(_))
        ));
        let adopt = json!({"adopt":change});
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["closures"], json!([id]));
        let blocked = status["blockers"][0].as_str().unwrap();
        assert!(
            blocked.contains("Closure") && blocked.contains("closures::make"),
            "{blocked}"
        );
        for command in [adopt.clone(), json!("export")] {
            assert!(matches!(call(host, command), Err(Error::Blocked(_))));
        }
        for f in [
            forged.clone(),
            json!({"$closure":id,"captured":9}),
            json!({"$closure":"bad"}),
        ] {
            assert!(matches!(
                call(host, invoke("apply", json!([f, 3]))),
                Err(Error::Failed(_))
            ));
        }
        let op = call(host, json!({"begin":{"entry":"closures::batch"}})).unwrap();
        let batch = call(host, json!({"complete":{"id":op,"args":[]}})).unwrap();
        let items = batch["Some"]["items"].as_array().unwrap();
        assert_eq!(call(host, invoke("run", json!([batch]))).unwrap(), 20);
        assert_ne!(items[0], items[1]);
        assert_eq!(
            call(host, json!({"release":{"id":id}})).unwrap(),
            Value::Null
        );
        for (index, f) in items.iter().enumerate() {
            let id = f["$closure"].as_u64().unwrap();
            let path = format!("closures::batch.Some.items[{index}] → {id} →");
            let blocked = call(host, adopt.clone());
            assert!(
                matches!(&blocked, Err(Error::Blocked(paths)) if paths[0].contains(&path)),
                "{blocked:?}"
            );
            call(host, json!({"release":{"id":id}})).unwrap();
            assert_eq!(call(host, invoke("run", json!([batch]))), Err(Error::Stale));
        }
        assert_eq!(call(host, adopt).unwrap()["generation"], 1);
        assert_eq!(call(host, apply), Err(Error::Stale));
        let fresh = call(host, make).unwrap();
        assert_ne!(fresh, old);
        assert_eq!(call(host, invoke("apply", json!([fresh, 3]))).unwrap(), 12);
        call(host, json!({"release":{"id":fresh["$closure"]}})).unwrap();
        assert_eq!(call(host, json!("status")).unwrap()["closures"], json!([]));
    });
}

#[test]
fn a_closure_copied_out_of_a_live_position_pins_the_body_even_after_unbinding_it() {
    let base = Release::compile(&[SourceFile {
        path: "pool.fox".into(),
        text: r#"
module pool : sim
struct Box { items:[escaping fn(i32)->i32] = [] }
var held:Box = default
fn remember(n:i32) {
    let f:escaping fn(i32)->i32 = fn(x:i32){ x+n }
    held.items = [f]
}
fn clear() { held.items = [] }
fn apply(f:escaping fn(i32)->i32)->i32 { f(5) }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"pool::apply","body":"{ f(7) }"}]))
        .unwrap();
    profiles(&base, |host| {
        call(
            host,
            json!({"invoke":{"entry":"pool::remember","args":[6]}}),
        )
        .unwrap();
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["closures"], json!([]));
        let stored = &status["stored_blockers"];
        assert_eq!(stored.as_array().unwrap().len(), 1);
        assert!(stored[0].as_str().unwrap().contains("pool::held.items.0"));
        for _ in 0..3 {
            let roots = call(host, json!("roots")).unwrap();
            assert_eq!(roots["version"], base.version());
            assert_eq!(roots["generation"], 0);
            assert_eq!(roots["resources"], json!({"pool::held":"pool::Box"}));
            assert_eq!(roots["entities"], json!({}));
            assert_eq!(call(host, json!("status")).unwrap(), status);
        }
        let adopt = json!({"adopt":change});
        assert!(
            matches!(call(host, adopt.clone()), Err(Error::Blocked(paths)) if json!(paths) == *stored)
        );
        assert_eq!(call(host, json!("status")).unwrap(), status);
        let handle = call(
            host,
            json!({"track":{"name":"pool::held","path":[{"Field":"items"},{"Index":0}]}}),
        )
        .unwrap();
        let read = json!({"read":{"id":handle}});
        let value = call(host, read.clone()).unwrap();
        let id = value["$closure"].as_u64().unwrap();
        let copy =
            call(host, json!("snapshot")).unwrap()["resources"]["pool::held"]["items"][0].clone();
        let owned = copy["$closure"].as_u64().unwrap();
        assert_ne!(owned, id);
        call(host, json!({"invoke":{"entry":"pool::clear","args":[]}})).unwrap();
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["stored_blockers"], json!([]));
        assert_eq!(status["closures"], json!([id, owned]));
        for (index, code) in [id, owned].iter().enumerate() {
            let path = format!("pool::held.items[0] → {code} →");
            assert!(
                status["blockers"][index].as_str().unwrap().contains(&path),
                "{status}"
            );
        }
        let copied = json!({"invoke":{"entry":"pool::apply","args":[copy]}});
        assert_eq!(call(host, copied.clone()).unwrap(), 11);
        call(host, json!({"release":{"id":owned}})).unwrap();
        assert_eq!(call(host, copied), Err(Error::Stale));
        assert_eq!(call(host, read), Err(Error::Stale));
        let apply = json!({"invoke":{"entry":"pool::apply","args":[value]}});
        assert_eq!(call(host, apply.clone()).unwrap(), 11);
        assert!(matches!(call(host, adopt.clone()), Err(Error::Blocked(_))));
        call(host, json!({"release":{"id":id}})).unwrap();
        assert_eq!(call(host, adopt).unwrap()["generation"], 1);
        assert_eq!(call(host, apply), Err(Error::Stale));
    });
}

#[test]
fn restoring_the_same_version_does_not_revalidate_old_trials_or_migrations() {
    let base = Release::compile(&[SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim\nvar n:i32=0\nfn step()->i32 { n+=1; n }".into(),
        is_mod: false,
    }])
    .unwrap();
    let forward = base.change(&json!([{"add":"module delta : sim\npatch more on counter.step { around() { next(); next() } }"}])).unwrap();
    let candidate = base.derive(&forward).unwrap();
    let back = candidate.change(&json!([{"remove":"delta"}])).unwrap();
    assert_eq!(candidate.derive(&back).unwrap().version(), base.version());
    let trial = |generation| json!({"trial":{"generation":generation,"change":forward}});
    let old = json!({"migrate":{"generation":0,"change":forward,"migration":[]}});
    let step = json!({"invoke":{"entry":"counter::step","args":[]}});
    profiles(&base, |host| {
        let original = call(host, trial(0)).unwrap();
        let promote = json!({"promote":{"id":original}});
        for cycle in 0..3 {
            let generation = 2 * cycle;
            let id = call(host, trial(generation)).unwrap();
            let status = call(host, json!({"trial_status":{"id":id}})).unwrap();
            assert_eq!(status["base_generation"], generation);
            assert_eq!(status["base_version"], base.version());
            assert_eq!(status["candidate_version"], candidate.version());
            let live = call(host, json!({"promote":{"id":id}})).unwrap();
            assert_eq!(live["generation"], generation + 1);
            assert_eq!(call(host, step.clone()).unwrap(), 3 * cycle + 2);
            let reset = call(
                host,
                json!({"migrate":{"generation":generation+1,"change":back,"migration":[]}}),
            )
            .unwrap();
            assert_eq!(reset["generation"], generation + 2);
            assert_eq!(reset["version"], base.version());
            for request in [promote.clone(), trial(0), old.clone()] {
                assert_eq!(call(host, request), Err(Error::Stale));
            }
            assert_eq!(call(host, json!("status")).unwrap(), reset);
            assert_eq!(call(host, step.clone()).unwrap(), 3 * cycle + 3);
            call(host, json!({"release":{"id":id}})).unwrap();
        }
        call(host, json!({"release":{"id":original}})).unwrap();
        assert_eq!(call(host, json!("status")).unwrap()["trials"], json!([]));
    });
}

#[test]
fn compact_enum_tags_must_name_a_variant_before_work_is_accepted() {
    let base = Release::compile(&[SourceFile {
        path: "inventory.fox".into(),
        text: r#"
module inventory : sim
enum Grade { Base, Plus }
struct Batch { items:[Grade] }
var calls:i32=0
fn show(g:Grade)->i32 { calls+=1; match g { Grade.Base => 1, Grade.Plus => 2 } }
fn count(items:Batch)->i32 { calls+=1; calls }
fn total()->i32 { calls }
extern fn receive()->Grade
fn fetch()->Grade { calls+=1; receive() }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"inventory::total","body":"{ calls+1 }"}]))
        .unwrap();
    profiles(&base, |host| {
        let id = call(host,json!({"register":{"entry":"inventory::show","params":["inventory::Grade"],"result":"i32"}})).unwrap();
        for tag in [-1, 2] {
            let invalid = json!({"$tag":tag});
            for request in [
                json!({"invoke":{"entry":"inventory::show","args":[invalid]}}),
                json!({"work":{"entry":"inventory::count","args":[{"items":[{"$tag":1},invalid]}]}}),
                json!({"deliver":{"id":id,"args":[invalid]}}),
            ] {
                let result = call(host, request.clone());
                assert!(
                    matches!(result, Err(Error::Failed(_))),
                    "{request} → {result:?}"
                );
            }
        }
        let response = host.dispatch(
            serde_json::from_value(json!({"invoke":{"entry":"inventory::fetch","args":[]}}))
                .unwrap(),
            Some(std::sync::Arc::new(|_, _| Some(Ok(json!({"$tag":2}))))),
        );
        assert!(matches!(response, Err(Error::Fault(_))), "{response:?}");
        let replay = json!([{"entry":"inventory::receive","args":[],"result":{"Ok":{"$tag":2}}}]);
        let branch = call(
            host,
            json!({"trial":{"change":change,"generation":0,"replay":replay}}),
        )
        .unwrap();
        let job = json!({"trial_work":{"id":branch,"entry":"inventory::fetch","args":[]}});
        assert!(matches!(call(host, job), Err(Error::Unavailable(_))));
        let status = call(host, json!({"trial_status":{"id":branch}})).unwrap();
        assert_eq!(status["remaining"], 1);
        call(host, json!({"release":{"id":branch}})).unwrap();
        let total = json!({"invoke":{"entry":"inventory::total","args":[]}});
        assert_eq!(call(host, total.clone()).unwrap(), 0);
        for tag in [0, 1] {
            assert_eq!(
                call(host, json!({"deliver":{"id":id,"args":[{"$tag":tag}]}})).unwrap(),
                tag + 1
            );
        }
        assert_eq!(call(host, total).unwrap(), 2);
    });
}

#[test]
fn migration_checks_the_whole_key_and_the_converter_entry_before_replacing_data() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "inventory.fox".into(),
        is_mod: false,
        text: r#"
module inventory : sim
struct Grade { value:i32 }
struct Key { grade:Grade }
var prices: Map<Key, i32> = Map()
var total:i32=4
fn seed() { prices[Key{grade:Grade{value:7}}]=100 }
fn read()->i32 { prices.len()*100+total }
"#
        .into(),
    }]))
    .unwrap();
    let change = base
        .change(&json!([{"add":r#"
module units : sim
use inventory.*
extend Grade { fee:i32=3 }
fn convert(n:i32)->i32 { let f=fn(x:i32){x*10}; f(n)+2 }
"#}]))
        .unwrap();
    let candidate = base.derive(&change).unwrap();
    let function = candidate.inspect("units::convert").unwrap();
    let internal = function["anonymous"][0].as_str().unwrap();
    let migrate = |migration: Value| json!({"migrate":{"generation":0,"change":change,"migration":migration}});
    let explicit = |entry: &str| {
        migrate(
            json!([{"initialize":"inventory::prices"},{"convert":["inventory::total","inventory::total",entry]}]),
        )
    };
    profiles(&base, |host| {
        call(
            host,
            json!({"invoke":{"entry":"inventory::seed","args":[]}}),
        )
        .unwrap();
        let read = json!({"invoke":{"entry":"inventory::read","args":[]}});
        for (request, why) in [
            (migrate(json!([])), "键布局"),
            (explicit(internal), "迁移入口"),
        ] {
            let response = call(host, request);
            assert!(
                matches!(&response,Err(Error::Blocked(paths)) if paths[0].contains(why)),
                "{response:?}"
            );
            assert_eq!(call(host, read.clone()).unwrap(), 104);
            assert_eq!(call(host, json!("status")).unwrap()["generation"], 0);
        }
        assert_eq!(
            call(host, explicit("units::convert")).unwrap()["generation"],
            1
        );
        assert_eq!(call(host, read).unwrap(), 42);
    });
}

#[test]
fn dropping_a_field_unbinds_only_that_field_not_other_copies_of_the_closure() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "rules.fox".into(),
        text: r#"
module rules : sim
struct Rule { value:i32, retained:[escaping fn(i32)->i32]=[] }
var rules:[Rule]=[]
fn add() { rules.push(Rule { value:7 }) }
fn detach() { rules[0].retained=[] }
fn apply(f:escaping fn(i32)->i32)->i32 { f(3) }
"#
        .into(),
        is_mod: false,
    }]))
    .unwrap();
    let change = base
        .change(&json!([{"add":r#"
module temp : sim
use rules.*
extend Rule { callbacks:[escaping fn(i32)->i32]=[] }
fn attach(n:i32) {
    let f:escaping fn(i32)->i32 = fn(x:i32){ x+n }
    rules[0].callbacks=[f]
    rules[0].retained=[f]
}
"#}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let back = next.change(&json!([{"remove":"temp"}])).unwrap();
    let remove = json!({"migrate":{"generation":1,"change":back,"migration":[{"discardField":["rules::Rule","callbacks"]}]}});
    profiles(&base, |host| {
        call(host, json!({"invoke":{"entry":"rules::add","args":[]}})).unwrap();
        let forward = json!({"adopt":change});
        call(host, forward.clone()).unwrap();
        call(host, json!({"invoke":{"entry":"temp::attach","args":[2]}})).unwrap();
        let paths = call(host, json!("status")).unwrap()["stored_blockers"].clone();
        assert_eq!(paths.as_array().unwrap().len(), 2);
        let blocked = call(host, remove.clone());
        assert!(
            matches!(&blocked,Err(Error::Blocked(paths)) if paths.len()==1 && paths[0].contains("rules::rules.0.retained.0")),
            "{blocked:?}"
        );
        call(host, json!({"invoke":{"entry":"rules::detach","args":[]}})).unwrap();
        let id = call(host,json!({"track":{"name":"rules::rules","path":[{"Index":0},{"Field":"callbacks"},{"Index":0}]}})).unwrap();
        let read = json!({"read":{"id":id}});
        let copied = call(host, read.clone()).unwrap();
        let closure = copied["$closure"].as_u64().unwrap();
        let blocked = call(host, remove.clone());
        assert!(
            matches!(&blocked,Err(Error::Blocked(paths)) if paths.iter().any(|path| path.contains(&format!("rules::rules[0].callbacks[0] → {closure} →")))),
            "{blocked:?}"
        );
        assert_eq!(
            call(
                host,
                json!({"invoke":{"entry":"rules::apply","args":[copied]}})
            )
            .unwrap(),
            5
        );
        call(host, json!({"release":{"id":closure}})).unwrap();
        assert_eq!(call(host, remove.clone()).unwrap()["generation"], 2);
        assert_eq!(call(host, read.clone()), Err(Error::Stale));
        assert_eq!(
            call(host, json!("snapshot")).unwrap()["resources"]["rules::rules"],
            json!([{"value":7,"retained":[]}])
        );
        call(host, forward).unwrap();
        assert_eq!(call(host, read), Err(Error::Stale));
        call(host, json!({"release":{"id":id}})).unwrap();
    });
}

#[test]
fn moving_a_root_and_initializing_its_old_name_preserves_only_the_moved_identity() {
    let base = Release::compile(&[SourceFile {
        path: "totals.fox".into(),
        text: "module totals : sim\nvar current:i32=4\nfn add(n:i32) { current+=n }".into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(
            &json!([{"add":"module archived : sim\nvar prior:i32=0\nfn add(n:i32) { prior+=n }"}]),
        )
        .unwrap();
    let restore = base
        .derive(&change)
        .unwrap()
        .change(&json!([{"remove":"archived"}]))
        .unwrap();
    let before = "totals::current";
    let after = "archived::prior";
    let movement = json!({"relocate":[before,after]});
    let restart = json!({"initialize":before});
    let apply =
        |steps: Value| json!({"migrate":{"generation":0,"change":change,"migration":steps}});
    let track = json!({"track":{"name":before}});
    profiles(&base, |host| {
        let original = call(host, track.clone()).unwrap();
        let read = json!({"read":{"id":original}});
        call(host, json!({"invoke":{"entry":"totals::add","args":[5]}})).unwrap();
        for invalid in [json!([movement]), json!([movement, restart, movement])] {
            assert!(matches!(call(host, apply(invalid)), Err(Error::Blocked(_))));
            assert_eq!(call(host, read.clone()).unwrap(), 9);
        }
        let moved = call(host, apply(json!([movement, restart]))).unwrap();
        assert_eq!(moved["generation"], 1);
        let fresh = call(host, track.clone()).unwrap();
        call(host, json!({"invoke":{"entry":"archived::add","args":[3]}})).unwrap();
        assert_eq!(call(host, read.clone()).unwrap(), 12);
        assert_eq!(call(host, json!({"read":{"id":fresh}})).unwrap(), 4);
        let state = call(host, json!("snapshot")).unwrap();
        assert_eq!(state["resources"], json!({before:4,after:12}));
        let restore =
            |steps: Value| json!({"migrate":{"generation":1,"change":restore,"migration":steps}});
        let back = json!({"relocate":[after,before]});
        assert!(matches!(
            call(host, restore(json!([back]))),
            Err(Error::Blocked(_))
        ));
        let result = call(host, restore(json!([back,{"discard":before}]))).unwrap();
        assert_eq!(result["generation"], 2);
        assert_eq!(result["version"], base.version());
        assert_eq!(call(host, read).unwrap(), 12);
        assert_eq!(call(host, json!({"read":{"id":fresh}})), Err(Error::Stale));
        for id in [original, fresh] {
            call(host, json!({"release":{"id":id}})).unwrap();
        }
    });
}

#[test]
fn migration_converters_read_ordered_keys_in_the_old_field_and_variant_order() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "pricing.fox".into(),
        is_mod: false,
        text: r#"
module pricing : sim
enum Grade { Plus(i32), Base }
struct Key { grade:Grade, extra:i32 }
var prices:OrderedMap<Key,i32> = OrderedMap()
fn seed() {
    prices[Key { grade:Grade.Plus(1), extra:9 }] = 3
    prices[Key { grade:Grade.Base, extra:1 }] = 7
}
"#
        .into(),
    }]))
    .unwrap();
    let change = base
        .change(&json!([{"add":r#"
module audit : sim
var combined:i32=0
enum Rank { Plus(i32), Base }
enum Reversed { Base, Plus(i32) }
struct Original { grade:Rank, extra:i32 }
struct Fields { extra:i32, grade:Rank }
struct Tags { grade:Reversed, extra:i32 }
fn sum<K>(rows: OrderedMap<K,i32>)->i32 {
    var result = 0
    for (_, n) in rows { result=result*10+n }
    result
}
fn wrong_fields(rows:OrderedMap<Fields,i32>)->i32 { sum(rows) }
fn wrong_tags(rows:OrderedMap<Tags,i32>)->i32 { sum(rows) }
fn collect(rows:OrderedMap<Original,i32>)->i32 { sum(rows) }
"#}]))
        .unwrap();
    let migrate = |entry: &str| {
        json!({"migrate":{
            "generation":0,"change":change,
            "migration":[{"convert":["pricing::prices","audit::combined",entry]},{"initialize":"pricing::prices"}]
        }})
    };
    profiles(&base, |host| {
        for seeded in [false, true] {
            if seeded {
                call(host, json!({"invoke":{"entry":"pricing::seed","args":[]}})).unwrap();
            }
            let snapshot = call(host, json!("snapshot")).unwrap();
            for invalid in ["audit::wrong_fields", "audit::wrong_tags"] {
                let result = call(host, migrate(invalid));
                assert!(
                    matches!(&result,Err(Error::Blocked(paths)) if paths[0].contains("旧布局")),
                    "{invalid} → {result:?}"
                );
                assert_eq!(call(host, json!("snapshot")).unwrap(), snapshot);
                assert_eq!(call(host, json!("status")).unwrap()["generation"], 0);
            }
        }
        call(host, migrate("audit::collect")).unwrap();
        let after = call(host, json!("snapshot")).unwrap();
        assert_eq!(after["resources"]["audit::combined"], 37);
        assert_eq!(after["resources"]["pricing::prices"], json!({}));
    });
}

#[test]
fn a_dropped_extension_does_not_transfer_the_identity_of_its_former_payload() {
    let initial = Release::compile(&[SourceFile {
        path: "ledger.fox".into(),
        text: r#"
module ledger : sim
struct Balance { n:i32 }
var cash:Balance=default
fn add(n:i32){ cash.n+=n }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let extension = r#"
module history : sim
use ledger.*
struct Entry { n:i32 }
extend Balance { past:Entry=Entry{n:7} }
"#;
    let base = initial.edit(&json!([{"add":extension}])).unwrap();
    let change = base
        .change(&json!([
            {"remove":"history"},
            {"add":"module history : sim\nstruct Entry { n:i32 }\nvar now:Entry=Entry{n:99}"}
        ]))
        .unwrap();
    let migration =
        |steps: Value| json!({"migrate":{"change":change, "generation":0, "migration":steps}});
    let restore = base
        .derive(&change)
        .unwrap()
        .change(&json!([{"remove":"history"},{"add":extension}]))
        .unwrap();
    let drop = json!({"discardField":["ledger::Balance","past"]});
    profiles(&base, |host| {
        let alive = call(host, json!({"track":{"name":"ledger::cash"}})).unwrap();
        let dead = call(
            host,
            json!({"track":{"name":"ledger::cash","path":[{"Field":"past"}]}}),
        )
        .unwrap();
        call(host, json!({"invoke":{"entry":"ledger::add","args":[5]}})).unwrap();
        let before = json!({"n":5, "past":{"n":7}});
        assert!(matches!(
            call(host, migration(json!([]))),
            Err(Error::Blocked(paths)) if paths[0].contains("ledger::cash.past")
        ));
        assert_eq!(call(host, json!({"read":{"id":alive}})).unwrap(), before);
        call(host, migration(json!([drop]))).unwrap();
        assert_eq!(
            call(host, json!({"read":{"id":alive}})).unwrap(),
            json!({"n":5})
        );
        assert_eq!(call(host, json!({"read":{"id":dead}})), Err(Error::Stale));
        assert_eq!(
            call(host, json!("snapshot")).unwrap()["resources"]["history::now"],
            json!({"n":99})
        );
        call(
            host,
            json!({"migrate":{"change":restore,"generation":1,
            "migration":[{"discard":"history::now"}]}}),
        )
        .unwrap();
        assert_eq!(call(host, json!({"read":{"id":alive}})).unwrap(), before);
        assert_eq!(call(host, json!({"read":{"id":dead}})), Err(Error::Stale));
        for id in [alive, dead] {
            call(host, json!({"release":{"id":id}})).unwrap();
        }
    });
}

#[test]
fn prepared_changes_follow_live_progress_and_drain_in_separate_host_calls() {
    let base = Release::compile(&[SourceFile {
        path: "ledger.fox".into(),
        text: "module ledger : sim
var total:i32=1
fn add(n:i32)->i32 { total+=n; total }
task late(n:i32) { total+=n; yield; total+=n }
"
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let (change, next) = base.preview(&json!([
        {"revise":"ledger::add","body":"{ total+=n*2; total }"},
        {"add":"module next : sim\nfn scale(n:i32)->i32 { n*10 }\nfn fail(n:i32)->i32 { 1/(n-n) }"}
    ])).unwrap();
    let prepare = |name: &str| {
        json!({"prepare":{"generation":0,"change":change,
        "migration":[{"convert":["ledger::total","ledger::total",format!("next::{name}")]}]}})
    };
    let add = json!({"invoke":{"entry":"ledger::add","args":[1]}});
    let begin = json!({"begin":{"entry":"ledger::add"}});
    let mut other = Host::open(base.clone()).unwrap();
    profiles(&base, |host| {
        let first = call(host, prepare("scale")).unwrap();
        let current = call(host, prepare("scale")).unwrap();
        assert_eq!(
            call(&mut other, json!({"adopt_plan":{"id":current}})),
            Err(Error::Invalid)
        );
        assert_eq!(call(&mut other, json!("status")).unwrap()["generation"],0);
        let info = call(host, json!({"plan":{"id":first}})).unwrap();
        assert_eq!(info["report"]["version"], next.version());
        assert_eq!(info["blockers"], json!([]));
        assert_eq!(
            call(host, json!({"preview":{"id":first}})).unwrap()["resources"]["ledger::total"],
            10
        );
        assert_eq!(call(host, add.clone()).unwrap(), 2);
        assert_eq!(
            call(host, json!({"adopt_plan":{"id":first}})),
            Err(Error::Stale)
        );
        assert_eq!(
            call(host, json!("status")).unwrap()["plans"],
            json!([current])
        );
        let bad = call(host, prepare("fail")).unwrap();
        assert!(matches!(
            call(host, json!({"drain_plan":{"id":bad,"timeout_ms":30000}})),
            Err(Error::Failed(_))
        ));
        assert_eq!(call(host, add.clone()).unwrap(), 3);
        let id = call(host, begin.clone()).unwrap();
        let cancel = call(host, begin.clone()).unwrap();
        let registration = call(
            host,
            json!({"register":{"entry":"ledger::add","params":["i32"],"result":"i32"}}),
        )
        .unwrap();
        let message = json!({"deliver":{"id":registration,"args":[2]}});
        let work = json!({"work":{"entry":"ledger::late","args":[3]}});
        assert_eq!(call(host, work.clone()).unwrap()["status"], "Suspended");
        let second = call(host, prepare("scale")).unwrap();
        let info = call(host, json!({"plan":{"id":second}})).unwrap();
        assert!(info["blockers"].as_array().unwrap().len() >= 3);
        assert!(matches!(
            call(host, json!({"adopt_plan":{"id":current}})),
            Err(Error::Blocked(_))
        ));
        let poll = json!({"drain_plan":{"id":current}});
        assert_eq!(call(host, poll.clone()), Err(Error::Stale));
        let step = json!({"drain_plan":{"id":current,"timeout_ms":30000}});
        let waiting = call(host, step.clone()).unwrap();
        assert_eq!(waiting["draining"], current);
        assert_eq!(waiting["generation"], 0);
        assert!(matches!(call(host, step), Err(Error::Failed(_))));
        for rejected in [
            begin.clone(),
            add.clone(),
            message.clone(),
            work,
            json!({"drain_plan":{"id":second,"timeout_ms":10}}),
            json!({"adopt_plan":{"id":second}}),
            json!({"adopt":change}),
        ] {
            assert!(matches!(call(host, rejected), Err(Error::Blocked(_))));
        }
        call(host, json!({"cancel":{"id":cancel}})).unwrap();
        assert_eq!(call(host, poll.clone()).unwrap()["draining"], current);
        assert_eq!(
            call(host, json!({"complete":{"id":id,"args":[4]}})).unwrap(),
            13
        );
        let adopted = call(host, poll.clone()).unwrap();
        assert!(adopted["draining"].is_null());
        assert_eq!(adopted["plans"], json!([]));
        assert_eq!(adopted["generation"], 1);
        assert_eq!(adopted["version"], next.version());
        assert_eq!(call(host, message).unwrap(), 134);
        assert_eq!(call(&mut other, json!({"adopt_plan":{"id":current}})),Err(Error::Stale));
        assert_eq!(call(host, poll), Err(Error::Stale));
        assert_eq!(
            call(host, json!({"adopt_plan":{"id":second}})),
            Err(Error::Stale)
        );
        assert_eq!(call(host, prepare("scale")), Err(Error::Stale));
    });
}

#[test]
fn competing_publications_check_their_base_before_drain_blockers() {
    let files = faux::library::complete(vec![SourceFile {
        path: "counter.fox".into(),
        text: "module counter : sim
use std.program.*
fn step()->i32 { 2 }
fn revise(change:Text)->i64 { request_adoption(change) }"
            .into(),
        is_mod: false,
    }]);
    let base = Release::compile(&files).unwrap();
    let (forward, next) = base
        .preview(&json!([{"add":"module bonus : sim\nfn extra()->i32 { 7 }"}]))
        .unwrap();
    let back = next.change(&json!([{"remove":"bonus"}])).unwrap();
    let prepare = |generation| json!({"prepare":{"generation":generation,"change":forward}});
    let trial = |generation| json!({"trial":{"generation":generation,"change":forward}});
    let mut other = Host::open(base.clone()).unwrap();
    let foreign = call(&mut other, prepare(0)).unwrap();
    profiles(&base, |host| {
        let old = call(host, trial(0)).unwrap();
        call(host, json!({"adopt":forward})).unwrap();
        let restored = call(host, json!({"adopt":back})).unwrap();
        assert_eq!(restored["version"], base.version());
        assert_eq!(restored["generation"], 2);
        let current = call(host, trial(2)).unwrap();
        let revised = call(host, trial(2)).unwrap();
        let plan = call(host, prepare(2)).unwrap();
        let callback = call(host, json!({"begin":{"entry":"counter::step"}})).unwrap();
        let start = json!({"drain_plan":{"id":plan,"timeout_ms":30000}});
        let waiting = call(host, start).unwrap();
        assert_eq!(waiting["draining"], plan);
        let rollback = serde_json::to_string(&back).unwrap();
        let edit = json!({"trial_work":{"id":revised,"entry":"counter::revise","args":[rollback]}});
        call(host, edit).unwrap();
        let changed = call(host, json!({"trial_status":{"id":revised}})).unwrap();
        assert_eq!(changed["generation"], 1);
        assert_eq!(changed["version"], base.version());
        assert_eq!(
            call(host, json!({"adopt_plan":{"id":foreign}})),
            Err(Error::Invalid)
        );
        for stale in [
            json!({"migrate":{"generation":0,"change":forward,"migration":[]}}),
            json!({"migrate":{"generation":2,"change":back,"migration":[]}}),
            json!({"promote":{"id":old}}),
            json!({"promote":{"id":revised}}),
            json!({"promote":{"id":0}}),
        ] {
            assert_eq!(call(host, stale), Err(Error::Stale));
        }
        assert!(matches!(
            call(host, json!({"adopt":back})),
            Err(Error::Conflict(_))
        ));
        for live in [
            json!({"migrate":{"generation":2,"change":forward,"migration":[]}}),
            json!({"promote":{"id":current}}),
            json!({"adopt":forward}),
        ] {
            assert!(matches!(
                call(host, live),
                Err(Error::Blocked(paths)) if paths[0].contains(&plan.to_string())
            ));
        }
        assert_eq!(call(host, json!("status")).unwrap(), waiting);
        let complete = json!({"complete":{"id":callback,"args":[]}});
        assert_eq!(call(host, complete).unwrap(), 2);
        let published = call(host, json!({"drain_plan":{"id":plan}})).unwrap();
        assert_eq!(published["generation"], 3);
        assert_eq!(published["version"], next.version());
    });
}

#[test]
fn releasing_or_timing_out_a_drain_reopens_admission_and_does_not_cancel_callbacks() {
    use std::time::Duration;
    let base = Release::compile(&[SourceFile {
        path: "calc.fox".into(),
        text: "module calc : sim\nfn step(n:i32)->i32 { n+1 }".into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"calc::step","body":"{ n+4 }"}]))
        .unwrap();
    let prepare = json!({"prepare":{"generation":0,"change":change}});
    let step = json!({"invoke":{"entry":"calc::step","args":[1]}});
    profiles(&base, |host| {
        let callback = call(host, json!({"begin":{"entry":"calc::step"}})).unwrap();
        let id = call(host, prepare.clone()).unwrap();
        let start = |id: &Value, ms: u64| json!({"drain_plan":{"id":id,"timeout_ms":ms}});
        assert!(
            matches!(call(host,start(&id,0)),Err(Error::Blocked(reasons)) if reasons[0].contains("超时"))
        );
        assert_eq!(call(host, step.clone()).unwrap(), 2);
        assert_eq!(call(host, start(&id, 30000)).unwrap()["draining"], id);
        call(host, json!({"release":{"id":id}})).unwrap();
        assert_eq!(call(host, step.clone()).unwrap(), 2);
        let id = call(host, prepare.clone()).unwrap();
        assert_eq!(call(host, start(&id, 100)).unwrap()["draining"], id);
        std::thread::sleep(Duration::from_millis(120));
        let expired = call(host, json!({"drain_plan":{"id":id}})).unwrap_err();
        let Error::Blocked(reasons) = expired else {
            panic!("应报告原计划超时")
        };
        assert!(reasons[0].contains("超时"));
        assert!(reasons.iter().any(|path| path.contains("calc::step") && path.contains("Callback")), "{reasons:?}");
        assert_eq!(call(host, step.clone()).unwrap(), 2);
        assert_eq!(call(host, start(&id, 100)).unwrap()["draining"], id);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(call(host, step.clone()).unwrap(), 2);
        assert_eq!(
            call(host, json!({"drain_plan":{"id":id}})),
            Err(Error::Stale)
        );
        assert_eq!(
            call(host, json!({"complete":{"id":callback,"args":[3]}})).unwrap(),
            4
        );
        let status = call(host, json!({"adopt_plan":{"id":id}})).unwrap();
        assert_eq!(status["generation"], 1);
        assert_eq!(call(host, step.clone()).unwrap(), 5);
    })
}

#[test]
fn faults_in_old_work_reopen_admission_without_losing_the_plan_or_replaying_callbacks() {
    use std::time::{Duration, Instant};
    let base = Release::compile(&[SourceFile {
        path: "service.fox".into(),
        text: r#"module service : sim
var divisor:i32=0
var total:i32=0
fn finish()->i32 { total+=1; total+=12/divisor; total }
fn callback(bytes:[i32],error:Text)->i32 { finish() }
task delayed() { yield; yield; let _=finish() }
fn repair(n:i32)->i32 { divisor=n; total }
"#
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"service::repair","body":"{ divisor=n; total+10 }"}]))
        .unwrap();
    profiles(&base, |host| {
        let plan = call(host, json!({"prepare":{"generation":0,"change":change}})).unwrap();
        let start = json!({"drain_plan":{"id":plan,"timeout_ms":30000}});
        let poll = json!({"drain_plan":{"id":plan}});
        let repair = |n| json!({"invoke":{"entry":"service::repair","args":[n]}});
        for old in ["begin", "submit", "work"] {
            let (resume, consumed) = match old {
                "begin" => {
                    let id = call(host, json!({"begin":{"entry":"service::finish"}})).unwrap();
                    (json!({"complete":{"id":id,"args":[]}}), true)
                }
                "submit" => {
                    let id = call(host, json!({"submit":{"entry":"service::callback","request":"clock"}})).unwrap();
                    (json!({"poll":{"id":id}}), true)
                }
                _ => {
                    call(host, json!({"work":{"entry":"service::delayed","args":[]}})).unwrap();
                    (json!("drain"), false)
                }
            };
            assert_eq!(call(host, start.clone()).unwrap()["draining"], plan);
            assert!(matches!(call(host, repair(2)), Err(Error::Blocked(_))));
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let result = call(host, resume.clone());
                if result == Ok(json!({"ready":false})) {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                    continue;
                }
                assert!(matches!(result, Err(Error::Fault(_))), "{old} {result:?}");
                break;
            }
            let status = call(host, json!("status")).unwrap();
            assert!(status["draining"].is_null(), "{old} {status}");
            assert_eq!(status["generation"], 0);
            assert_eq!(status["plans"], json!([plan]));
            assert_eq!(call(host, poll.clone()), Err(Error::Stale));
            if consumed {
                assert_eq!(call(host, resume), Err(Error::Stale));
            }
            assert_eq!(call(host, repair(0)).unwrap(), 0);
        }
        assert_eq!(call(host, repair(2)).unwrap(), 0);
        assert_eq!(call(host, start).unwrap()["draining"], plan);
        assert_eq!(call(host, poll).unwrap()["generation"], 1);
        assert_eq!(call(host, repair(1)).unwrap(), 17);
    });
}

#[test]
fn trial_records_cannot_duplicate_unique_resources_including_values_and_map_keys() {
    let base = Release::compile(&[SourceFile {
        path: "claims.fox".into(),
        text: r#"module claims : sim
extern unique struct Pass
unique struct Claim { n:i32 }
extern fn issue()->Claim
extern fn permit()->Pass
extern fn redeem(items:own Map<i32,[Claim]>)->i32
extern fn inspect(items:own OrderedMap<Claim,i32>)->i32
extern fn ordinary(items:own [i32])->i32
var count:i32=0
fn read()->i32 { count }
fn consume<T>(p:own T)->i32 { 1 }
fn receive()->i32 { count+=1; with c = issue() { count=c.n }; count }
fn enter()->i32 { count+=1; with p = permit() { count=consume(move p) }; count }
fn batch(items:own Map<i32,[Claim]>)->i32 { redeem(move items) }
fn table(items:own OrderedMap<Claim,i32>)->i32 { inspect(move items) }
fn plain(items:own [i32])->i32 { ordinary(move items) }
"#
        .into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"claims::read","body":"{ count+2 }"}]))
        .unwrap();
    let start = |host: &mut Host, replay: Value| {
        call(
            host,
            json!({"trial":{"generation":0,"change":change,"replay":replay}}),
        )
        .unwrap()
    };
    let job = |id: &Value, name: &str, args: Value| json!({"trial_work":{"id":id,"entry":format!("claims::{name}"),"args":args}});
    profiles(&base, |host| {
        let good = start(
            host,
            json!([
                {"entry":"claims::issue","args":[],"result":{"Err":"offline"}},
                {"entry":"claims::redeem","args":[{"1":[]}],"result":{"Ok":3}},
                {"entry":"claims::ordinary","args":[[7]],"result":{"Ok":9}}
            ]),
        );
        for (name, entry, args, value) in [
            ("receive", "issue", json!([]), json!({"n":7})),
            ("enter", "permit", json!([]), json!({})),
            ("batch", "redeem", json!([{"1":[{"n":7}]}]), json!(7)),
            ("table", "inspect", json!([{"{\"n\":7}":1}]), json!(7)),
        ] {
            let id = start(
                host,
                json!([{"entry":format!("claims::{entry}"),"args":args,"result":{"Ok":value}}]),
            );
            let error = call(host, job(&id, name, args));
            assert!(
                matches!(&error, Err(Error::Unavailable(why)) if why.contains("可复制")),
                "{name} {error:?}"
            );
            assert_eq!(call(host, json!({"trial_drain":{"id":id}})), error);
            assert_eq!(call(host, json!({"promote":{"id":id}})), error);
            assert_eq!(
                call(host, json!({"trial_status":{"id":id}})).unwrap()["remaining"],
                1
            );
            assert_eq!(
                call(host, json!({"trial_snapshot":{"id":id}})).unwrap()["resources"]["claims::count"],
                0
            );
            call(host, json!({"release":{"id":id}})).unwrap();
        }
        // 故障不交付资源。空数组只含类型信息，普通 own 参数也可重放。
        assert_eq!(call(host, json!("status")).unwrap()["generation"], 0);
        assert!(matches!(
            call(host, job(&good, "receive", json!([]))),
            Err(Error::Fault(_))
        ));
        assert_eq!(
            call(host, job(&good, "batch", json!([{"1":[]}]))).unwrap()["value"],
            3
        );
        assert_eq!(
            call(host, job(&good, "plain", json!([[7]]))).unwrap()["value"],
            9
        );
        assert_eq!(
            call(host, json!({"trial_status":{"id":good}})).unwrap()["remaining"],
            0
        );
        assert_eq!(
            call(host, json!({"promote":{"id":good}})).unwrap()["generation"],
            1
        );
        assert_eq!(
            call(host, json!({"invoke":{"entry":"claims::read","args":[]}})).unwrap(),
            2
        );
    });
}

#[test]
fn checking_rebindings_reads_the_version_without_changing_live_plans_or_data() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "missing.fox".into(),
        text: "module calc : sim
use std.program.*
var total:i32=0
fn bump(n:i32)->i32 { n+1 }
fn step(n:i32)->i32 { #old bump(n) }
fn review(edits:Text)->Text { preview_edits(edits, \"calc::step\") }".into(),
        is_mod: false,
    }])).unwrap().edit(&json!([{"patch":"hook::instead","target":"calc::step","key":"old$expr","op":"replace","value":9}])).unwrap();
    let query = |edits: &Value| {
        json!({"check_edits":{
            "version":base.version(), "name":"calc::step", "edits":edits
        }})
    };
    let step = json!({"invoke":{"entry":"calc::step","args":[1]}});
    let update = json!([{"revise":"calc::step","body":"{ #first bump(n) + #second bump(n*3) }"}]);
    let mut index = 0;
    profiles(&base, |host| {
        let before = call(host, json!("status")).unwrap();
        let conflict = call(host, query(&update)).unwrap();
        assert!(conflict["error"].is_string());
        assert!(conflict.get("change").is_none());
        let selector = &conflict["selectors"][0];
        assert_eq!(selector["clause"], "hook::instead");
        assert_eq!(selector["candidates"].as_array().unwrap().len(), 2);
        assert_eq!(call(host, json!("status")).unwrap(), before);
        let review = |host: &mut Host, edits: &Value| {
            let raw = call(
                host,
                json!({"invoke":{"entry":"calc::review","args":[edits.to_string()]}}),
            )
            .unwrap();
            serde_json::from_str::<Value>(raw.as_str().unwrap()).unwrap()
        };
        assert_eq!(review(host, &update), conflict);
        let mut edited = update.clone();
        let choice = &selector["candidates"][index];
        edited[0]["targets"] = choice["targets"].clone();
        let checked = call(host, query(&edited)).unwrap();
        assert_eq!(review(host, &edited), checked);
        let next = base.edit(&edited).unwrap();
        assert_eq!(checked["candidate"], next.inspect("calc::step").unwrap());
        assert_eq!(checked["impact"], base.impact(&next));
        assert_eq!(checked["change"]["base"], base.version());
        assert_eq!(call(host, step.clone()).unwrap(), 9);
        let plan = call(
            host,
            json!({"prepare":{"generation":0,"change":checked["change"]}}),
        )
        .unwrap();
        call(host, json!({"preview":{"id":plan}})).unwrap();
        assert_eq!(call(host, query(&update)).unwrap(), conflict);
        assert_eq!(call(host, query(&edited)).unwrap(), checked);
        assert_eq!(
            call(host, json!({"adopt_plan":{"id":plan}})).unwrap()["generation"],
            1
        );
        assert_eq!(call(host, query(&edited)), Err(Error::Stale));
        assert_eq!(call(host, step.clone()).unwrap(), [13, 11][index]);
        index = 1 - index;
    });
}

#[test]
fn draining_an_accepted_callback_settles_its_subtree_before_competing_with_the_host() {
    let base = Release::compile(&faux::library::complete(vec![SourceFile {
        path: "callbacks.fox".into(),
        text: r#"module callbacks : sim
use std.program.*
use std.tasks.*
var n:i32=0
var ticket:i64=0
fn score()->i32 { 2 }
extern fn publish(f:escaping fn(i32)->i32)
task adjust() {
    n+=score()
    print("first")
    yield
    n+=score()
    print("last")
}
fn complete(change:Text)->Child {
    let prior=score()
    publish(fn(x:i32) { x+prior })
    ticket=request_adoption(change)
    start_child("callbacks::adjust","[]")
}
fn receipt()->Text { read_property(adoption_result(ticket), "/status") }
fn result(id:i64)->ChildResult { poll_child(id) }"#
            .into(),
        is_mod: false,
    }]))
    .unwrap();
    let revise = |n| {
        base.preview(&json!([{"revise":"callbacks::score","body":format!("{{ {n} }}")}]))
            .unwrap()
    };
    let (local, inner) = revise(4);
    let (competing, outer) = revise(7);
    let request = serde_json::to_string(&local).unwrap();
    let invoke = |name: &str, args: Value| json!({"invoke":{"entry":format!("callbacks::{name}"),"args":args}});
    for keep in [false, true] {
        profiles(&base, |host| {
            let callback = call(host, json!({"begin":{"entry":"callbacks::complete"}})).unwrap();
            let plan = call(host, json!({"prepare":{"generation":0,"change":competing}})).unwrap();
            let start = json!({"drain_plan":{"id":plan,"timeout_ms":30000}});
            assert_eq!(call(host, start).unwrap()["draining"], plan);
            let complete = json!({"complete":{"id":callback,"args":[request]}});
            assert_eq!(call(host, complete.clone()).unwrap(), json!({"Ok":1}));
            assert_eq!(call(host, complete), Err(Error::Stale));
            let out = call(host, json!("requests")).unwrap();
            let id = out[0]["args"][0]["$closure"].as_u64().unwrap();
            assert_eq!(
                out,
                json!([{"call":"callbacks::publish","args":[{"$closure":id}]}])
            );
            let release = json!({"release":{"id":id}});
            let poll = json!({"drain_plan":{"id":plan}});
            let first = call(host, poll.clone()).unwrap();
            assert_eq!(first["generation"], 0);
            assert_eq!(first["closures"], json!([id]));
            assert_eq!(call(host, json!("output")).unwrap(), json!(["first"]));
            let (target, score, receipt) = if keep {
                let second = call(host, poll.clone()).unwrap();
                assert_eq!(second["draining"], plan);
                assert_eq!(second["closures"], json!([id]));
                assert_eq!(second["blockers"].as_array().unwrap().len(), 1);
                call(host, release).unwrap();
                assert_eq!(call(host, poll.clone()).unwrap()["generation"], 1);
                (&outer, 7, "Blocked")
            } else {
                call(host, release).unwrap();
                assert_eq!(call(host, poll.clone()), Err(Error::Stale));
                (&inner, 4, "Adopted")
            };
            assert_eq!(call(host, poll), Err(Error::Stale));
            let status = call(host, json!("status")).unwrap();
            assert_eq!(status["version"], target.version());
            assert_eq!(status["generation"], 1);
            assert_eq!(status["draining"], Value::Null);
            for key in ["operations", "plans", "closures", "blockers"] {
                assert_eq!(status[key], json!([]), "{key}");
            }
            assert_eq!(
                call(host, json!("snapshot")).unwrap()["resources"]["callbacks::n"],
                4
            );
            assert_eq!(call(host, invoke("receipt", json!([]))).unwrap(), receipt);
            assert_eq!(call(host, invoke("score", json!([]))).unwrap(), score);
            let result = invoke("result", json!([1]));
            assert_eq!(call(host, result.clone()).unwrap(), json!({"Done":"{}"}));
            assert_eq!(call(host, result).unwrap(), json!({"Unknown":1}));
            assert_eq!(call(host, json!("output")).unwrap(), json!(["last"]));
            assert_eq!(call(host, json!("output")).unwrap(), json!([]));
            assert_eq!(call(host, json!("requests")).unwrap(), json!([]));
        });
    }
}

#[test]
fn debug_references_resolve_only_the_captured_plan_across_rollback_and_republication() {
    let base = Release::compile(&[SourceFile {
        path: "inspect.fox".into(),
        text: "module ledger : sim\nfn total()->i32 { 2 }".into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"add":"module fees : sim\nfn quote()->i32 { ledger.total()+5 }"}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let undo = next.change(&json!([{"remove":"fees"}])).unwrap();
    let mut other = Host::open(base.clone()).unwrap();
    profiles(&base, |host| {
        let pin = json!({"pin":{"generation":1,"origin":"billing breakpoint"}});
        assert_eq!(call(host, pin.clone()), Err(Error::Stale));
        call(host, json!({"adopt":change})).unwrap();
        let report = call(host, json!("report")).unwrap();
        let frames = call(host, json!({"frames":{"region":"fees::quote"}})).unwrap();
        let definition = call(host, json!({"inspect":{"name":"fees::quote"}})).unwrap();
        let id = call(host, pin.clone()).unwrap();
        let query = json!({"pin_inspect":{"id":id, "name":"fees::quote"}});
        let trace = json!({"pin_frames":{"id":id, "region":"fees::quote"}});
        let plan = json!({"pin_report":{"id":id}});
        let release = json!({"release":{"id":id}});
        assert_eq!(call(&mut other, query.clone()), Err(Error::Stale));
        assert_eq!(call(&mut other, release.clone()), Err(Error::Stale));
        let status = call(host, json!({"adopt":undo})).unwrap();
        assert_eq!(status["generation"], 2);
        assert_eq!(status["pins"], json!([{"id":id,"generation":1,"origin":"billing breakpoint","version":next.version()}]));
        assert_eq!(status["blockers"], json!([]));
        assert!(call(host, json!({"inspect":{"name":"fees::quote"}})).is_err());
        assert_eq!(call(host, query.clone()).unwrap(), definition);
        assert_eq!(call(host, trace.clone()).unwrap(), frames);
        assert_eq!(call(host, plan.clone()).unwrap(), report);
        call(host, json!({"adopt":change})).unwrap();
        assert_eq!(call(host, pin), Err(Error::Stale));
        assert_eq!(call(host, trace.clone()).unwrap(), frames);
        if report["profile"] == "Jit" {
            let new = call(host, json!("report")).unwrap();
            assert_eq!(new["compiled"], json!([]));
            assert_eq!(new["reused_jit"], report["compiled"]);
        }
        call(host, release.clone()).unwrap();
        for request in [query, trace, plan, release] {
            assert_eq!(call(host, request), Err(Error::Stale));
        }
        assert_eq!(call(host, json!("status")).unwrap()["pins"], json!([]));
        assert_eq!(call(host, json!({"invoke":{"entry":"fees::quote","args":[]}})).unwrap(), 7);
    });
}

#[test]
fn independent_host_resources_hold_the_publishing_boundary_until_each_is_released() {
    let base = Release::compile(&[SourceFile {
        path: "writer.fox".into(),
        text: "module writer : sim\nvar bytes:i32=0\nfn record()->i32 { bytes+=1; bytes }".into(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"revise":"writer::record","body":"{ bytes+=10; bytes }"}]))
        .unwrap();
    let mut another = Host::open(base.clone()).unwrap();
    profiles(&base, |host| {
        let hold = json!({"hold_resource":{"generation":0,"origin":"archive writer"}});
        let plan = call(host, json!({"prepare":{"generation":0,"change":change}})).unwrap();
        let first = call(host, hold.clone()).unwrap();
        let second = call(host, hold.clone()).unwrap();
        assert_ne!(first, second);
        let release = json!({"release":{"id":first}});
        assert_eq!(call(&mut another, release.clone()), Err(Error::Stale));
        let record = json!({"invoke":{"entry":"writer::record","args":[]}});
        assert_eq!(call(host, record.clone()).unwrap(), 1);
        assert!(matches!(call(host, json!({"adopt_plan":{"id":plan}})), Err(Error::Blocked(paths))
            if paths == ["Resource → archive writer", "Resource → archive writer"]));
        call(host, release.clone()).unwrap();
        assert_eq!(call(host, release), Err(Error::Stale));
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["external_resources"], json!([{"id":second,"origin":"archive writer","generation":0}]));
        assert!(matches!(call(host, json!("export")), Err(Error::Blocked(_))));
        if call(host, json!("report")).unwrap()["profile"] != "Reference" {
            assert!(matches!(call(host, json!("checkpoint")), Err(Error::Blocked(_))));
        }
        let drain = json!({"drain_plan":{"id":plan,"timeout_ms":30000}});
        assert_eq!(call(host, drain).unwrap()["draining"], plan);
        assert!(matches!(call(host, record.clone()), Err(Error::Blocked(_))));
        call(host, json!({"release":{"id":second}})).unwrap();
        let adopted = call(host, json!({"drain_plan":{"id":plan}})).unwrap();
        assert_eq!(adopted["generation"], 1);
        assert_eq!(adopted["external_resources"], json!([]));
        assert_eq!(call(host, hold), Err(Error::Stale));
        assert_eq!(call(host, record).unwrap(), 11);
    });
}

#[test]
fn committed_saves_are_bound_to_the_original_version_and_claimed_once() {
    let base = Release::compile(&[SourceFile {
        path: "storage.fox".into(),
        text: include_str!("storage.fox").to_owned(),
        is_mod: false,
    }])
    .unwrap();
    let change = base
        .change(&json!([{"add":r#"module producer : sim
        use std.shell.*
        fn extra()->i32 { archive("daily",1) }"#}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let save =
        |slot: &str, n: i32| json!({"invoke":{"entry":"std.shell::archive","args":[slot,n]}});
    profiles(&base, |host| {
        let native = call(host, json!("report")).unwrap()["profile"] != "Reference";
        assert_eq!(call(host, save("daily", 1)).unwrap(), 11);
        assert!(matches!(call(host, save("daily", 0)), Err(Error::Fault(_))));
        assert_eq!(call(host, save("weekly", 1)).unwrap(), 22);
        let branch = call(
            host,
            json!({"trial":{"generation":0,"change":change,"replay":[]}}),
        )
        .unwrap();
        let test = json!({"trial_work":{"id":branch,"entry":"producer::extra","args":[]}});
        assert!(
            matches!(call(host,test),Err(Error::Unavailable(reason)) if reason.contains("write_save"))
        );
        assert!(matches!(
            call(host, json!({"promote":{"id":branch}})),
            Err(Error::Unavailable(_))
        ));
        call(host, json!({"release":{"id":branch}})).unwrap();
        call(host, json!({"adopt":change})).unwrap();
        assert_eq!(
            call(
                host,
                json!({"invoke":{"entry":"producer::extra","args":[]}})
            )
            .unwrap(),
            33
        );
        assert_eq!(call(host, json!("output")).unwrap(), json!([]));
        assert_eq!(call(host, json!("requests")).unwrap(), json!([]));
        if native {
            assert!(
                matches!(call(host,json!("checkpoint")), Err(Error::Blocked(paths))
                if paths.iter().any(|s|s.contains("存档请求")))
            );
        }
        let saves = call(host, json!("saves")).unwrap();
        assert_eq!(saves.as_array().unwrap().len(), 3);
        assert_eq!(call(host, json!("saves")).unwrap(), json!([]));
        for (i, n) in [(0, 1), (2, 23)] {
            let item = &saves[i];
            assert_eq!(item["commit"], i + 1);
            assert_eq!(item["index"], 0);
            assert_eq!(
                item["version"],
                if i == 0 {
                    base.version()
                } else {
                    next.version()
                }
            );
            assert_eq!(item["generation"], if i == 0 { 0 } else { 1 });
            assert!(item["error"].is_null());
            let snapshot = item["snapshot"].as_str().unwrap();
            assert!(!snapshot.contains("scratch") && !snapshot.contains("$literal:"));
            if native {
                assert_eq!(item["format"], "fauxsave-v1");
                #[cfg(feature = "native")]
                {
                    use faux_vm::save;
                    let state: save::SaveData = serde_json::from_str(snapshot).unwrap();
                    let dir = std::env::temp_dir()
                        .join(format!("faux-test-saves-{}", std::process::id()));
                    let path =
                        save::write_slot_to_dir(&dir, item["slot"].as_str().unwrap(), &state)
                            .unwrap();
                    let stored = save::read_save_file(&path).unwrap();
                    assert_eq!(state, stored);
                    let value = &stored
                        .resources
                        .iter()
                        .find(|r| r.name == "std.shell.sequence")
                        .unwrap()
                        .value;
                    assert_eq!(json!(value), json!({"Int":n.to_string()}));
                    std::fs::remove_dir_all(dir).unwrap();
                }
            } else {
                assert_eq!(item["format"], "reference-values");
                let value: Value = serde_json::from_str(snapshot).unwrap();
                assert_eq!(value["world"]["resources"]["std.shell::sequence"], n);
            }
        }
        assert_eq!(saves[1]["issued"], "daily");
        assert_eq!(saves[1]["slot"], "weekly");
        assert!(saves[1]["error"].is_string() && saves[1]["snapshot"].is_null());
        if native {
            assert!(call(host, json!("checkpoint")).is_ok());
        }
        call(
            host,
            json!({"work":{"entry":"std.shell::suspended","args":[]}}),
        )
        .unwrap();
        assert_eq!(call(host, save("daily", 1)).unwrap(), 44);
        call(host, json!("drain")).unwrap();
        let rejected = call(host, json!("saves")).unwrap();
        let items = rejected.as_array().unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            assert!(item["snapshot"].is_null());
            assert!(item["error"].as_str().unwrap().contains("任务"));
        }
        assert_eq!(call(host, save("daily", 1)).unwrap(), 66);
        assert!(call(host, json!("saves")).unwrap()[0]["snapshot"].is_string());
    });
}

#[test]
fn project_commands_keep_the_source_of_requests_plans_pins_and_trials() {
    let first = Release::compile_project(&[SourceFile {
        path: "ledger.fox".into(),
        is_mod: false,
        text: "module ledger : sim
extern fn post(n:i32)
fn send() { post(2) }
fn step(n:i32)->i32 { n*2 }
"
        .into(),
    }])
    .unwrap();
    let mut files = first.project_files().unwrap();
    files[0].text.push_str("// 只改注释\n");
    let note = first
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(first.version(), note.version());
    let rev = |release: &Release| json!(release.project_revision().unwrap());
    assert_ne!(rev(&first), rev(&note));
    let edits = json!([{"revise":"ledger::step","body":"{ n*3 }"}]);
    let third = note.edit(&edits).unwrap();
    let review = |base: &Release| json!({"check_edits":{"version":base.version(),"projectRevision":rev(base),"edits":edits}});
    let prepare = |base: &Release, generation: u64, next: &Release| {
        json!({"prepare_project":{
            "version":base.version(), "projectRevision":rev(base),
            "generation":generation,"current":next.encode().unwrap()
        }})
    };
    profiles(&first, |host| {
        let initial = call(host, review(&first)).unwrap();
        let pin = call(host, json!({"pin":{"generation":0,"origin":"source"}})).unwrap();
        let send = json!({"invoke":{"entry":"ledger::send","args":[]}});
        call(host, send.clone()).unwrap();
        assert_eq!(call(host, prepare(&first, 1, &note)), Err(Error::Stale));
        assert_eq!(call(host, prepare(&note, 0, &third)), Err(Error::Stale));
        assert!(matches!(
            call(host, prepare(&first, 0, &third)),
            Err(Error::Conflict(_))
        ));
        let mut wrong = prepare(&first, 0, &note);
        wrong["prepare_project"]["version"] = json!(third.version());
        assert_eq!(call(host, wrong), Err(Error::Stale));
        let plan = call(host, prepare(&first, 0, &note)).unwrap();
        let branch = json!({"trial_plan":{"id":plan}});
        let mut other = Host::open(first.clone()).unwrap();
        assert_eq!(call(&mut other, branch.clone()), Err(Error::Invalid));
        let id = call(host, branch.clone()).unwrap();
        assert_eq!(
            call(host, json!({"trial_status":{"id":id}})).unwrap()["projectRevision"],
            rev(&note)
        );
        call(host, json!({"release":{"id":id}})).unwrap();
        assert_eq!(
            call(host, json!({"plan":{"id":plan}})).unwrap()["report"]["projectRevision"],
            rev(&note)
        );
        assert_eq!(
            call(host, json!("project")).unwrap(),
            first.project_info().unwrap()
        );
        let status = call(host, json!({"adopt_plan":{"id":plan}})).unwrap();
        assert_eq!(status["generation"], 1);
        assert_eq!(status["projectRevision"], rev(&note));
        assert_eq!(status["pins"][0]["id"], pin);
        assert_eq!(status["pins"][0]["projectRevision"], rev(&first));
        assert_eq!(call(host, branch), Err(Error::Stale));
        assert_eq!(call(host, review(&first)), Err(Error::Stale));
        for kind in ["prepare", "trial", "migrate"] {
            let mut request = json!({"generation":1,"change":initial["change"]});
            if kind == "migrate" {
                request["migration"] = json!([]);
            }
            assert_eq!(call(host, json!({(kind):request})), Err(Error::Stale));
        }
        call(host, send).unwrap();
        let requests = call(host, json!("typed_requests")).unwrap();
        assert_eq!(requests[0]["projectRevision"], rev(&first));
        assert_eq!(requests[1]["projectRevision"], rev(&note));

        let checked = call(host, review(&note)).unwrap();
        assert_eq!(checked["change"]["projectRevision"], rev(&note));
        let trial = call(
            host,
            json!({"trial":{"generation":1,"change":checked["change"]}}),
        )
        .unwrap();
        let status = call(host, json!({"trial_status":{"id":trial}})).unwrap();
        assert_eq!(status["baseProjectRevision"], rev(&note));
        assert_eq!(status["candidateProjectRevision"], rev(&third));
        assert_eq!(status["projectRevision"], rev(&third));
        let status = call(host, json!({"promote":{"id":trial}})).unwrap();
        assert_eq!(status["generation"], 2);
        assert_eq!(status["projectRevision"], rev(&third));
        assert_eq!(
            call(host, json!({"invoke":{"entry":"ledger::step","args":[7]}})).unwrap(),
            21
        );
        let archive = call(host, json!("export")).unwrap();
        let reopened = Release::decode(&archive.to_string()).unwrap();
        assert_eq!(
            reopened.project_files().unwrap(),
            third.project_files().unwrap()
        );
        assert_eq!(rev(&reopened), rev(&third));
    });

    let plain = first.without_project();
    profiles(&plain, |host| {
        let attach = |next: &Release, generation: u64| {
            json!({"prepare_project":{
                "version":plain.version(),"generation":generation,"current":next.encode().unwrap()
            }})
        };
        assert!(matches!(call(host, attach(&plain, 0)), Err(Error::Conflict(_))));
        let id = call(host, attach(&note, 0)).unwrap();
        assert!(matches!(call(host, json!("project")), Err(Error::Unavailable(_))));
        let status = call(host, json!({"adopt_plan":{"id":id}})).unwrap();
        assert_eq!(status["generation"], 1);
        assert_eq!(status["projectRevision"], rev(&note));
        assert_eq!(call(host, attach(&third, 1)), Err(Error::Stale));
    });
}

#[test]
fn choosing_a_release_pins_both_publications_and_rechecks_online_data() {
    let first = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        is_mod: false,
        text: "module counter : sim
var total:i32=0
fn step()->i32 { total+=2; total }
fn fail(n:i32)->i32 { 1/(n-2) }"
            .into(),
    }])
    .unwrap();
    let mut files = first.project_files().unwrap();
    files[0].text.push_str("\n// 修改说明\n");
    let note = first
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    let latest = note
        .edit(&json!([{"revise":"counter::step","body":"{ total+=4; total }"}]))
        .unwrap();
    assert_eq!(first.version(), note.version());
    assert_ne!(first.project_revision(), note.project_revision());
    let select = |base: &Release, generation: u64, target: &Release| {
        json!({"prepare_release":{
            "generation":generation,"version":base.version(),"projectRevision":base.project_revision(),
            "targetVersion":target.version(),"targetProjectRevision":target.project_revision(),
            "current":target.encode().unwrap()
        }})
    };
    let state = |host: &mut Host, expected: &Release, generation: u64| {
        let status = call(host, json!("status")).unwrap();
        assert_eq!(status["generation"], generation);
        assert_eq!(status["version"], expected.version());
        assert_eq!(
            status["projectRevision"],
            json!(expected.project_revision())
        );
        let archive = call(host, json!("export")).unwrap();
        assert_eq!(
            archive,
            serde_json::from_str::<Value>(&expected.encode().unwrap()).unwrap()
        );
    };
    let adopt = |id: &Value| json!({"adopt_plan":{"id":id}});
    let step = json!({"invoke":{"entry":"counter::step","args":[]}});
    profiles(&first, |host| {
        let jump = select(&first, 0, &latest);
        for (key, wrong) in [
            ("version", json!(latest.version())),
            ("projectRevision", json!(note.project_revision())),
            ("generation", json!(1)),
            ("targetVersion", json!(first.version())),
            ("targetProjectRevision", json!(note.project_revision())),
            ("targetProjectRevision", Value::Null),
        ] {
            let mut request = jump.clone();
            request["prepare_release"][key] = wrong;
            assert_eq!(call(host, request), Err(Error::Stale), "{key}");
        }
        let mut wrong = select(&first, 0, &note);
        wrong["prepare_release"]["current"] = json!(first.encode().unwrap());
        assert_eq!(call(host, wrong), Err(Error::Stale));
        assert_eq!(call(host, json!("status")).unwrap()["plans"], json!([]));

        assert_eq!(call(host, step.clone()).unwrap(), 2);
        let mut broken = jump.clone();
        broken["prepare_release"]["migration"] =
            json!([{"convert":["counter::total","counter::total","counter::fail"]}]);
        let bad = call(host, broken).unwrap();
        assert!(matches!(call(host, adopt(&bad)), Err(Error::Failed(_))));
        state(host, &first, 0);

        let plan = call(host, jump.clone()).unwrap();
        let replayed = call(host, jump.clone()).unwrap();
        call(host, json!({"preview":{"id":replayed}})).unwrap();
        assert_eq!(call(host, step.clone()).unwrap(), 4);
        assert_eq!(call(host, adopt(&replayed)), Err(Error::Stale));
        call(host, adopt(&plan)).unwrap();
        state(host, &latest, 1);
        assert_eq!(call(host, step.clone()).unwrap(), 8);
        let back = call(host, select(&latest, 1, &first)).unwrap();
        call(host, adopt(&back)).unwrap();
        state(host, &first, 2);
        assert_eq!(call(host, step.clone()).unwrap(), 10);
        assert_eq!(call(host, jump), Err(Error::Stale));
        assert_eq!(call(host, adopt(&plan)), Err(Error::Stale));

        let plain = first.without_project();
        let mut detach = select(&first, 2, &plain);
        detach["prepare_release"]
            .as_object_mut()
            .unwrap()
            .remove("targetProjectRevision");
        let id = call(host, detach).unwrap();
        call(host, adopt(&id)).unwrap();
        state(host, &plain, 3);
        let id = call(host, select(&plain, 3, &latest)).unwrap();
        call(host, adopt(&id)).unwrap();
        state(host, &latest, 4);
        assert_eq!(call(host, step.clone()).unwrap(), 14);
    });
}
