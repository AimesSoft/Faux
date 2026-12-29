//! 相同并发度的工作反复完成、取消或回滚后，空闲容器和参数值都不应按次数累积。
use super::*;
use faux_exec::abi::EntryKey;
use std::cell::OnceCell;

fn example() -> Code {
    compile_text(r#"
{"session":"pool","entry":"root","layouts":{"i32":"I32","bool":"Bool","Text":"Text"},"resources":{},"components":{},"installed":[],"budget":128,"fuel":64}
region root {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
root:0 - Int ["n",12]
root:1 - Return "n"
region outer {"signature":{"params":[["text",{"Value":"Text"}]],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
outer:0 ! Call ["n","pause",{"text":"text"}]
outer:3 - Return "n"
region pause {"signature":{"params":[["text",{"Value":"Text"}]],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
pause:0 - Yield
pause:1 - Int ["n",12]
pause:2 - Return "n"
region leaf {"signature":{"params":[["text",{"Value":"Text"}]],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
leaf:0 - Int ["n",12]
leaf:1 - Return "n"
"#).unwrap()
}

fn plan(region: &str) -> SessionPlan {
    let key = EntryKey { region: region.into(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind: EntryKind::Call };
    SessionPlan { session: "pool".into(), entries: vec![(key, Binding::Signed("native".into()))] }
}

fn args() -> Vec<MixedArgument> { vec![MixedArgument::Value(json!("temporary"))] }

fn assert_idle(session: &MixedSession<'_>, max_frames: usize) {
    let driver = &session.driver;
    assert!(driver.task_frames.len() <= max_frames);
    for frame in &driver.task_frames {
        assert!(frame.window.as_ref().is_none_or(|w| w.is_empty()));
        assert!(frame.regs.banks().side.is_empty());
    }
    assert!(driver.call_slots.is_empty());
    assert!(driver.task_stacks.len() <= 1);
    assert!(driver.launch_windows.len() <= 1);
}

#[test]
fn suspending_then_discarding_releases_nested_frames_and_their_arguments() {
    let code = example();
    let mut session = code.mixed_session();
    let outer = session.link("outer").unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    for i in 0..100 {
        let mut frame = session.begin(i, vec![], &mut meter).unwrap();
        let MixedOutcome::Suspended(task) = frame.enter(&outer, args(), None).unwrap().unwrap() else { panic!() };
        frame.set_save_context(vec![], 1);
        frame.commit().unwrap();
        session.discard_continuation(task, false).unwrap();
        assert_idle(&session, 2);
    }
}

#[test]
fn retrying_the_same_native_continuation_reuses_frame_storage() {
    let code = example();
    let mut session = code.mixed_session_with_backend(&plan("outer"), |_| Some(Rc::new(|_, _| {
        Ok(MixedNativeOutcome::Suspended(Rc::new(|_| Ok(MixedNativeOutcome::Returned(json!(12))))))
    }))).unwrap();
    let outer = session.link("outer").unwrap();
    let mut meter = FrameMeter { budget: 0, fuel: 0 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(task) = frame.enter(&outer, args(), None).unwrap().unwrap() else { panic!() };
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    for i in 0..100 {
        let mut frame = session.begin(1, vec![], &mut meter).unwrap();
        assert!(matches!(frame.resume(&task).unwrap().unwrap(), MixedOutcome::Returned(value) if value == 12));
        if i == 99 { frame.commit().unwrap(); } else { frame.rollback(); }
        assert_idle(&session, 1);
    }
}

#[test]
fn calls_and_failed_enqueues_reuse_the_matching_argument_and_register_pools() {
    let code = example();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    for enqueue in [true, false] {
        let target = Rc::new(OnceCell::new());
        let entry = target.clone();
        let native: MixedNative = Rc::new(move |ctx, _| {
            let leaf = entry.get().unwrap();
            if enqueue {
                ctx.enqueue(leaf, args(), None).unwrap().unwrap();
                return Err(ctx.failure(Fault::Overflow, "root:0".parse().unwrap()));
            }
            Ok(ctx.defer_call(leaf, args(), false, Rc::new(|_, value| Ok(MixedNativeOutcome::Returned(value)))).unwrap())
        });
        let mut session = code.mixed_session_with_backend(&plan("root"), |_| Some(native.clone())).unwrap();
        target.set(session.link("leaf").unwrap()).ok().unwrap();
        let root = session.link("root").unwrap();
        for i in 0..100 {
            let mut frame = session.begin(i, vec![], &mut meter).unwrap();
            let result = frame.enter_root(&root).unwrap();
            if enqueue {
                assert!(matches!(result, Err(fault) if fault.kind == Fault::Overflow));
                frame.rollback();
            } else {
                assert!(matches!(result, Ok(MixedOutcome::Returned(value)) if value == 12));
                frame.commit().unwrap();
            }
            assert_idle(&session, 1);
        }
    }
    let mut session = code.mixed_session();
    let leaf = session.link("leaf").unwrap();
    for i in 0..100 {
        let mut frame = session.begin(i, vec![], &mut meter).unwrap();
        let site = MixedCall { disjoint: "host:0".parse().unwrap(), charge: "host:1".parse().unwrap(), meter_owner: None };
        assert!(matches!(frame.call(&leaf, args(), site).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
        frame.commit().unwrap();
        assert_idle(&session, 1);
    }
}
