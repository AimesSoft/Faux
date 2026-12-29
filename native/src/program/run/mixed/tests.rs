use super::*;
use faux_exec::{abi::EntryKey, reference::FrameMeter};
use faux_vm::MixedOutcome;

// 用已链接的普通 i32 任务独立检验桥接失败，避免依赖前端接受不合类型的程序。
#[test]
fn rejected_queue_arguments_rollback_without_losing_the_next_launch() {
    let code = faux_vm::compile_text(r#"
{"session":"bridge","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"count":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",4]
main:1 ! Start ["worker",{"n":"n"}]
main:3 - Return "n"
region worker {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{},"owner":null,"lower":null}
worker:0 - Return "n"
"#).unwrap();
    let binding = EntryKey {
        region: "main".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let plan = SessionPlan {
        session: "bridge".into(),
        entries: vec![(binding, Binding::Signed("main".into()))],
    };
    let worker = Rc::new(OnceCell::new());
    let input = Rc::new(Cell::new(None));
    let mut session = code
        .mixed_session_with_backend(&plan, |_| {
            let worker = worker.clone();
            let input = input.clone();
            Some(Rc::new(move |ctx, _| {
                let place = rt::Place {
                    root: rt::Root::Resource(ctx.symbol("count")),
                    path: vec![],
                };
                ctx.world().store_place_word(&place, 7).unwrap();
                let value = input.get().map_or(json!("bad"), |n: i32| json!(n));
                let status = enqueue(
                    ctx,
                    worker.get().unwrap(),
                    vec![MixedArgument::Value(value)],
                    None,
                );
                if status == crate::program::HOST_ERROR {
                    return Err(ctx.failure(Fault::HostError, "main:1".parse().unwrap()));
                }
                assert_eq!(status, 0);
                Ok(MixedNativeOutcome::Returned(json!(4)))
            }))
        })
        .unwrap();
    assert!(worker.set(session.link("worker").unwrap()).is_ok());
    let main = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let failure = frame.enter_root(&main).unwrap().err().unwrap();
    assert_eq!(failure.kind, Fault::HostError);
    assert_eq!(failure.site, "main:1".parse().unwrap());
    assert!(frame.take_launches().is_empty());
    assert!(frame.commit().is_err());
    assert_eq!(session.snapshot().resources["count"], 0);

    input.set(Some(4));
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    frame.enter_root(&main).unwrap().unwrap();
    let mut launches = frame.take_launches();
    assert_eq!(launches.len(), 1);
    frame.publish_segment();
    let result = frame.start_task(&launches.pop().unwrap()).unwrap().unwrap();
    assert!(matches!(result, MixedOutcome::Returned(v) if v == 4));
    frame.commit().unwrap();
    assert_eq!(session.snapshot().resources["count"], 7);
}
