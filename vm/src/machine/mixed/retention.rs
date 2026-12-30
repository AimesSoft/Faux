//! 跨帧句柄的失效、失败重试，以及固定并发度下工作栈和参数窗口的回收。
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
fn replacing_the_world_reuses_entries_but_rejects_old_work_before_touching_new_locals() {
    let code = compile_text(r#"
{"session":"reload","entry":"root","layouts":{"i32":"I32","bool":"Bool"},"resources":{"n":["i32",7]},"components":{},"installed":[],"budget":128,"fuel":64}
region root {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"p":{"Inout":"i32"}}}
root:0 - Resource ["p","n"]
root:1 ! Read ["n","p"]
root:2 ! Schedule ["later",{"n":"n"},"n"]
root:3 - Local ["p","n"]
root:4 - Yield
root:5 ! Read ["n","p"]
root:6 - Return "n"
region later {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{}}
later:0 - Return "n"
"#).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("root").unwrap();
    let location = session.location(None, "n", &[]).unwrap();
    let run = |session: &mut MixedSession<'_>| {
        let mut meter = FrameMeter { budget: 128, fuel: 64 };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let MixedOutcome::Suspended(task) = frame.enter_root(&entry).unwrap().unwrap() else { panic!() };
        let launch = frame.take_launches().pop().unwrap();
        let query = frame.world().query(&[], &[]).unwrap();
        frame.set_save_context(vec![], 1);
        frame.commit().unwrap();
        (task, launch, query)
    };
    let (old, queued, mut query) = run(&mut session);
    let path = session.continuation_path(&old).unwrap();
    let timer = session.encode_timer(7, &queued).unwrap();
    let mut save = session.export_save_with_dropped(0, &[timer], 1).unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    save.version += 1;
    assert!(session.import_save(&save).is_err());
    assert!(session.valid_location(&location));
    let mut frame = session.begin(7, vec![], &mut meter).unwrap();
    assert!(matches!(frame.resume(&old).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    assert!(matches!(frame.start_task(&queued).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    assert_eq!(frame.world().advance(&mut query).unwrap(), None);
    frame.rollback();
    let mut frame = session.begin(7, vec![], &mut meter).unwrap();
    assert!(matches!(frame.enter_root(&entry).unwrap().unwrap(), MixedOutcome::Suspended(_)));
    let aborted = frame.take_launches().pop().unwrap();
    assert!(frame.encode_timer(14, &aborted).is_ok());
    frame.rollback();
    assert!(session.encode_timer(14, &aborted).is_err());

    save.version -= 1;
    let (_, timers) = session.import_save(&save).unwrap();
    let restored = session.decode_timer(&timers[0]).unwrap();
    let (new, _, mut fresh) = run(&mut session);
    assert_eq!(session.continuation_path(&new).unwrap(), path);
    assert!(!session.valid_location(&location));
    assert!(session.continuation_path(&old).is_err());
    assert!(session.launch_name(&queued).is_err());
    assert!(session.encode_timer(7, &queued).is_err());
    assert!(session.discard_continuation(old.clone(), true).is_err());
    assert_eq!(session.driver.world.local_count(), 1);
    let mut frame = session.begin(7, vec![], &mut meter).unwrap();
    assert!(frame.resume(&old).is_err());
    assert!(frame.start_task(&queued).is_err());
    assert_eq!(frame.world().advance(&mut query), Err(Fault::InvalidLocation));
    assert_eq!(frame.world().advance(&mut fresh).unwrap(), None);
    assert!(matches!(frame.start_task(&restored).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    assert!(matches!(frame.resume(&new).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    frame.commit().unwrap();
    assert_eq!(session.driver.world.local_count(), 0);
}

#[test]
fn native_code_cannot_reenter_an_interpreter_continuation_from_a_replaced_world() {
    let code = example();
    let entries = Rc::new(OnceCell::new());
    let targets = entries.clone();
    let saved = OnceCell::new();
    let native: MixedNative = Rc::new(move |ctx, _| {
        let (pause, leaf) = targets.get().unwrap();
        if let Some(task) = saved.get() {
            assert!(ctx.resume(task).is_err());
            let MixedVmOutcome::Returned(n) = ctx.enter(leaf, args()).unwrap()? else { panic!() };
            return Ok(MixedNativeOutcome::Returned(n));
        }
        let MixedVmOutcome::Suspended(task) = ctx.enter(pause, args()).unwrap()? else { panic!() };
        saved.set(task).ok().unwrap();
        Ok(MixedNativeOutcome::Suspended(Rc::new(|_| panic!())))
    });
    let mut session = code.mixed_session_with_backend(&plan("outer"), |_| Some(native.clone())).unwrap();
    entries.set((session.link("pause").unwrap(), session.link("leaf").unwrap())).ok().unwrap();
    let outer = session.link("outer").unwrap();
    let save = session.export_save(0, &[]).unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(matches!(frame.enter(&outer, args(), None).unwrap().unwrap(), MixedOutcome::Suspended(_)));
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    session.import_save(&save).unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert!(matches!(frame.enter(&outer, args(), None).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
    frame.commit().unwrap();
}

#[test]
fn a_committed_resume_retires_the_previous_handle_without_discarding_the_next_suspend() {
    let code = compile_text(r#"
{"session":"twice","entry":"root","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"budget":128,"fuel":64}
region root {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"p":{"Inout":"i32"}}}
root:0 - Int ["n",7]
root:1 - Local ["p","n"]
root:2 - Yield
root:3 - Yield
root:4 ! Read ["n","p"]
root:5 - Return "n"
"#).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("root").unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(first) = frame.enter_root(&entry).unwrap().unwrap() else { panic!() };
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let copy = first.clone();
    let MixedOutcome::Suspended(trial) = frame.resume(&first).unwrap().unwrap() else { panic!() };
    assert!(frame.resume(&copy).is_err());
    frame.rollback();
    assert!(session.discard_continuation(trial, true).is_err());
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(next) = frame.resume(&copy).unwrap().unwrap() else { panic!() };
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    assert!(session.discard_continuation(first, true).is_err());
    assert_eq!(session.driver.world.local_count(), 1);
    let mut frame = session.begin(2, vec![], &mut meter).unwrap();
    assert!(frame.resume(&copy).is_err());
    assert!(matches!(frame.resume(&next).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 7));
    frame.commit().unwrap();
    assert_eq!(session.driver.world.local_count(), 0);
    assert!(session.discard_continuation(next, false).is_err());
}

#[test]
fn a_saved_timer_can_run_once_in_each_world_and_retry_after_rollback() {
    use crate::save::SavedTimer;
    let code = example();
    let mut source = code.mixed_session();
    let timer = SavedTimer { due_frame: 1, func: "root".into(), args: vec![], metered: false };
    let launch = source.decode_timer(&timer).unwrap();
    let save = source.export_save(0, &[timer]).unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    for _ in 0..2 {
        let mut branch = code.mixed_session();
        let (_, timers) = branch.import_save(&save).unwrap();
        let task = branch.decode_timer(&timers[0]).unwrap();
        let mut frame = branch.begin(1, vec![], &mut meter).unwrap();
        assert!(frame.start_task(&launch).is_err());
        assert!(matches!(frame.start_task(&task).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
        assert!(frame.start_task(&task).is_err());
        frame.commit().unwrap();
        assert!(branch.encode_timer(1, &task).is_err());
        let mut frame = branch.begin(2, vec![], &mut meter).unwrap();
        assert!(frame.start_task(&task).is_err());
        frame.rollback();
    }
    let mut frame = source.begin(1, vec![], &mut meter).unwrap();
    assert!(matches!(frame.start_task(&launch).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
    frame.rollback();
    assert_eq!(source.encode_timer(1, &launch).unwrap(), save.timers[0]);
    let mut frame = source.begin(1, vec![], &mut meter).unwrap();
    assert!(matches!(frame.start_task(&launch).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
    frame.commit().unwrap();
}

#[test]
fn cancelling_a_native_stack_also_retires_copies_of_the_suspended_interpreter_child() {
    let code = example();
    let entry = Rc::new(OnceCell::new());
    let target = entry.clone();
    let copy = OnceCell::new();
    let native: MixedNative = Rc::new(move |ctx, _| {
        if let Some(saved) = copy.get() {
            assert!(ctx.resume(saved).is_err());
            return Ok(MixedNativeOutcome::Returned(json!(5)));
        }
        let MixedVmOutcome::Suspended(task) = ctx.enter(target.get().unwrap(), args()).unwrap()? else { panic!() };
        copy.set(task.clone()).ok().unwrap();
        Ok(MixedNativeOutcome::Suspended(Rc::new(move |ctx| {
            let MixedVmOutcome::Returned(n) = ctx.resume(&task).unwrap()? else { panic!() };
            assert!(ctx.resume(&task).is_err());
            Ok(MixedNativeOutcome::Returned(n))
        })))
    });
    let mut session = code.mixed_session_with_backend(&plan("outer"), |_| Some(native.clone())).unwrap();
    entry.set(session.link("pause").unwrap()).ok().unwrap();
    let outer = session.link("outer").unwrap();
    let mut meter = FrameMeter { budget: 128, fuel: 64 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(first) = frame.enter(&outer, args(), None).unwrap().unwrap() else { panic!() };
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert!(matches!(frame.resume(&first).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 12));
    frame.rollback();
    session.discard_continuation(first, false).unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert!(matches!(frame.enter(&outer, args(), None).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 5));
    frame.commit().unwrap();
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
