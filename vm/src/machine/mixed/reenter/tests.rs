use super::*;

#[test]
fn only_matching_scalar_windows_share_and_the_pool_does_not_pin_them() {
    use WordLayout::{Bool, Int};
    let link = |inputs: &[WordLayout], result| {
        Transfer::link(
            inputs.iter().copied().map(Carry::Word).collect(),
            Carry::Word(result),
        )
    };
    let first = link(&[Int, Bool], Int);
    let duplicate = link(&[Int, Bool], Int);
    assert!(Rc::ptr_eq(&first, &duplicate));
    for other in [
        link(&[Bool, Int], Int),
        link(&[Int, Bool], Bool),
        link(&[Int], Int),
    ] {
        assert!(!Rc::ptr_eq(&first, &other));
    }
    let place = || Transfer::link(vec![Carry::Place("i32".into())], Carry::Word(Int));
    assert!(!Rc::ptr_eq(&place(), &place()));
    let weak = Rc::downgrade(&first);
    drop((first, duplicate));
    assert!(weak.upgrade().is_none());
}

#[test]
fn the_same_adapter_preserves_next_and_uses_each_versions_own_registers() {
    let source = include_str!("../../../../../exec/samples/default.exec")
        .replace("body:0 - Yield\n", "")
        .replace("body.pause:0 - Yield\n", "")
        .replace("old.next:0", "overwrite:0 - Int [\"y\",100]\nold.next:0");
    let old = compile_text(&source).unwrap();
    let mut new =
        compile_text(&source.replace("old:0 - Int [\"v\",1]", "old:0 - Int [\"v\",4]")).unwrap();
    // 同一参数顺序，但新版的两个物理寄存器对调。层的 next 只覆盖 x，保留最初的 y。
    let function = new.funcs.iter_mut().find(|f| f.name == "old").unwrap();
    Rc::make_mut(&mut function.registers).entries.swap(0, 1);
    fn link(code: &Code) -> (MixedSession<'_>, Rc<std::cell::OnceCell<MixedCode>>) {
        let plan = SessionPlan {
            session: code.cfg.session.clone(),
            entries: vec![(
                faux_exec::abi::EntryKey {
                    kind: EntryKind::Root,
                    meter: Meter::Base,
                    domain: Domain::Sim,
                    region: "main".into(),
                    instance: vec![],
                },
                Binding::Signed("root".into()),
            )],
        };
        let target = Rc::new(std::cell::OnceCell::new());
        let entry = target.clone();
        let session = code
            .mixed_session_with_backend(&plan, |_| {
                let entry = entry.clone();
                Some(Rc::new(move |context, _| {
                    let mut result = [0];
                    context.region().interpret_words(
                        entry.get().unwrap(),
                        false,
                        &[3, 5],
                        &mut result,
                    )?;
                    Ok(MixedNativeOutcome::Returned(json!(result[0])))
                }))
            })
            .unwrap();
        target.set(session.link_code("old").unwrap()).ok().unwrap();
        (session, target)
    }
    let (mut first, a) = link(&old);
    let (mut second, b) = link(&new);
    let (a, b) = (a.get().unwrap(), b.get().unwrap());
    assert!(Rc::ptr_eq(&a.transfer, &b.transfer));
    assert!(a.contiguous && !b.contiguous);
    let check = |session: &mut MixedSession<'_>, expected: u64| {
        let entry = session.link("main").unwrap();
        let mut meter = FrameMeter {
            budget: 20,
            fuel: 20,
        };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let outcome = frame.enter_root(&entry).unwrap().unwrap();
        assert!(matches!(outcome, MixedOutcome::Returned(value) if value == expected));
        frame.rollback();
        assert!(meter.budget < 20 && meter.fuel < 20);
    };
    check(&mut first, 9);
    check(&mut second, 12);
    check(&mut first, 9);
}
#[test]
fn the_actual_domain_and_meter_determine_if_a_stub_enters_the_vm() {
    use faux_exec::abi::EntryKey;
    let code = compile_text(include_str!("../../../../../exec/samples/default.exec")).unwrap();
    let call = |domain, meter| EntryKey {
        kind: EntryKind::Call,
        meter,
        domain,
        region: "echo".into(),
        instance: vec![],
    };
    let plan = SessionPlan {
        session: code.cfg.session.clone(),
        entries: vec![
            (
                call(Domain::Sim, Meter::Base),
                Binding::CheckedCode("echo".into()),
            ),
            (
                call(Domain::View, Meter::Base),
                Binding::Signed("other".into()),
            ),
            (
                call(Domain::View, Meter::Inherited),
                Binding::CheckedCode("echo".into()),
            ),
        ],
    };
    let mut session = code
        .mixed_session_with_backend(&plan, |_| {
            Some(Rc::new(|_, _| Ok(MixedNativeOutcome::Returned(json!(77)))))
        })
        .unwrap();
    let entry = session.link_code("echo").unwrap();
    let mut meter = FrameMeter {
        budget: 30,
        fuel: 30,
    };
    for view in [false, true, false] {
        let frame = if view {
            session
                .begin_view(0, 0, vec![], &mut meter, vec![])
                .unwrap()
        } else {
            session.begin(0, vec![], &mut meter).unwrap()
        };
        for metered in [true, false] {
            let mut ctx = MixedRegionContext {
                driver: &mut frame.session.driver,
                metered,
                owner: None,
            };
            let mut output = [0];
            let vm = !view || metered;
            assert_eq!(ctx.calls_vm(&entry, metered), vm);
            ctx.interpret_words(&entry, metered, &[5], &mut output)
                .unwrap();
            assert_eq!(output, [if vm { 5 } else { 77 }]);
        }
        frame.rollback();
    }
}

#[test]
fn malformed_reentry_windows_fail_before_dispatch_and_leave_the_next_call_intact() {
    let code = compile_text(include_str!("../../../../../exec/samples/default.exec")).unwrap();
    let mut session = code.mixed_session();
    let echo = session.link_code("echo").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    for case in 0..7 {
        let frame = session.begin(6, vec![], &mut meter).unwrap();
        let mut ctx = MixedRegionContext {
            driver: &mut frame.session.driver,
            metered: false,
            owner: None,
        };
        let mut output = [99];
        let words = || MixedCodeArg::Words(&[17]);
        crate::count::start();
        let call = match case {
            0 => ctx.interpret_words(&echo, false, &[], &mut output),
            1 => ctx.interpret_words(&echo, false, &[17], &mut []),
            2 => ctx.interpret(&echo, false, std::iter::empty(), &mut output),
            3 => ctx.interpret(&echo, false, [words(), words()].into_iter(), &mut output),
            4 => ctx.interpret(&echo, false, std::iter::once(MixedCodeArg::Words(&[])), &mut output),
            5 => ctx.interpret(&echo, false, std::iter::once(MixedCodeArg::Value(json!(17))), &mut output),
            _ => ctx.interpret_words(&echo, false, &[17], &mut output),
        };
        let stats = crate::count::take();
        if case == 6 {
            assert!(call.is_ok());
            assert_eq!(output, [17]);
            assert_eq!(stats.native_to_vm, u64::from(crate::count::ENABLED));
        } else {
            let Err(fault) = call else { panic!("bad window {case} was accepted") };
            assert_eq!((fault.kind, fault.frame, fault.site.to_string()), (Fault::HostError, 6, "echo:0".into()));
            assert_eq!(output, [99]);
            assert_eq!((stats.ops, stats.native_to_vm), (0, 0));
        }
        frame.rollback();
    }
}

#[test]
fn local_projections_share_one_cell_in_either_order_and_fail_without_leaks() {
    use faux_runtime::Step::{Case, Field};
    use MixedCodeArg::{Local, LocalAlias};
    let code = compile_text(
        r#"{"session":"alias","entry":"main","layouts":{"i32":"I32","bool":"Bool","Row":{"Record":{"v":"i32","flag":"bool"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":100,"fuel":100}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["v",0]
main:1 - Return "v"
region first {"signature":{"params":[["x",{"Inout":"Row"}],["y",{"ReadOnly":"i32"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
first:0 ! Field ["p","x","v"]
first:1 - Int ["v",42]
first:2 ! Write ["p","v"]
first:3 ! Read ["v","y"]
first:4 - Return "v"
region last {"signature":{"params":[["y",{"ReadOnly":"i32"}],["x",{"Inout":"Row"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
last:0 ! Field ["p","x","v"]
last:1 - Int ["v",42]
last:2 ! Write ["p","v"]
last:3 ! Read ["v","y"]
last:4 - Return "v"
"#,
    )
    .unwrap();
    let mut session = code.mixed_session();
    let first = session.link_code("first").unwrap();
    let last = session.link_code("last").unwrap();
    let mut meter = FrameMeter { budget: 100, fuel: 100 };
    let frame = session.begin(6, vec![], &mut meter).unwrap();
    let mut ctx = MixedRegionContext {
        driver: &mut frame.session.driver,
        metered: false,
        owner: None,
    };
    let local = || Local(json!({"v":1,"flag":true}));
    let alias = |root, path| LocalAlias { root, path };
    let v = ctx.driver.world.field_id("v");
    let flag = ctx.driver.world.field_id("flag");
    // 错误和重试都在同一段，不能靠整段回滚清掉临时格。
    for (root, target) in [(0, &first), (1, &last)] {
        let args = |other| {
            let mut pair = [local(), other];
            pair.swap(0, root);
            pair.into_iter()
        };
        for (case, bad) in [
            ("self", alias(1 - root, vec![Field(v)])),
            ("outside", alias(2, vec![Field(v)])),
            ("whole record", alias(root, vec![])),
            ("wrong type", alias(root, vec![Field(flag)])),
            ("unknown field", alias(root, vec![Field(u32::MAX)])),
            ("scalar child", alias(root, vec![Field(v), Field(v)])),
            ("wrong step", alias(root, vec![Case(v)])),
            ("invalid local", Local(json!(true))),
        ] {
            let mut output = [99];
            crate::count::start();
            let call = ctx.interpret(target, false, args(bad), &mut output);
            let stats = crate::count::take();
            let Err(fault) = call else { panic!("accepted {case}, root {root}") };
            assert_eq!(fault.kind, Fault::HostError, "{case}");
            assert_eq!(fault.frame, 6);
            assert_eq!(fault.site, target.site);
            assert_eq!(output, [99]);
            assert_eq!((stats.ops, stats.native_to_vm), (0, 0));
            assert_eq!(ctx.driver.world.local_count(), 0, "{case}, root {root}");

            crate::count::start();
            let back = ctx.interpret(target, false, args(alias(root, vec![Field(v)])), &mut output).unwrap();
            let stats = crate::count::take();
            assert_eq!(stats.native_to_vm, u64::from(crate::count::ENABLED));
            assert_eq!(output, [42]);
            assert_eq!(back.locals, [json!({"v":42,"flag":true})]);
            assert_eq!(ctx.driver.world.local_count(), 0);
        }
    }
    frame.rollback();
}
