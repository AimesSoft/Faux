//! 在同一线程中由外调及原生入口进入另一个会话。
#![cfg(feature = "count")]

use faux_exec::{
    abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan},
    reference::FrameMeter,
};
use faux_vm::{MixedNativeOutcome, MixedOutcome, MixedSession, compile_text, count};
use serde_json::json;
use std::{rc::Rc, sync::Arc};

const PROGRAM: &str = r#"{"session":"app","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"budget":10,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
main:0 ! ExternCall ["n","host::call",[],true]
main:3 - Return "n"
region inner {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
inner:0 - Int ["n",9]
inner:1 - Return "n""#;

fn invoke(session: &mut MixedSession<'_>, name: &str) {
    let entry = session.link(name).unwrap();
    let mut meter = FrameMeter {
        budget: 10,
        fuel: 10,
    };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(matches!(
        frame.enter_root(&entry).unwrap().unwrap(),
        MixedOutcome::Returned(n) if n == 9
    ));
    frame.commit().unwrap();
}

fn nested() {
    let code = compile_text(PROGRAM).unwrap();
    invoke(&mut code.mixed_session(), "inner");
}

#[test]
fn host_reentry_keeps_the_callers_last_op_and_counts_the_child_separately() {
    let code = compile_text(PROGRAM).unwrap();
    let mut session = code.mixed_session();
    session.set_extern_handler(Some(Arc::new(|_, _| {
        nested();
        Some(Ok(faux_runtime::Value::Word(9)))
    })));
    // 先让外层驱动器的累计指令数大于内层的初值。
    invoke(&mut session, "inner");
    count::start();
    invoke(&mut session, "main");
    let stats = count::take();
    assert_eq!(stats.ops, 4, "{stats:?}");
    assert_eq!(stats.regions["inner"], 2);
    assert_eq!(stats.regions["main"], 2);
}

#[test]
fn native_reentry_does_not_credit_the_outer_driver_to_an_unrelated_vm() {
    let code = compile_text(PROGRAM).unwrap();
    let key = EntryKey {
        region: "main".into(),
        instance: vec![],
        domain: Domain::Sim,
        kind: EntryKind::Call,
        meter: Meter::Base,
    };
    let plan = SessionPlan {
        session: "app".into(),
        entries: vec![(key, Binding::Signed("native".into()))],
    };
    let mut session = code
        .mixed_session_with_backend(&plan, |_| {
            Some(Rc::new(|_, _| {
                nested();
                Ok(MixedNativeOutcome::Returned(json!(9)))
            }))
        })
        .unwrap();
    invoke(&mut session, "inner");
    count::start();
    invoke(&mut session, "main");
    let stats = count::take();
    assert_eq!(stats.ops, 2, "{stats:?}");
    assert_eq!(stats.regions["inner"], 2);
    assert_eq!(stats.native_calls, 1);
    assert_eq!((stats.native_to_vm, stats.vm_to_native), (0, 0));
}
