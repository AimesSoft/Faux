use faux_exec::{abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan}, ir::Site, model::Fault, reference::FrameMeter};
use faux_runtime::{Place, Root};
use faux_vm::{MixedArgument, MixedCall, MixedNative, MixedNativeOutcome, MixedOutcome, MixedVmOutcome, compile_text};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

fn site(name: &str) -> Site { name.parse().unwrap() }

fn key(region: &str, meter: Meter) -> EntryKey {
    EntryKey { region: region.into(), instance: vec![], domain: Domain::Sim, meter, kind: EntryKind::Call }
}

#[test]
fn checked_redirect_and_native_fault_keep_the_original_segment() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("body", Meter::Base), Binding::Signed("body_native".into())),
        (key("effect", Meter::Base), Binding::CheckedCode("replacement".into())),
    ] };
    assert!(code.mixed_session_with_backend(&plan, |_| None).is_err());
    let text = format!("{}\nregion replacement {{\"signature\":{{\"params\":[],\"result\":\"i32\"}},\"slots\":{{\"v\":{{\"Value\":\"i32\"}}}},\"owner\":null,\"lower\":null}}\nreplace:0 - Int [\"v\",42]\nreplace:1 - Return \"v\"", include_str!("../../exec/samples/default.exec"));
    let code = compile_text(&text).unwrap();
    let native: MixedNative = Rc::new(|ctx, args| {
        assert!(ctx.metered());
        let [MixedArgument::Value(left), MixedArgument::Value(right)] = args.as_slice() else { panic!("窗口不符") };
        assert_eq!((left, right), (&json!(5), &json!(42)));
        Err(ctx.failure(Fault::Abandoned, site("body:1")))
    });
    let mut session = code.mixed_session_with_backend(&plan, |_| Some(native.clone())).unwrap();
    let entry = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    let mut frame = session.begin(4, vec![], &mut meter).unwrap();
    frame.publish_segment();
    let Err(failure) = frame.enter(&entry, vec![], None).unwrap() else { panic!("应传播原生故障") };
    assert_eq!((failure.kind, failure.frame, failure.segment, failure.site), (Fault::Abandoned, 4, 1, site("body:1")));
    assert!(frame.commit().is_err());
    assert_eq!((meter.budget, meter.fuel), (5, 3));
}

#[test]
fn frozen_next_and_nested_vm_resume_share_the_ledgers() {
    let text = include_str!("../../exec/samples/default.exec");
    let code = compile_text(&text.replace("effect:5 - Return", "effect.pause:0 - Yield\neffect:5 - Return")).unwrap();
    let session_name = text.lines().find(|line| line.starts_with('{')).unwrap();
    let session_name = serde_json::from_str::<serde_json::Value>(session_name).unwrap()["session"].as_str().unwrap().to_owned();
    let plan = SessionPlan { session: session_name, entries: vec![
        (key("body", Meter::Base), Binding::CheckedCode("body".into())),
        (key("body", Meter::Inherited), Binding::Signed("body_native".into())),
        (key("effect", Meter::Base), Binding::CheckedCode("effect".into())),
    ] };
    let effect = Rc::new(RefCell::new(None));
    let nested = effect.clone();
    let native: MixedNative = Rc::new(move |ctx, args| {
        assert!(ctx.metered());
        let [MixedArgument::Value(left), MixedArgument::Value(right)] = args.as_slice() else { panic!("窗口不符") };
        assert_eq!((left, right), (&json!(5), &json!(2)));
        let activation = ctx.activation();
        let count = Place { root: Root::Resource(ctx.symbol("count")), path: vec![] };
        ctx.world().store_place_word(&count, 19).unwrap();
        let local = ctx.local_place("i32", &json!(19)).unwrap();
        let MixedVmOutcome::Suspended(inside) = ctx.enter(nested.borrow().as_ref().unwrap(), vec![]).unwrap()? else {
            panic!("内部解释入口应挂起")
        };
        Ok(MixedNativeOutcome::Suspended(Rc::new(move |ctx| {
            assert_eq!(ctx.activation(), activation);
            assert_eq!(ctx.world().load_place_word(&local), Ok(19));
            assert_eq!(ctx.world().load_place_word(&count), Ok(20));
            let MixedVmOutcome::Returned(value) = ctx.resume(&inside).unwrap()? else { panic!("内部解释入口应返回") };
            assert_eq!(value, json!(20));
            Ok(MixedNativeOutcome::Returned(json!(47)))
        })))
    });
    let mut session = code.mixed_session_with_backend(&plan, |binding| match binding {
        Binding::Signed(name) if name == "body_native" => Some(native.clone()),
        _ => None,
    }).unwrap();
    *effect.borrow_mut() = Some(session.link("effect").unwrap());
    let entry = session.link("old").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(waiting) = frame.enter(&entry, vec![MixedArgument::Value(json!(4)), MixedArgument::Value(json!(2))], None).unwrap().unwrap() else {
        panic!("应进入发布的原生层并挂起")
    };
    frame.commit().unwrap();
    assert_eq!((meter.budget, meter.fuel), (7, 3));
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let MixedOutcome::Returned(value) = frame.resume(&waiting).unwrap().unwrap() else { panic!("原生层应返回") };
    assert_eq!(value, json!(47));
    frame.commit().unwrap();
    assert_eq!((meter.budget, meter.fuel), (7, 3));
}

#[test]
fn native_structure_and_vm_query_use_one_world() {
    let code = compile_text(r#"
{"session":"mixed_world","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<entity>":{"Sum":{"some":"entity","none":"unit"}}},"resources":{},"components":{"count":"i32"},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"},"query":{"QueryCursor":[[["count","Read"]],false]},"row":{"ReadOnly":"i32"}},"owner":null,"lower":null}
entry:0 ! Call ["out","create",{}]
open:0 - OpenQuery ["query",[["count","Read"]],false]
row:0 - AdvanceQuery ["query",[null,"row"],"end:0"]
read:0 ! Read ["out","row"]
end:0 - Return "out"
region create {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
create:0 - Int ["x",0]
create:1 - Return "x"
region remove {"signature":{"params":[["e",{"Value":"entity"}]],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
remove:0 - Destroy "e"
remove:1 - Int ["x",0]
remove:2 - Return "x"
"#.trim()).unwrap();
    let plan = SessionPlan { session: "mixed_world".into(), entries: vec![(key("create", Meter::Base), Binding::Bridge("create_native".into()))] };
    let entity = Rc::new(std::cell::Cell::new(0));
    let created = entity.clone();
    let create: MixedNative = Rc::new(move |ctx, _| {
        let mut world = ctx.world();
        let id = world.spawn().unwrap();
        created.set(id);
        world.attach(id, "count", &json!(21)).unwrap();
        let mut query = world.query(&["count"], &[]).unwrap();
        let stale = world.component(id, "count").unwrap();
        world.detach(id, "count").unwrap();
        world.attach(id, "count", &json!(42)).unwrap();
        assert_eq!(world.advance(&mut query), Ok(None));
        assert!(world.load_place_word(&stale).is_err());
        Ok(MixedNativeOutcome::Returned(json!(0)))
    });
    assert!(code.mixed_session_with_backend(&plan, |_| None).is_err());
    let mut session = code.mixed_session_with_backend(&plan, |_| Some(create.clone())).unwrap();
    let main = session.link("main").unwrap();
    let remove = session.link("remove").unwrap();
    let mut meter = FrameMeter { budget: 16, fuel: 16 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Returned(value) = frame.enter(&main, vec![], None).unwrap().unwrap() else { panic!("解释入口应返回") };
    assert_eq!(value, json!(42));
    let id = entity.get();
    let mut frozen = frame.world().query(&["count"], &[]).unwrap();
    let mut other = code.mixed_session();
    let mut other_meter = FrameMeter { budget: 16, fuel: 16 };
    let mut other_frame = other.begin(0, vec![], &mut other_meter).unwrap();
    assert_eq!(other_frame.world().advance(&mut frozen), Err(Fault::InvalidLocation));
    frame.enter(&remove, vec![MixedArgument::Value(json!(id))], None).unwrap().unwrap();
    assert_eq!(frame.world().advance(&mut frozen), Ok(None));
    frame.rollback();
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(frame.world().component(id, "count").is_err());
    assert_eq!(frame.world().spawn(), Ok(id));
}

#[test]
fn shared_world_and_ledgers_survive_a_layer_yield() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("old").unwrap();
    let effect = session.link("effect").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let count = Place { root: Root::Resource(frame.symbol("count")), path: vec![] };
    frame.with_columns(|world| world.store_place_word(&count, 11).unwrap());
    frame.meter().budget -= 1;
    let outcome = frame.call(&entry, vec![MixedArgument::Value(json!(4)), MixedArgument::Value(json!(2))], MixedCall {
        disjoint: site("native.invoke:0"), charge: site("native.invoke:1"), meter_owner: None,
    }).unwrap().unwrap();
    let MixedOutcome::Suspended(waiting) = outcome else { panic!("应在下层让出") };
    assert_eq!((frame.meter().budget, frame.meter().fuel), (5, 3));
    assert!(frame.resume(&waiting).is_err());
    frame.commit().unwrap();

    let mut meter = FrameMeter { budget: 8, fuel: 4 };
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert_eq!(frame.with_columns(|world| world.load_place_word(&count)), Ok(11));
    let MixedOutcome::Returned(value) = frame.enter(&effect, vec![], None).unwrap().unwrap() else { panic!("应完成") };
    assert_eq!(value, json!(12));
    assert_eq!(frame.with_columns(|world| world.load_place_word(&count)), Ok(12));
    let MixedOutcome::Suspended(retry) = frame.resume(&waiting).unwrap().unwrap() else { panic!("应第二次让出") };
    assert_eq!((frame.meter().budget, frame.meter().fuel), (7, 3));
    frame.rollback();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    assert_eq!(frame.with_columns(|world| world.load_place_word(&count)), Ok(11));
    assert!(frame.resume(&retry).is_err());
    let MixedOutcome::Suspended(waiting) = frame.resume(&waiting).unwrap().unwrap() else { panic!("重试应再次让出") };
    frame.commit().unwrap();

    let mut frame = session.begin(2, vec![], &mut meter).unwrap();
    let MixedOutcome::Returned(value) = frame.resume(&waiting).unwrap().unwrap() else { panic!("应完成") };
    assert_eq!(value, json!(7));
    frame.commit().unwrap();
}

#[test]
fn stale_witness_faults_at_read_and_rolls_back_native_writes() {
    let code = compile_text(r#"
{"session":"mixed","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"count":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["x",0]
main:1 - Return "x"
region load {"signature":{"params":[["p",{"ReadOnly":"i32"}]],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
load:0 ! Read ["x","p"]
load:1 - Return "x"
"#.trim()).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("load").unwrap();
    let mut meter = FrameMeter { budget: 1, fuel: 1 };
    let mut frame = session.begin(16, vec![], &mut meter).unwrap();
    frame.publish_segment();
    let count = Place { root: Root::Resource(frame.symbol("count")), path: vec![] };
    frame.with_columns(|world| world.store_place_word(&count, 17).unwrap());
    let activation = frame.open_activation();
    let stale = frame.local(activation, "i32", &json!(1)).unwrap();
    frame.close_activation(activation);
    let Err(failure) = frame.call(&entry, vec![MixedArgument::Place(stale)], MixedCall {
        disjoint: site("native.load:0"), charge: site("native.load:1"), meter_owner: None,
    }).unwrap() else { panic!("读已失效的位置应故障") };
    assert_eq!((failure.kind, failure.frame, failure.segment, failure.site), (Fault::InvalidLocation, 16, 1, site("load:0")));
    assert_eq!(frame.meter().budget, 0);
    assert!(frame.commit().is_err());
    let mut frame = session.begin(16, vec![], &mut meter).unwrap();
    assert_eq!(frame.with_columns(|world| world.load_place_word(&count)), Ok(0));
}

#[test]
fn native_charge_attributes_fuel_exhaustion_after_budget() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("echo").unwrap();
    let owner = session.link("old").unwrap();
    let mut meter = FrameMeter { budget: 1, fuel: 0 };
    let mut frame = session.begin(7, vec![], &mut meter).unwrap();
    let Err(failure) = frame.call(&entry, vec![MixedArgument::Value(json!(1))], MixedCall {
        disjoint: site("native.echo:0"), charge: site("native.echo:1"), meter_owner: Some(&owner),
    }).unwrap() else { panic!("燃料应耗尽") };
    assert_eq!((failure.kind, failure.frame, failure.segment, failure.site), (Fault::FuelExhausted, 7, 0, site("native.echo:1")));
    assert_eq!(frame.meter().budget, 0);
}
