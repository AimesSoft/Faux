use faux_exec::{abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan}, ir::Site, model::Fault, reference::FrameMeter};
use faux_runtime::{Place, Root};
use faux_vm::{MixedArgument, MixedCall, MixedNative, MixedNativeOutcome, MixedOutcome, MixedVmOutcome, compile_text};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

fn site(name: &str) -> Site { name.parse().unwrap() }

#[test]
fn frozen_root_has_no_call_charge_and_snapshot_ignores_rollback() {
    let code = compile_text(r#"
{"session":"root","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{"cell":"i32"},"installed":[],"before_resume":null,"budget":0,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",0]
main:1 - Return "n"
"#).unwrap();
    let key = |kind| EntryKey { region: "main".into(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind };
    let plan = SessionPlan { session: "root".into(), entries: vec![
        (key(EntryKind::Call), Binding::CheckedCode("main".into())),
        (key(EntryKind::Root), Binding::Signed("root_symbol".into())),
        (EntryKey { domain: Domain::View, ..key(EntryKind::Root) }, Binding::CheckedCode("main".into())),
    ] };
    let mut session = code.mixed_session_with_backend(&plan, |_| Some(Rc::new(|context, _| {
        let total = Place { root: Root::Resource(context.symbol("total")), path: vec![] };
        context.world().store_place_word(&total, 17).unwrap();
        Ok(MixedNativeOutcome::Returned(json!(17)))
    }))).unwrap();
    let entry = session.link("main").unwrap();
    for commit in [false, true] {
        let mut meter = FrameMeter { budget: 0, fuel: 0 };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        assert!(matches!(frame.enter(&entry, vec![], None).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(0)));
        assert!(matches!(frame.enter_root(&entry).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(17)));
        assert_eq!((frame.meter().budget, frame.meter().fuel), (0, 0));
        let mut world = frame.world();
        let entities = [0; 3].map(|_| world.spawn().unwrap());
        for entity in entities { world.attach(entity, "cell", &json!(2)).unwrap(); }
        let mut query = world.query_pairs(&["cell"], &[]).unwrap();
        assert_eq!(world.advance_pair(&mut query).unwrap(), Some([entities[0], entities[1]]));
        world.attach(entities[1], "cell", &json!(3)).unwrap();
        assert_eq!(world.advance_pair(&mut query).unwrap(), Some([entities[0], entities[2]]));
        assert_eq!(world.advance_pair(&mut query).unwrap(), None);
        frame.publish_segment();
        if commit { frame.commit().unwrap(); } else { frame.rollback(); }
        let snapshot = session.snapshot();
        assert_eq!(snapshot.resources["total"], json!(if commit { 17 } else { 0 }));
        assert_eq!(snapshot.entities.len(), if commit { 3 } else { 0 });
        assert!(snapshot.events.is_empty());
        let mut view = session.begin_view(0, 1, vec![], &mut meter, vec![]).unwrap();
        assert!(matches!(view.enter_root(&entry).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(0)));
        assert!(view.commit().is_err());
    }
}

#[test]
fn due_task_is_retried_after_a_later_system_fault() {
    use faux_exec::{ir::Program, model::{Place as RefPlace, Root as RefRoot}, reference::Session};
    let program: Program = r#"
{"session":"retry","entry":"schedule","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region schedule {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"delay":{"Value":"i32"}},"owner":null,"lower":null}
schedule:0 - Int ["value",7]
schedule:1 - Int ["delay",1]
schedule:2 ! Schedule ["worker",{"value":"value"},"delay"]
schedule:3 - Return "value"
region worker {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{"total":{"Inout":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
worker:0 - Resource ["total","total"]
worker:1 ! Read ["sum","total"]
worker:2 ! Add ["sum","sum","value"]
worker:3 ! Write ["total","sum"]
worker:4 - Return "sum"
region later {"signature":{"params":[],"result":"i32"},"slots":{"ret":{"Value":"i32"}},"owner":null,"lower":null}
later:0 ! Charge {"node":"later","ordinal":0}
later:1 - Int ["ret",0]
later:2 - Return "ret"
"#.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let mut session = code.mixed_session();
    let mut reference = Session::new(&program).unwrap();
    let schedule = session.link("schedule").unwrap();
    let later = session.link("later").unwrap();
    let meter = |budget| FrameMeter { budget, fuel: 8 };
    assert_eq!(reference.step(&["schedule".into()], vec![], meter(8)).unwrap().unwrap(), 1);
    let mut initial = meter(8);
    let mut frame = session.begin(0, vec![], &mut initial).unwrap();
    assert!(matches!(frame.enter(&schedule, vec![], None).unwrap().unwrap(), MixedOutcome::Returned(_)));
    let mut queue = frame.take_launches();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].due, Some(1));
    frame.publish_segment();
    frame.commit().unwrap();

    for budget in [0, 1] {
        let expected = reference.step(&["later".into()], vec![], meter(budget)).unwrap();
        let mut ledger = meter(budget);
        let mut frame = session.begin(1, vec![], &mut ledger).unwrap();
        let total = Place { root: Root::Resource(frame.symbol("total")), path: vec![] };
        assert_eq!(frame.world().load_place_word(&total).unwrap(), 0);
        let MixedOutcome::Returned(value) = frame.start_task(&queue[0]).unwrap().unwrap() else { panic!("任务意外挂起") };
        assert_eq!(value, json!(7));
        frame.publish_segment();
        match (frame.enter(&later, vec![], None).unwrap(), expected) {
            (Err(actual), Err(expected)) => {
                assert_eq!((actual.kind, actual.frame, actual.segment, actual.site),
                    (expected.kind, expected.frame, expected.segment, expected.site));
                assert!(frame.commit().is_err());
                assert_eq!(reference.frame, 1);
                assert_eq!(reference.world.read(&RefPlace { root: RefRoot::Resource("total".into()), path: vec![] }).unwrap(), json!(0));
                assert_eq!(queue.len(), 1);
            }
            (Ok(MixedOutcome::Returned(_)), Ok(2)) => {
                let expected = reference.world.read(&RefPlace { root: RefRoot::Resource("total".into()), path: vec![] }).unwrap();
                assert_eq!(expected, json!(7));
                assert_eq!(frame.world().load_place_word(&total).unwrap(), 7);
                frame.publish_segment();
                frame.commit().unwrap();
                queue.clear();
                assert_eq!(reference.task_count(), queue.len());
            }
            _ => panic!("与裁判的帧结果不一致"),
        }
    }

    assert_eq!(reference.step(&["later".into()], vec![], meter(1)).unwrap().unwrap(), 1);
    assert_eq!(reference.world.read(&RefPlace { root: RefRoot::Resource("total".into()), path: vec![] }).unwrap(), json!(7));
    let mut ledger = meter(1);
    let mut frame = session.begin(2, vec![], &mut ledger).unwrap();
    let total = Place { root: Root::Resource(frame.symbol("total")), path: vec![] };
    assert!(matches!(frame.enter(&later, vec![], None).unwrap().unwrap(), MixedOutcome::Returned(_)));
    assert_eq!(frame.world().load_place_word(&total).unwrap(), 7);
    frame.publish_segment();
    frame.commit().unwrap();
}

#[test]
fn native_region_shares_slots_ledgers_and_rollback() {
    use faux_runtime::{RegionContext, Step};
    use std::ffi::c_void;

    #[repr(C)]
    struct Page { stamps: *const u64, words: *mut u64, before: *mut u64, stride: usize }
    #[repr(C)]
    struct Field { page: usize, number: u64, component: u32, offset: usize }
    #[repr(C)]
    struct Context {
        pages: *const Page, fields: *const Field, count: usize,
        dirty: *mut u64, budget: *mut u64, fuel: *mut u64, rows: *const u32, births: usize,
    }
    extern "C" fn run(context: *const RegionContext, data: *mut c_void) -> u32 {
        // 区域 ABI v1；测试只访问本次同步借用的一页、一个绑定和两个账本。
        unsafe {
            let context = &*context.cast::<Context>();
            let &(born, component, stamp) = &*data.cast::<(u64, u32, u64)>();
            let field = &*context.fields;
            let page = &*context.pages.add(field.page);
            let row = *context.rows.add(born as usize - 1) as usize;
            if context.count != 1 || born as usize > context.births || field.component != component
                || field.number != (row / 64) as u64 || *page.stamps.add(row % 64) != stamp
            { return 90; }
            if *context.dirty & 1 == 0 {
                std::ptr::copy_nonoverlapping(page.words, page.before, 64 * page.stride);
                *context.dirty |= 1;
            }
            *page.words.add((row % 64) * page.stride + field.offset) = 37;
            *context.budget -= 2;
            *context.fuel -= 1;
        }
        17
    }
    let code = compile_text(r#"
{"session":"region","entry":"main","layouts":{"i32":"I32","bool":"Bool","Record":{"Record":{"same":"i32"}},"Enum":{"Sum":{"same":"i32"}},"Id":{"RegistryId":["same"]}},"resources":{"same":["Id","same"]},"components":{"same":"Record"},"installed":[[131,"same",{"same":12}]],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["result",0]
main:1 - Return "result"
region load {"signature":{"params":[["p",{"Inout":"i32"}]],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
load:0 ! Read ["result","p"]
load:1 - Return "result"
"#).unwrap();
    let load = Rc::new(RefCell::new(None));
    let nested = load.clone();
    let mut session = code.mixed_session_with_ids(&SessionPlan { session: "region".into(), entries: vec![
        (key("main", Meter::Base), Binding::Signed("region".into())),
    ] }, |_, ids| {
        for domain in [&ids.components, &ids.resources, &ids.fields, &ids.variants, &ids.entries] {
            assert_eq!(domain.resolve("same"), Some(0));
        }
        let component = ids.components.resolve("same").unwrap();
        let field = ids.fields.resolve("same").unwrap();
        let nested = nested.clone();
        Some(Rc::new(move |ctx, _| {
            let (span, page, mut root, place) = {
                let world = ctx.world();
                let root = world.component(131, "same").unwrap();
                let Root::Component(born, kind, stamp) = root.root else { unreachable!() };
                let slot = world.entity_slot(131).unwrap();
                assert_ne!(131 / 64, slot.slot / 64);
                assert_eq!(slot.generation, born);
                (world.link_field_span(component, &[field]).unwrap(), u64::from(slot.slot / 64),
                    (born, kind, stamp), world.project(&root, Step::Field(field)).unwrap())
            };
            assert_eq!(ctx.with_region(&[(&span, page)], run, std::ptr::from_mut(&mut root).cast()), Ok(17));
            assert_eq!({ let (budget, fuel) = ctx.meter(); (*budget, *fuel) }, (7, 5));
            let result = ctx.enter(nested.borrow().as_ref().unwrap(), vec![MixedArgument::Place(place)]).unwrap()?;
            assert!(matches!(result, MixedVmOutcome::Returned(value) if value == json!(37)));
            Err(ctx.failure(Fault::Abandoned, site("main:0")))
        }))
    }).unwrap();
    *load.borrow_mut() = Some(session.link("load").unwrap());
    let entry = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 9, fuel: 6 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(matches!(frame.enter(&entry, vec![], None).unwrap(), Err(failure) if failure.site == site("main:0")));
    assert!(frame.commit().is_err());
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let world = frame.world();
    let root = world.component(131, "same").unwrap();
    let field = world.project(&root, Step::Field(0)).unwrap();
    assert_eq!(world.load_place_word(&field), Ok(12));
    assert_eq!(world.load_place_word(&Place { root: Root::Resource(0), path: vec![] }), Ok(0));
}

#[test]
fn shared_aggregate_edits_and_witnesses_rollback() {
    use faux_runtime::{Edit, Key, Step, Value};

    let code = compile_text(r#"
{"session":"aggregates","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ints":{"Array":"i32"},"Table":{"Map":"i32"},"Choice":{"Sum":{"some":"i32","none":"i32"}},"Data":{"Record":{"items":"Ints","keys":"Table","choice":"Choice"}}},"resources":{"data":["Data",{"items":[4],"keys":{"3":7},"choice":{"some":8}}]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
zero:0 - Int ["result",0]
return:0 - Return "result"
region load {"signature":{"params":[["position",{"Inout":"i32"}]],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
load:0 ! Read ["result","position"]
done:0 - Return "result"
"#).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link("load").unwrap();
    let mut meter = FrameMeter { budget: 20, fuel: 20 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let root = Place { root: Root::Resource(frame.symbol("data")), path: vec![] };
    let (items_id, keys_id, choice_id, some, none) = (
        frame.runtime_ids().fields.resolve("items").unwrap(),
        frame.runtime_ids().fields.resolve("keys").unwrap(),
        frame.runtime_ids().fields.resolve("choice").unwrap(),
        frame.runtime_ids().variants.resolve("some").unwrap(),
        frame.runtime_ids().variants.resolve("none").unwrap(),
    );
    let key = Key::Int(3);
    let (initial, element, payload, mapped) = {
        let mut world = frame.world();
        let initial = world.read(&root).unwrap();
        let items = world.project(&root, Step::Field(items_id)).unwrap();
        let keys = world.project(&root, Step::Field(keys_id)).unwrap();
        let choice = world.project(&root, Step::Field(choice_id)).unwrap();
        let element = world.project(&items, Step::Index(0)).unwrap();
        let payload = world.project(&choice, Step::Case(some)).unwrap();
        let mapped = world.project(&keys, Step::Key(key.clone())).unwrap();
        world.array_push(&items, Value::Word(9)).unwrap();
        assert_eq!(world.array_pop(&items), Ok(Some(Value::Word(9))));
        world.edit(&items, &Edit::Erase(0)).unwrap();
        world.edit(&items, &Edit::Insert(0, Value::Word(10))).unwrap();
        assert_eq!(world.edit(&keys, &Edit::Remove(key.clone())), Ok(Some(Value::Word(7))));
        world.edit(&keys, &Edit::Put(key, Value::Word(11))).unwrap();
        world.edit(&choice, &Edit::Write(Value::Case(none, Box::new(Value::Word(0))))).unwrap();
        for stale in [&element, &payload, &mapped] {
            assert_eq!(world.read(stale), Err(faux_runtime::Fault::InvalidLocation));
        }
        let changed = world.read(&root).unwrap();
        world.edit(&root, &Edit::Write(changed)).unwrap();
        (initial, element, payload, mapped)
    };
    let failure = frame.enter(&entry, vec![MixedArgument::Place(element.clone())], None).unwrap().err().unwrap();
    assert_eq!(failure.kind, Fault::InvalidLocation);
    frame.rollback();
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let world = frame.world();
    assert_eq!(world.read(&root), Ok(initial));
    for (place, word) in [(element, 4), (payload, 8), (mapped, 7)] {
        assert_eq!(world.read(&place), Ok(Value::Word(word)));
    }
}

fn key(region: &str, meter: Meter) -> EntryKey {
    EntryKey { region: region.into(), instance: vec![], domain: Domain::Sim, meter, kind: EntryKind::Call }
}

#[test]
fn an_internal_call_uses_the_published_domain_and_inherited_meter() {
    let code = compile_text(r#"
{"session":"domains","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":"patch","lower":null}
main:0 ! Call ["v","child",{}]
main:3 - Return "v"
region child {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
child:0 - Int ["v",0]
child:1 - Return "v"
"#).unwrap();
    let view = |meter| EntryKey { domain: Domain::View, ..key("child", meter) };
    let plan = SessionPlan { session: "domains".into(), entries: vec![
        (view(Meter::Base), Binding::Signed("plain".into())),
        (view(Meter::Inherited), Binding::Signed("inherited".into())),
    ] };
    let mut session = code.mixed_session_with_backend(&plan, |binding| {
        let inherited = matches!(binding, Binding::Signed(name) if name == "inherited");
        Some(Rc::new(move |ctx, _| {
            assert!(inherited && ctx.metered());
            Ok(MixedNativeOutcome::Returned(json!(43)))
        }))
    }).unwrap();
    let entry = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    faux_vm::count::start();
    assert!(matches!(frame.enter_root(&entry).unwrap().unwrap(), MixedOutcome::Returned(n) if n == 43));
    let stats = faux_vm::count::take();
    if faux_vm::count::ENABLED {
        assert_eq!(stats.bridges.len(), 1);
        let edge = &stats.bridges[0];
        assert_eq!((edge.calls, edge.key.words), (1, None));
        assert_eq!(edge.key.site, Some(site("main:2")));
    }
    frame.commit().unwrap();
    assert_eq!((meter.budget, meter.fuel), (7, 7));
}

#[test]
fn word_entry_uses_the_callers_registers_and_original_ledger() {
    let program = r#"
{"session":"words","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"},"y":{"Value":"i32"}},"owner":"patch","lower":null}
main:0 - Int ["x",-7]
main:1 - Int ["y",3]
main:2 ! Call ["x","child",{"a":"x","z":"y"}]
main:5 - Return "x"
region child {"signature":{"params":[["z",{"Value":"i32"}],["a",{"Value":"i32"}]],"result":"i32"},"slots":{},"owner":null,"lower":null}
child:0 - Return "a"
"#.parse().unwrap();
    let plan = SessionPlan { session: "words".into(), entries: vec![
        (key("child", Meter::Base), Binding::Signed("base".into())),
        (key("child", Meter::Inherited), Binding::Signed("owned".into())),
    ] };
    let (optimized, report) = faux_vm::compile_optimized(&program, faux_vm::Passes::NONE, Default::default()).unwrap();
    assert!(report.optimized.iter().any(|name| name == "main"));
    for code in [faux_vm::compile(&program).unwrap(), optimized] {
        let mut session = code.mixed_session_with_words(&plan, |binding, _| {
            let inherited = matches!(binding, Binding::Signed(name) if name == "owned");
            Some((Rc::new(|_, _| panic!("不应经过逻辑值入口")), Some(Rc::new(move |ctx, words| {
                assert!(inherited && ctx.metered());
                let mut args = [0; 2];
                words.params(&mut args);
                assert_eq!(args, [3, -7i64 as u64]);
                let total = Place { root: Root::Resource(ctx.symbol("total")), path: vec![] };
                ctx.world().store_place_word(&total, 3).unwrap();
                if *ctx.meter().0 == 0 {
                    return Err(ctx.failure(Fault::Abandoned, site("child:0")));
                }
                words.finish(&args[1..]);
                Ok(())
            }))))
        }).unwrap();
        let main = session.link("main").unwrap();
        for (budget, fuel, expected) in [
            (0, 0, Some((Fault::Abandoned, "main:3"))),
            (1, 0, Some((Fault::FuelExhausted, "main:3"))),
            (1, 1, Some((Fault::Abandoned, "child:0"))),
            (2, 1, None),
        ] {
            let mut meter = FrameMeter { budget, fuel };
            let mut frame = session.begin(7, vec![], &mut meter).unwrap();
            faux_vm::count::start();
            match (frame.enter_root(&main).unwrap(), expected) {
                (Err(err), Some((kind, at))) => {
                    assert_eq!((err.kind, err.frame, err.site), (kind, 7, site(at)));
                    assert!(frame.commit().is_err());
                    assert_eq!(session.snapshot().resources["total"], 0);
                }
                (Ok(MixedOutcome::Returned(value)), None) => {
                    assert_eq!(value, -7);
                    frame.commit().unwrap();
                    assert_eq!(session.snapshot().resources["total"], 3);
                }
                _ => panic!("调用结果与账本边界不符"),
            }
            let stats = faux_vm::count::take();
            if faux_vm::count::ENABLED {
                // 未拆分的 Enter 与优化后的 Invoke 都指向实际进入阶段。
                let entered = budget > 0 && fuel > 0;
                assert_eq!(stats.vm_to_native, u64::from(entered));
                assert_eq!(stats.bridges.len(), usize::from(entered));
                if entered {
                    let edge = &stats.bridges[0];
                    assert_eq!((edge.calls, edge.key.words), (1, Some((2, 1))));
                    assert_eq!(edge.key.site, Some(site("main:4")));
                }
            }
            assert_eq!((meter.budget, meter.fuel), (budget.saturating_sub(1), 0));
        }
    }
}

#[test]
fn word_calls_retry_from_the_same_reentrant_continuation() {
    let program = r#"
{"session":"words.resume","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["x",4]
main:1 ! Call ["x","relay",{"x":"x"}]
main:4 - Return "x"
region relay {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{},"owner":"patch","lower":null}
relay:0 - Yield
relay:1 ! Call ["x","step",{"x":"x"}]
relay:4 ! Call ["x","step",{"x":"x"}]
relay:7 - Return "x"
region step {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
step:0 - Int ["one",1]
step:1 ! Add ["x","x","one"]
step:2 - Resource ["p","total"]
step:3 ! Write ["p","x"]
step:4 - Return "x"
"#.parse().unwrap();
    let plan = SessionPlan { session: "words.resume".into(), entries: vec![
        (key("relay", Meter::Base), Binding::Signed("wrapper".into())),
        (key("relay", Meter::Inherited), Binding::CheckedCode("relay".into())),
        (key("step", Meter::Base), Binding::Signed("increment".into())),
    ] };
    let (optimized, _) = faux_vm::compile_optimized(&program, faux_vm::Passes::NONE, Default::default()).unwrap();
    for code in [faux_vm::compile(&program).unwrap(), optimized] {
        // 基础入口经原生包装重入同一函数；沿袭入口由 VM 执行，挂起后再调两次字入口。
        let relay = Rc::new(RefCell::new(None));
        let nested = relay.clone();
        let wrapper: MixedNative = Rc::new(move |ctx, args| {
            assert!(ctx.metered());
            let MixedVmOutcome::Suspended(saved) = ctx.enter(nested.borrow().as_ref().unwrap(), args).unwrap()? else {
                panic!("重入的解释帧应挂起")
            };
            Ok(MixedNativeOutcome::Suspended(Rc::new(move |ctx| {
                let MixedVmOutcome::Returned(value) = ctx.resume(&saved).unwrap()? else { panic!("恢复后应返回") };
                Ok(MixedNativeOutcome::Returned(value))
            })))
        });
        let mut session = code.mixed_session_with_words(&plan, |binding, _| {
            if matches!(binding, Binding::Signed(name) if name == "wrapper") {
                return Some((wrapper.clone(), Some(Rc::new(|_, _| panic!("可挂起入口不能借用字窗口")))));
            }
            Some((Rc::new(|_, _| panic!("同步调用应走字入口")), Some(Rc::new(|ctx, words| {
                assert!(ctx.metered());
                let mut x = [0];
                words.params(&mut x);
                x[0] += 1;
                let total = Place { root: Root::Resource(ctx.symbol("total")), path: vec![] };
                ctx.world().store_place_word(&total, x[0]).unwrap();
                words.finish(&x);
                Ok(())
            }))))
        }).unwrap();
        *relay.borrow_mut() = Some(session.link("relay").unwrap());
        let main = session.link("main").unwrap();
        let mut meter = FrameMeter { budget: 1, fuel: 0 };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        let MixedOutcome::Suspended(saved) = frame.enter_root(&main).unwrap().unwrap() else { panic!("应挂起") };
        frame.commit().unwrap();
        for (fuel, succeeds) in [(1, false), (2, true)] {
            let mut meter = FrameMeter { budget: 2, fuel };
            let mut frame = session.begin(1, vec![], &mut meter).unwrap();
            frame.publish_segment();
            match frame.resume(&saved).unwrap() {
                Err(err) if !succeeds => {
                    assert_eq!((err.kind, err.frame, err.segment, err.site), (Fault::FuelExhausted, 1, 1, site("relay:5")));
                    assert!(frame.commit().is_err());
                    assert_eq!(session.snapshot().resources["total"], 0);
                }
                Ok(MixedOutcome::Returned(value)) if succeeds => {
                    assert_eq!(value, 6);
                    frame.commit().unwrap();
                    assert_eq!(session.snapshot().resources["total"], 6);
                }
                _ => panic!("重试没有从原来的字窗口恢复"),
            }
            assert_eq!((meter.budget, meter.fuel), (0, 0));
        }
    }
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
fn native_region_structure_shares_the_entity_directory() {
    let code = compile_text(r#"
{"session":"mixed_region_world","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}}},"resources":{},"components":{"count":"i32"},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"},"query":{"QueryCursor":[[["count","Read"]],false]},"row":{"ReadOnly":"i32"}},"owner":null,"lower":null}
entry:0 ! Call ["out","create",{}]
open:0 - OpenQuery ["query",[["count","Read"]],false]
row:0 - AdvanceQuery ["query",[null,"row"],"end:0"]
read:0 ! Read ["out","row"]
end:0 - Return "out"
region create {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
create:0 - Int ["x",0]
create:1 - Return "x"
"#.trim()).unwrap();
    let plan = SessionPlan { session: "mixed_region_world".into(), entries: vec![(key("create", Meter::Base), Binding::Bridge("create_native".into()))] };
    let created = Rc::new(std::cell::Cell::new(0));
    let entity = created.clone();
    let create: MixedNative = Rc::new(move |ctx, _| {
        assert!(ctx.direct_entities());
        // 区域借走世界数据期间，结构修改经目录视图并作用在同一份世界上。
        ctx.with_native_region(|fast, entities, _, _| {
            let first = entities.spawn(fast).unwrap();
            let second = entities.spawn(fast).unwrap();
            entities.attach(fast, first, "count", &json!(21)).unwrap();
            entities.attach(fast, first, "count", &json!(42)).unwrap();
            entities.attach(fast, second, "count", &json!(7)).unwrap();
            entities.destroy(fast, second);
            assert_eq!(entities.attach(fast, second, "count", &json!(1)), Err(Fault::InvalidLocation));
            assert!(entities.direct());
            entity.set(first);
        });
        Ok(MixedNativeOutcome::Returned(json!(0)))
    });
    let mut session = code.mixed_session_with_backend(&plan, |_| Some(create.clone())).unwrap();
    let main = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 16, fuel: 16 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Returned(value) = frame.enter(&main, vec![], None).unwrap().unwrap() else { panic!("解释入口应返回") };
    assert_eq!(value, json!(42));
    let id = created.get();
    assert!(frame.world().component(id, "count").is_ok());
    assert!(frame.world().component(id + 1, "count").is_err());
    frame.rollback();
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(frame.world().component(id, "count").is_err());
    assert_eq!(frame.world().spawn(), Ok(id));
}

#[test]
fn mod_identities_numbered_after_the_base_segment() {
    // 模组新增的 added、aura、bonus、calm 按名字都排在本体身份之前，分段编号下却接在本体段之后。
    let mut code = compile_text(r#"
{"session":"layered","entry":"main","layouts":{"i32":"I32","bool":"Bool","Cell":{"Record":{"bonus":"i32","x":"i32"}},"Mood":{"Sum":{"calm":"i32","idle":"i32"}}},"resources":{"added":["i32",5],"mood":["Mood",{"calm":6}],"total":["Cell",{"bonus":4,"x":3}]},"components":{"aura":"i32","cell":"Cell"},"installed":[[1,"aura",7],[1,"cell",{"bonus":2,"x":1}]],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"total":{"Inout":"Cell"},"x":{"Inout":"i32"},"bonus":{"Inout":"i32"},"added":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"c":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["total","total"]
main:1 ! Field ["x","total","x"]
main:2 ! Field ["bonus","total","bonus"]
main:3 - Resource ["added","added"]
main:4 ! Read ["a","x"]
main:5 ! Read ["b","bonus"]
main:6 ! Read ["c","added"]
main:7 ! Add ["a","a","b"]
main:8 ! Add ["a","a","c"]
main:9 ! Write ["x","a"]
main:10 - Return "a"
"#.trim()).unwrap();
    let names = |items: &[&str]| items.iter().map(|item| item.to_string()).collect();
    code.set_base_ids(faux_runtime::RuntimeIds {
        components: names(&["cell"]), resources: names(&["mood", "total"]), fields: names(&["x"]),
        variants: names(&["idle"]), entries: names(&[]),
    });
    let mut session = code.mixed_session();
    let ids = session.runtime_ids();
    assert_eq!((ids.resources.resolve("total"), ids.resources.resolve("added")), (Some(1), Some(2)));
    assert_eq!((ids.components.resolve("cell"), ids.components.resolve("aura")), (Some(0), Some(1)));
    assert_eq!((ids.fields.resolve("x"), ids.fields.resolve("bonus")), (Some(0), Some(1)));
    assert_eq!((ids.variants.resolve("idle"), ids.variants.resolve("calm")), (Some(0), Some(1)));
    let main = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 20, fuel: 20 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let MixedOutcome::Returned(value) = frame.enter(&main, vec![], None).unwrap().unwrap() else { panic!("解释入口应返回") };
    assert_eq!(value, json!(12));
    frame.commit().unwrap();
    let snapshot = session.snapshot();
    assert_eq!(snapshot.resources["total"], json!({"bonus": 4, "x": 12}));
    assert_eq!(snapshot.resources["added"], json!(5));
    assert_eq!(snapshot.resources["mood"], json!({"calm": 6}));
    assert_eq!(snapshot.entities[&1]["cell"], json!({"bonus": 2, "x": 1}));
    assert_eq!(snapshot.entities[&1]["aura"], json!(7));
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

#[test]
fn a_synchronous_slot_cannot_redirect_to_a_suspending_body() {
    let program = format!("{}\n{}", include_str!("../../exec/samples/default.exec"), r#"
region pause {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
pause:0 - Yield
pause:1 - Int ["v",42]
pause:2 - Return "v"
"#);
    let code = compile_text(&program).unwrap();
    for meter in [Meter::Base, Meter::Inherited] {
        for domain in [Domain::Sim, Domain::View] {
            let slot = EntryKey { domain, ..key("effect", meter.clone()) };
            let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
                (slot, Binding::CheckedCode("pause".into())),
            ] };
            let error = code.mixed_session_with_backend(&plan, |_| None).err().expect("同步计划不能接受可挂起目标");
            assert!(error.contains("effect") && error.contains("pause"), "{error}");
        }
    }
}

#[test]
fn a_broken_native_return_contract_faults_and_rolls_back_before_publishing() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("effect", Meter::Base), Binding::Signed("host".into())),
    ] };
    for suspend in [true, false] {
        let mut session = code.mixed_session_with_backend(&plan, |_| Some(Rc::new(move |ctx, _| {
            let count = Place { root: Root::Resource(ctx.symbol("count")), path: vec![] };
            ctx.world().store_place_word(&count, 19).unwrap();
            Ok(if suspend {
                MixedNativeOutcome::Suspended(Rc::new(|_| panic!("同步调用不能恢复")))
            } else {
                MixedNativeOutcome::Returned(json!(true))
            })
        }))).unwrap();
        let entry = session.link("main").unwrap();
        let mut meter = FrameMeter { budget: 8, fuel: 4 };
        let mut frame = session.begin(3, vec![], &mut meter).unwrap();
        frame.publish_segment();
        let Err(fault) = frame.enter_root(&entry).unwrap() else { panic!("错误的宿主返回没有中止工作") };
        assert_eq!((fault.kind, fault.frame, fault.segment, fault.site), (Fault::HostError, 3, 1, site("effect:0")));
        assert!(frame.commit().is_err());
        assert_eq!(session.snapshot().resources["count"], 0);
    }
}

#[test]
fn a_native_region_cannot_reuse_the_call_target_of_another_session() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let stale = Rc::new(code.mixed_session().link_code("echo").unwrap());
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("main", Meter::Base), Binding::Signed("host".into())),
    ] };
    for words in [true, false] {
        let mut session = code.mixed_session_with_backend(&plan, |_| {
            let stale = stale.clone();
            Some(Rc::new(move |ctx, _| {
                let count = Place { root: Root::Resource(ctx.symbol("count")), path: vec![] };
                ctx.world().store_place_word(&count, 19).unwrap();
                let mut result = [0];
                if words {
                    ctx.region().interpret_words(&stale, false, &[5], &mut result)?;
                } else {
                    let input = faux_vm::MixedCodeArg::Words(&[5]);
                    ctx.region().interpret(&stale, false, std::iter::once(input), &mut result)?;
                }
                Ok(MixedNativeOutcome::Returned(json!(result[0])))
            }))
        }).unwrap();
        let entry = session.link("main").unwrap();
        let mut meter = FrameMeter { budget: 8, fuel: 4 };
        let mut frame = session.begin(3, vec![], &mut meter).unwrap();
        frame.publish_segment();
        faux_vm::count::start();
        let Err(fault) = frame.enter(&entry, vec![], None).unwrap() else { panic!("失效入口仍能进入新会话") };
        let stats = faux_vm::count::take();
        assert_eq!((fault.kind, fault.frame, fault.segment, fault.site), (Fault::HostError, 3, 1, site("echo:0")));
        assert_eq!((stats.native_to_vm, stats.ops), (0, 0));
        assert!(frame.commit().is_err());
        assert_eq!(session.snapshot().resources["count"], 0);
    }
}

#[test]
fn a_successful_native_word_call_must_fill_exactly_the_linked_output_window() {
    let program = include_str!("../../exec/samples/default.exec")
        .replace("body:0 - Yield\n", "")
        .replace("body.pause:0 - Yield\n", "");
    let code = compile_text(&program).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("effect", Meter::Base), Binding::Signed("host".into())),
    ] };
    for output in [None, Some(&[8, 9][..]), Some(&[][..]), Some(&[8][..])] {
        let mut session = code.mixed_session_with_words(&plan, |_, _| {
            Some((Rc::new(|_, _| panic!("调用应走字入口")), Some(Rc::new(move |ctx, words| {
                let count = Place { root: Root::Resource(ctx.symbol("count")), path: vec![] };
                ctx.world().store_place_word(&count, 19).unwrap();
                if let Some(bits) = output {
                    // 最后一例写了正确的返回值，但先读了错误宽度的参数。
                    if bits.len() == 1 { words.params(&mut [0]); }
                    words.finish(bits);
                }
                Ok(())
            }))))
        }).unwrap();
        let entry = session.link("main").unwrap();
        let mut meter = FrameMeter { budget: 8, fuel: 4 };
        let mut frame = session.begin(3, vec![], &mut meter).unwrap();
        frame.publish_segment();
        let Err(fault) = frame.enter_root(&entry).unwrap() else { panic!("错误返回窗口没有中止工作") };
        assert_eq!((fault.kind, fault.frame, fault.segment, fault.site), (Fault::HostError, 3, 1, site("effect:0")));
        assert!(frame.commit().is_err());
        assert_eq!(session.snapshot().resources["count"], 0);
    }
}

#[test]
fn work_local_handles_stay_inside_synchronous_calls_even_when_the_value_is_empty() {
    let code = compile_text(r#"
{"session":"handle","entry":"main","layouts":{"i32":"I32","bool":"Bool","snap":"Snapshot","items":{"Array":"snap"},"maybe":{"Sum":{"none":"i32","some":"snap"}},"ticket":"SaveTicket"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"old":{"Value":"snap"}}}
main:0 ! Call ["old","capture",{}]
main:3 - Int ["n",4]
main:4 - Return "n"
region capture {"signature":{"params":[],"result":"snap"},"slots":{"s":{"Value":"snap"}}}
capture:0 ! Snapshot "s"
capture:1 - Return "s"
region grouped {"signature":{"params":[["x",{"Value":"items"}]],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
grouped:0 - Int ["n",7]
grouped:1 - Return "n"
region alt {"signature":{"params":[["x",{"Value":"maybe"}]],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
alt:0 - Int ["n",7]
alt:1 - Return "n"
"#).unwrap();
    let mut session = code.mixed_session();
    let main = session.link("main").unwrap();
    let capture = session.link("capture").unwrap();
    let grouped = session.link("grouped").unwrap();
    let alt = session.link("alt").unwrap();
    // 旧定时器指向的函数也可能改过返回值或只在空集合内携带快照。
    for (func, args) in [
        ("capture", vec![]),
        ("grouped", vec![faux_vm::save::EncodedValue::Array { r#gen: 0, items: vec![] }]),
    ] {
        let timer = faux_vm::save::SavedTimer { due_frame: 2, func: func.into(), args, metered: false };
        assert!(session.decode_timer(&timer).is_err(), "{func}");
        let mut saved = session.export_save(0, &[]).unwrap();
        saved.timers.push(timer);
        let error = session.import_save(&saved).unwrap_err();
        assert!(error.contains("快照"), "{error}");
    }
    let mut meter = FrameMeter { budget:8, fuel:8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(frame.enter_root(&capture).is_err());
    assert!(frame.enter_values(&capture, &[], None).is_err());
    let activation = frame.open_activation();
    for (entry, layout, value) in [(&grouped, "items", json!([])), (&alt, "maybe", json!({"none":3}))] {
        assert!(frame.local(activation, layout, &value).is_err());
        assert!(frame.enter(entry, vec![MixedArgument::Value(value.clone())], None).is_err());
        assert!(frame.enter_values(entry, std::slice::from_ref(&value), None).is_err());
        let call = MixedCall { disjoint:site("a:0"), charge:site("a:1"), meter_owner:None };
        assert!(frame.call(entry, vec![MixedArgument::Value(value)], call).is_err());
    }
    assert!(frame.local(activation, "ticket", &json!("forged")).is_err());
    assert_eq!(frame.meter().budget, 8);
    assert!(matches!(frame.enter_root(&main).unwrap().unwrap(), MixedOutcome::Returned(v) if v == 4));
    assert!(frame.local(activation, "snap", &json!(0)).is_err());
    frame.close_activation(activation);
    frame.commit().unwrap();
}

#[test]
fn deferred_native_recursion_returns_on_the_same_work_stack() {
    let program = format!("{}\n{}", include_str!("../../exec/samples/default.exec"), r#"
region relay {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{},"owner":null,"lower":null}
relay:0 ! Call ["value","echo",{"value":"value"}]
relay:3 - Return "value"
"#);
    let code = compile_text(&program).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("echo", Meter::Inherited), Binding::Signed("walk".into())),
    ] };
    for (callee, depth, crossings) in [("echo", 100_000, 0), ("relay", 10_000, 10_000)] {
        let target = Rc::new(std::cell::OnceCell::new());
        let child = target.clone();
        let walk: MixedNative = Rc::new(move |ctx, args| {
            assert!(ctx.metered());
            let [MixedArgument::Value(n)] = args.as_slice() else { panic!() };
            let n = n.as_u64().unwrap();
            if n == 0 { return Ok(MixedNativeOutcome::Returned(json!(0))); }
            let activation = ctx.activation();
            let (budget, fuel) = ctx.meter();
            *budget -= 1;
            *fuel -= 1;
            Ok(ctx.defer_call(child.get().unwrap(), vec![MixedArgument::Value(json!(n - 1))], false, Rc::new(move |ctx, value| {
                assert!(ctx.metered());
                assert_eq!(ctx.activation(), activation);
                assert_eq!(value, n - 1);
                Ok(MixedNativeOutcome::Returned(json!(n)))
            })).unwrap())
        });
        let mut session = code.mixed_session_with_backend(&plan, |_| Some(walk.clone())).unwrap();
        target.set(session.link(callee).unwrap()).ok().unwrap();
        let entry = session.link("echo").unwrap();
        let owner = session.link("old").unwrap();
        let mut meter = FrameMeter { budget: depth + crossings, fuel: depth + crossings };
        let mut frame = session.begin(9, vec![], &mut meter).unwrap();
        faux_vm::count::start();
        let result = frame.enter(&entry, vec![MixedArgument::Value(json!(depth))], Some(&owner)).unwrap().unwrap();
        let stats = faux_vm::count::take();
        assert!(matches!(result, MixedOutcome::Returned(value) if value == depth));
        if faux_vm::count::ENABLED {
            assert_eq!((stats.native_to_vm, stats.vm_to_native), (crossings, crossings));
            assert_eq!(stats.native_calls, depth + 1);
            assert_eq!(stats.ops, crossings * 2);
            assert_eq!(stats.bridges.iter().map(|edge| edge.calls).sum::<u64>(), crossings);
        }
        frame.commit().unwrap();
        assert_eq!((meter.budget, meter.fuel), (0, 0));
    }
}

#[test]
fn deferred_next_keeps_the_activation_across_real_yields_and_retries() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("old", Meter::Base), Binding::Signed("wrapper".into())),
    ] };
    let other = code.mixed_session().link("body").unwrap();
    let targets = Rc::new(std::cell::OnceCell::new());
    let entries = targets.clone();
    let wrapper: MixedNative = Rc::new(move |ctx, args| {
        let (body, echo) = entries.get().unwrap();
        assert!(ctx.metered());
        let activation = ctx.activation();
        let local = ctx.local_place("i32", &json!(19)).unwrap();
        assert!(ctx.defer_call(&other, vec![], true, Rc::new(|_, _| panic!())).err().unwrap().contains("会话"));
        assert!(ctx.defer_call(echo, vec![], true, Rc::new(|_, _| panic!())).is_err());
        assert!(ctx.defer_call(body, vec![], true, Rc::new(|_, _| panic!())).is_err());
        Ok(ctx.defer_call(body, args, true, Rc::new(move |ctx, value| {
            assert_eq!(ctx.activation(), activation);
            assert!(ctx.metered());
            assert_eq!(ctx.take_local(&local, "i32"), Ok(json!(19)));
            let count = Place { root: Root::Resource(ctx.symbol("count")), path: vec![] };
            ctx.world().store_place_word(&count, value.as_u64().unwrap()).unwrap();
            Ok(MixedNativeOutcome::Returned(value))
        })).unwrap())
    });
    let mut session = code.mixed_session_with_backend(&plan, |_| Some(wrapper.clone())).unwrap();
    targets.set((session.link("body").unwrap(), session.link("echo").unwrap())).ok().unwrap();
    let entry = session.link("old").unwrap();
    let mut meter = FrameMeter { budget: 0, fuel: 0 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let args = [4, 2].map(|n| MixedArgument::Value(json!(n)));
    faux_vm::count::start();
    let MixedOutcome::Suspended(first) = frame.enter(&entry, args.into(), None).unwrap().unwrap() else { panic!() };
    let stats = faux_vm::count::take();
    if faux_vm::count::ENABLED { assert_eq!((stats.native_to_vm, stats.vm_to_native), (1, 0)); }
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    let path = session.continuation_path(&first).unwrap();
    let (parent, child) = path.split_once(" → ").unwrap();
    assert_eq!(parent.strip_prefix("old#").unwrap(), child.strip_prefix("body#").unwrap());

    let mut meter = FrameMeter { budget: 1, fuel: 0 };
    let mut frame = session.begin_segment(1, 7, vec![], &mut meter, None).unwrap();
    let Err(failure) = frame.resume(&first).unwrap() else { panic!() };
    assert_eq!((failure.kind, failure.site, failure.frame, failure.segment), (Fault::FuelExhausted, site("body.echo:1"), 1, 7));
    assert!(frame.commit().is_err());
    let mut meter = FrameMeter { budget: 1, fuel: 1 };
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(second) = frame.resume(&first).unwrap().unwrap() else { panic!() };
    frame.set_save_context(vec![], 1);
    frame.commit().unwrap();
    assert_eq!((meter.budget, meter.fuel), (0, 0));
    for commit in [false, true] {
        let mut frame = session.begin(2, vec![], &mut meter).unwrap();
        assert!(matches!(frame.resume(&second).unwrap().unwrap(), MixedOutcome::Returned(value) if value == 6));
        if commit { frame.commit().unwrap(); } else { frame.rollback(); }
        assert_eq!(session.snapshot().resources["count"], if commit { 6 } else { 0 });
    }
}

#[test]
fn deferred_calls_require_the_child_prepared_by_this_activation() {
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("effect", Meter::Base), Binding::Signed("wrong".into())),
    ] };
    for ignore_child in [false, true] {
        let targets = Rc::new(std::cell::OnceCell::new());
        let entries = targets.clone();
        let wrong: MixedNative = Rc::new(move |ctx, _| {
            let (body, echo) = entries.get().unwrap();
            let args = [1, 2].map(|n| MixedArgument::Value(json!(n)));
            assert!(ctx.defer_call(body, args.into(), false, Rc::new(|_, _| panic!())).is_err());
            if ignore_child {
                let args = || vec![MixedArgument::Value(json!(1))];
                let _ = ctx.defer_call(echo, args(), false, Rc::new(|_, _| panic!())).unwrap();
                assert!(ctx.defer_call(echo, args(), false, Rc::new(|_, _| panic!())).is_err());
                Ok(MixedNativeOutcome::Returned(json!(1)))
            } else {
                Ok(MixedNativeOutcome::Call(Rc::new(|_, _| panic!())))
            }
        });
        let mut session = code.mixed_session_with_backend(&plan, |_| Some(wrong.clone())).unwrap();
        targets.set((session.link("body").unwrap(), session.link("echo").unwrap())).ok().unwrap();
        let entry = session.link("effect").unwrap();
        let mut meter = FrameMeter { budget: 0, fuel: 0 };
        let mut frame = session.begin(3, vec![], &mut meter).unwrap();
        faux_vm::count::start();
        let Err(failure) = frame.enter_root(&entry).unwrap() else { panic!() };
        assert_eq!(faux_vm::count::take().native_to_vm, 0);
        assert_eq!((failure.kind, failure.site), (Fault::HostError, site("effect:0")));
        assert!(frame.commit().is_err());
    }
}

#[cfg(feature = "count")]
#[test]
fn vm_entry_counts_the_deferred_work_until_it_returns_or_faults() {
    use std::cell::Cell;
    thread_local! { static ALLOCATIONS: Cell<u64> = const { Cell::new(0) }; }
    let code = compile_text(include_str!("../../exec/samples/default.exec")).unwrap();
    let plan = SessionPlan { session: "f.v2+old".into(), entries: vec![
        (key("effect", Meter::Base), Binding::Signed("first".into())),
        (key("echo", Meter::Base), Binding::Signed("second".into())),
        (key("old", Meter::Base), Binding::Signed("last".into())),
    ] };
    for fails in [false, true] {
        let target = Rc::new(std::cell::OnceCell::new());
        let entry = target.clone();
        let bridge = faux_vm::count::Bridge::link("effect", None, "echo", faux_vm::count::Direction::AotToJit, None);
        let first: MixedNative = Rc::new(move |ctx, _| {
            ALLOCATIONS.set(ALLOCATIONS.get() + 2);
            ctx.measure_child(&bridge);
            let args = vec![MixedArgument::Value(json!(1))];
            Ok(ctx.defer_call(entry.get().unwrap(), args, false, Rc::new(|_, result| {
                ALLOCATIONS.set(ALLOCATIONS.get() + 3);
                Ok(MixedNativeOutcome::Returned(result))
            })).unwrap())
        });
        let mut session = code.mixed_session_with_backend(&plan, |binding| match binding {
            Binding::Signed(name) if name == "first" => Some(first.clone()),
            Binding::Signed(name) if name == "second" => Some(Rc::new(move |ctx, _| {
                ALLOCATIONS.set(ALLOCATIONS.get() + 5);
                if fails { return Err(ctx.failure(Fault::HostError, site("echo:0"))); }
                Ok(MixedNativeOutcome::Returned(json!(1)))
            })),
            _ => Some(Rc::new(|_, _| Ok(MixedNativeOutcome::Returned(json!(4))))),
        }).unwrap();
        target.set(session.link("echo").unwrap()).ok().unwrap();
        let main = session.link("main").unwrap();
        let mut run = || {
            let mut meter = FrameMeter { budget: 2, fuel: 0 };
            let mut frame = session.begin(1, vec![], &mut meter).unwrap();
            assert_eq!(frame.enter_root(&main).unwrap().is_err(), fails);
            frame.rollback();
        };
        faux_vm::count::start();
        run();
        let stats = faux_vm::count::take();
        let rows = faux_vm::count::measure_requests(&stats.bridges, || ALLOCATIONS.get(), run).unwrap();
        assert_eq!(rows[0].key.target, "effect");
        assert_eq!(rows[0].requests, Some(if fails { 2 } else { 5 }));
        assert_eq!(rows[1].key.target, "echo");
        assert_eq!(rows[1].requests, Some(5));
    }
}
