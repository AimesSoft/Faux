use faux_exec::{
    abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan},
    ir::Program,
    model::Fault,
    reference::FrameMeter,
};
use faux_native::program::{
    lower, lower_static_with_ids, lower_table,
    region::{LinkedFields, field_image},
    run::{Bridge, Library, MixedTable, Session},
};
use faux_runtime::{Place, Root};
use faux_vm::{MixedArgument, MixedCall, MixedOutcome};
use serde_json::json;
use std::{cell::OnceCell, fs, process::Command, rc::Rc};

#[test]
fn native_task_replays_its_saved_value_and_place() {
    let program: Program = r#"
{"session":"park","entry":"setup","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region setup {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
setup.value:0 - Int ["n",37]
setup.start:0 ! Start ["worker",{"n":"n"}]
setup.return:0 - Return "n"
region worker {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"at":{"Inout":"i32"}},"owner":null,"lower":null}
worker.place:0 - Resource ["at","total"]
worker.yield:0 - Yield
worker.write:0 ! Write ["at","n"]
worker.return:0 - Return "n"
"#.trim().parse().unwrap();
    let roots = ["setup".into()];
    let sealed = faux_native::program::lower_shared(&program, &roots, true).unwrap();
    let image = lower_table(&program, &roots, &sealed).unwrap();
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-parked-task");
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("program.ll");
    let binary = directory.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&source, &image.ll).unwrap();
    let symbol = format!("region{}", image.symbols["worker"]);
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        for name in [&*symbol, "n6_region_load", "n6_region_store", "n6_region_read4"] {
            clang.arg("-Xlinker").arg(format!("/EXPORT:{name}"));
        }
    }
    assert!(clang.arg(&source).arg("-o").arg(&binary).status().unwrap().success());
    let plan = SessionPlan { session: "park".into(), entries: vec![(EntryKey {
        region: "worker".into(), instance: vec![], domain: Domain::Sim,
        meter: Meter::Base, kind: EntryKind::QueuedAction,
    }, Binding::Bridge(symbol))] };
    let table = MixedTable { program: &program, image: &image,
        library: Rc::new(unsafe { Library::open(&binary) }.unwrap()),
        sites: sealed.sites.into_iter().chain(image.sites.iter().cloned()).collect(),
    };
    let code = faux_vm::compile(&program).unwrap();
    let mut session = unsafe { table.session(&code, &plan) }.unwrap();
    let setup = session.link("setup").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    frame.enter_root(&setup).unwrap().unwrap();
    let task = frame.take_launches().pop().unwrap();
    frame.publish_segment();
    let MixedOutcome::Suspended(saved) = frame.start_task(&task).unwrap().unwrap() else { panic!("任务没有挂起") };
    frame.commit().unwrap();
    for commit in [false, true] {
        let mut frame = session.begin(1, vec![], &mut meter).unwrap();
        assert!(matches!(frame.resume(&saved).unwrap().unwrap(), MixedOutcome::Returned(value) if value == 37));
        if commit { frame.commit().unwrap(); } else { frame.rollback(); }
        assert_eq!(session.snapshot().resources["total"], if commit {37} else {0});
    }
}

#[test]
fn direct_image_requires_the_same_number_tables() {
    unsafe extern "C" fn unused_dispatch(
        _index: usize,
        _context: *mut std::ffi::c_void,
        _meter: *mut u64,
        _site: *mut u64,
        _bridge: Bridge,
        _result: *mut u64,
        _args: *const u64,
        _activation: *const u64,
        _metered: u64,
    ) -> u32 {
        unreachable!("装载测试不执行镜像")
    }

    let program: Program = SOURCE.parse().unwrap();
    let code = faux_vm::compile(&program).unwrap();
    let session = code.mixed_session();
    let ids = session.runtime_ids();
    let image = lower_static_with_ids(&program, &["main".into()], false, ids).unwrap();
    assert!(image.direct_ids().unwrap().shares_tables_with(ids));
    assert!(unsafe { Session::linked_with_ids(&program, &image, unused_dispatch, ids) }.is_ok());
    let other = faux_vm::compile(&program).unwrap();
    let other = other.mixed_session();
    assert_eq!(
        faux_native::program::numbered_ids(other.runtime_ids()),
        faux_native::program::numbered_ids(ids)
    );
    assert!(
        unsafe { Session::linked_with_ids(&program, &image, unused_dispatch, other.runtime_ids()) }
            .is_err()
    );
}

#[test]
fn paired_record_bridge_preserves_projection_sites() {
    let program: Program = r#"
{"session":"pair","entry":"main","layouts":{"i32":"I32","bool":"Bool","cell":{"Record":{"x":"i32","y":"i32"}},"reef":{"Record":{"cell":"cell"}}},"resources":{},"components":{"reef":"reef"},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["value",0]
main:1 - Return "value"
region pair {"signature":{"params":[["left",{"ReadOnly":"reef"}],["right",{"ReadOnly":"reef"}]],"result":"cell"},"slots":{"left_cell":{"ReadOnly":"cell"},"right_cell":{"ReadOnly":"cell"},"first":{"Value":"cell"},"second":{"Value":"cell"}},"owner":null,"lower":null}
left.field:0 ! Field ["left_cell","left","cell"]
left.read:0 ! Read ["first","left_cell"]
right.field:0 ! Field ["right_cell","right","cell"]
right.read:0 ! Read ["second","right_cell"]
pair:0 - Return "second"
region find {"signature":{"params":[],"result":"cell"},"slots":{"cursor":{"QueryCursor":[[["reef","Read"]],true]},"left":{"ReadOnly":"reef"},"right":{"ReadOnly":"reef"},"cell":{"Value":"cell"}},"owner":null,"lower":null}
find.open:0 - OpenQuery ["cursor",[["reef","Read"]],true]
find.advance:0 - AdvanceQuery ["cursor",[null,"left",null,"right"],"find.empty:0"]
find.call:0 ! Call ["cell","pair",{"left":"left","right":"right"}]
find.return:0 - Return "cell"
find.empty:0 ! Todo
"#.trim().parse().unwrap();
    let roots = ["pair".into(), "find".into()];
    let sealed = lower(&program, &roots).unwrap();
    let image = lower_table(&program, &roots, &sealed).unwrap();
    assert!(image.ll.contains("i64 -7,"));
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-read-pair");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("pair.ll");
    let binary = dir.join(format!("pair.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&source, &image.ll).unwrap();
    let symbol = format!("region{}", image.symbols["pair"]);
    let find_symbol = format!("region{}", image.symbols["find"]);
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        for name in [
            &symbol,
            &find_symbol,
            "n6_region_load",
            "n6_region_store",
            "n6_region_read4",
        ] {
            clang.arg("-Xlinker").arg(format!("/EXPORT:{name}"));
        }
    }
    assert!(
        clang
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    let plan = SessionPlan {
        session: "pair".into(),
        entries: vec![(
            EntryKey {
                region: "pair".into(),
                instance: vec![],
                domain: Domain::Sim,
                meter: Meter::Base,
                kind: EntryKind::Call,
            },
            Binding::Bridge(symbol),
        ), (
            EntryKey {
                region: "find".into(),
                instance: vec![],
                domain: Domain::Sim,
                meter: Meter::Base,
                kind: EntryKind::Root,
            },
            Binding::Bridge(find_symbol),
        )],
    };
    let table = MixedTable {
        program: &program,
        image: &image,
        library: Rc::new(unsafe { Library::open(&binary).unwrap() }),
        sites: sealed
            .sites
            .into_iter()
            .chain(image.sites.iter().cloned())
            .collect(),
    };
    let code = faux_vm::compile(&program).unwrap();
    let mut session = unsafe { table.session(&code, &plan) }.unwrap();
    let entry = session.link("pair").unwrap();
    let find = session.link("find").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let mut world = frame.world();
    let entities = (0..65).map(|_| world.spawn().unwrap()).collect::<Vec<_>>();
    let [left, right] = [entities[0], entities[64]];
    for (entity, x) in [(left, 7), (right, 11)] {
        world
            .attach(entity, "reef", &json!({"cell":{"x":x,"y":13}}))
            .unwrap();
    }
    let roots = [left, right].map(|entity| world.component(entity, "reef").unwrap());
    let args = || roots.iter().cloned().map(MixedArgument::Place).collect();
    let sites = || MixedCall {
        disjoint: "caller:0".parse().unwrap(),
        charge: "caller:1".parse().unwrap(),
        meter_owner: None,
    };
    assert!(
        matches!(frame.call(&entry, args(), sites()).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!({"x":11,"y":13}))
    );
    assert!(
        matches!(frame.enter_root(&find).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!({"x":11,"y":13}))
    );
    assert_eq!(frame.meter().budget, 6);
    frame.commit().unwrap();

    for (invalidate, expected) in [
        (vec![right], "right.field:0"),
        (vec![left, right], "left.field:0"),
    ] {
        let mut frame = session.begin(1, vec![], &mut meter).unwrap();
        let mut world = frame.world();
        for entity in invalidate {
            world.detach(entity, "reef").unwrap();
            world
                .attach(entity, "reef", &json!({"cell":{"x":0,"y":0}}))
                .unwrap();
        }
        let failure = frame.call(&entry, args(), sites()).unwrap().err().unwrap();
        assert_eq!(
            (failure.kind, failure.frame, failure.segment, failure.site),
            (Fault::InvalidLocation, 1, 0, expected.parse().unwrap())
        );
        frame.rollback();
    }
}

#[test]
fn generated_region_uses_reused_slot_and_shared_undo() {
    let code = faux_vm::compile_text(r#"
{"session":"region","entry":"main","layouts":{"i32":"I32","bool":"Bool","pair":{"Record":{"left":"i32","right":"i32"}}},"resources":{},"components":{"pair":"pair"},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Call ["value","access",{}]
main:3 - Return "value"
region access {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
access:0 - Int ["value",0]
access:1 - Return "value"
"#.trim()).unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-region-v1");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("fields.ll");
    let binary = dir.join(if cfg!(windows) {
        "fields.dll"
    } else {
        "fields.dylib"
    });
    fs::write(&source, field_image()).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        clang.args([
            "-Xlinker",
            "/EXPORT:n6_region_store",
            "-Xlinker",
            "/EXPORT:n6_region_read4",
            "-Xlinker",
            "/EXPORT:n6_region_load",
        ]);
    }
    assert!(
        clang
            .arg(source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    let library = unsafe { Library::open(&binary).unwrap() };
    let store: faux_runtime::RegionEntry =
        unsafe { std::mem::transmute(library.symbol("n6_region_store").unwrap()) };
    let load: faux_runtime::RegionEntry =
        unsafe { std::mem::transmute(library.symbol("n6_region_load").unwrap()) };
    let read4: faux_runtime::RegionEntry =
        unsafe { std::mem::transmute(library.symbol("n6_region_read4").unwrap()) };
    let entity = Rc::new(std::cell::Cell::new(0));
    let peer = Rc::new(std::cell::Cell::new(0));
    let target = entity.clone();
    let other = peer.clone();
    let spans = Rc::new(OnceCell::new());
    let linked = spans.clone();
    let plan = SessionPlan {
        session: "region".into(),
        entries: vec![(
            EntryKey {
                region: "access".into(),
                instance: vec![],
                domain: Domain::Sim,
                meter: Meter::Base,
                kind: EntryKind::Call,
            },
            Binding::Bridge("field".into()),
        )],
    };
    let binding = OnceCell::new();
    let mut session = code
        .mixed_session_with_ids(&plan, |_, ids| {
            binding
                .set((
                    ids.components.resolve("pair").unwrap(),
                    ids.fields.resolve("left").unwrap(),
                    ids.fields.resolve("right").unwrap(),
                ))
                .unwrap();
            let target = target.clone();
            let other = other.clone();
            let linked = linked.clone();
            Some(Rc::new(move |ctx, _| {
                let fields: &LinkedFields = linked.get().unwrap();
                let world = ctx.world();
                let entity = target.get();
                let page = u64::from(world.entity_slot(entity).unwrap().slot) / 64;
                assert_ne!(page, entity / 64);
                let place = world.component(entity, "pair").unwrap();
                let peer_slot = world.entity_slot(other.get()).unwrap().slot;
                assert_ne!(u64::from(peer_slot) / 64, page);
                let peer = world.component(other.get(), "pair").unwrap();
                let meter = |ctx: &mut faux_vm::MixedNativeContext<'_, '_>| {
                    let (budget, fuel) = ctx.meter();
                    (*budget, *fuel)
                };
                let before = meter(ctx);
                assert_eq!(
                    unsafe { fields.read4(ctx, [&place, &peer], read4) },
                    Ok(Ok([7, 11, 13, 17]))
                );
                let mut world = ctx.world();
                world.detach(other.get(), "pair").unwrap();
                world
                    .attach(other.get(), "pair", &json!({"left":19,"right":23}))
                    .unwrap();
                assert_eq!(
                    unsafe { fields.read4(ctx, [&place, &peer], read4) },
                    Ok(Err(2))
                );
                assert_eq!(meter(ctx), before);
                assert_eq!(fields.access(ctx, &place, 0, store, &mut 99), Ok(0));
                assert_eq!(fields.access(ctx, &place, 1, store, &mut 101), Ok(0));
                let mut value = 0;
                assert_eq!(fields.access(ctx, &place, 0, load, &mut value), Ok(0));
                assert_eq!(value, 99);
                let mut world = ctx.world();
                world.detach(entity, "pair").unwrap();
                world
                    .attach(entity, "pair", &json!({"left":43,"right":47}))
                    .unwrap();
                let current = world.component(entity, "pair").unwrap();
                assert_eq!(
                    unsafe { fields.read4(ctx, [&place, &peer], read4) },
                    Ok(Err(0))
                );
                assert_eq!(meter(ctx), before);
                assert_eq!(fields.access(ctx, &current, 0, load, &mut value), Ok(0));
                assert_eq!(value, 43);
                assert_eq!(fields.access(ctx, &place, 0, load, &mut value), Ok(1));
                Err(ctx.failure(Fault::InvalidLocation, "access:0".parse().unwrap()))
            }))
        })
        .unwrap();
    let (_, left, right) = binding.into_inner().unwrap();
    assert!(
        spans
            .set(LinkedFields::link(&session, "pair", &["left", "right"]).unwrap())
            .is_ok()
    );
    let main = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    for _ in 0..64 {
        let born = frame.world().spawn().unwrap();
        frame.world().destroy(born);
    }
    entity.set(frame.world().spawn().unwrap());
    frame
        .world()
        .attach(entity.get(), "pair", &json!({"left":7,"right":11}))
        .unwrap();
    let initial = frame.world().component(entity.get(), "pair").unwrap();
    for _ in 0..64 {
        peer.set(frame.world().spawn().unwrap());
    }
    frame
        .world()
        .attach(peer.get(), "pair", &json!({"left":13,"right":17}))
        .unwrap();
    frame.commit().unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let failure = frame.enter(&main, vec![], None).unwrap().err().unwrap();
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::InvalidLocation, 1, 0, "access:0".parse().unwrap())
    );
    assert!(frame.commit().is_err());
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let world = frame.world();
    let root = world.component(entity.get(), "pair").unwrap();
    assert_eq!(root, initial);
    let read = |field| {
        world.load_place_word(
            &world
                .project(&root, faux_runtime::Step::Field(field))
                .unwrap(),
        )
    };
    assert_eq!((read(left), read(right)), (Ok(7), Ok(11)));
    frame.commit().unwrap();
}

const SOURCE: &str = r#"{"session":"native.mixed.vm","entry":"main","layouts":{"i32":"I32","bool":"Bool","counter":{"Record":{"n":"i32"}},"cell":{"Record":{"counter":"counter"}},"entry":{"RegistryId":["alpha","reed"]},"counters":{"RegistryMap":["entry","counter"]}},"resources":{"count":["counter",{"n":7}],"counts":["counters",{}],"selected":["entry","reed"]},"components":{"cell":"cell"},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"counter":{"Inout":"counter"},"p":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["counter","count"]
main:1 ! Field ["p","counter","n"]
call:0 ! Call ["out","increment",{"target":"p"}]
read:0 ! Read ["out","p"]
end:0 - Return "out"
region increment {"signature":{"params":[["target",{"Inout":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"},"one":{"Value":"i32"},"counter":{"Inout":"counter"},"state":{"Inout":"i32"}},"owner":null,"lower":null}
inc.state:0 - Resource ["counter","count"]
inc.state:1 ! Field ["state","counter","n"]
inc.read:0 ! Read ["value","state"]
inc.call:0 ! Call ["one","delta",{"target":"target"}]
inc.add:0 ! Add ["value","value","one"]
inc.write:0 ! Write ["target","value"]
inc.charge:0 ! Charge {"node":"inc.charge","ordinal":0}
inc.end:0 - Return "value"
region delta {"signature":{"params":[["target",{"ReadOnly":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"},"six":{"Value":"i32"}},"owner":null,"lower":null}
delta.read:0 ! Read ["value","target"]
delta.six:0 - Int ["six",-6]
delta.add:0 ! Add ["value","value","six"]
delta.charge:0 ! Charge {"node":"delta.charge","ordinal":0}
delta.end:0 - Return "value"
region waiter {"signature":{"params":[["target",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
waiter.yield:0 - Yield null
waiter.call:0 ! Call ["out","increment",{"target":"target"}]
waiter.end:0 - Return "out"
region update_cell {"signature":{"params":[["counter",{"Inout":"counter"}]],"result":"i32"},"slots":{"field":{"Inout":"i32"},"load":{"Inout":"i32"},"value":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
cell.load:0 ! Field ["load","counter","n"]
cell.read:0 ! Read ["value","load"]
cell.one:0 - Int ["one",1]
cell.add:0 ! Add ["value","value","one"]
cell.field:0 ! Field ["field","counter","n"]
cell.write:0 ! Write ["field","value"]
cell.charge:0 ! Charge {"node":"cell.charge","ordinal":0}
cell.return:0 - Return "value"
region update_record {"signature":{"params":[],"result":"counter"},"slots":{"location":{"Inout":"counter"},"map":{"Inout":"counters"},"element":{"Inout":"counter"},"local":{"Inout":"counter"},"value":{"Value":"counter"},"n":{"Value":"i32"},"selected":{"Inout":"entry"},"entry":{"Value":"entry"}},"owner":null,"lower":null}
record.root:0 - Resource ["location","count"]
record.map:0 - Resource ["map","counts"]
record.one:0 - Int ["n",19]
record.pack:0 - PackRecord ["value",{"n":"n"}]
record.local:0 - Local ["local","value"]
record.call:0 ! Call ["value","replace_record",{"target":"local","value":"value"}]
record.store:0 ! Write ["location","value"]
record.selected:0 - Resource ["selected","selected"]
record.id:0 ! Read ["entry","selected"]
record.lookup:0 - RegistryLookup ["value","entry",{"alpha":{"n":31},"reed":{"n":23}}]
record.put:0 ! Put ["map","entry","value"]
record.key:0 ! Key ["element","map","entry"]
record.load:0 ! Read ["value","element"]
record.charge:0 ! Charge {"node":"record.charge","ordinal":0}
record.return:0 - Return "value"
region replace_record {"signature":{"params":[["target",{"Inout":"counter"}],["value",{"Value":"counter"}]],"result":"counter"},"slots":{"result":{"Value":"counter"}},"owner":null,"lower":null}
replace.write:0 ! Write ["target","value"]
replace.read:0 ! Read ["result","target"]
replace.return:0 - Return "result""#;

#[test]
fn frozen_llvm_entry_calls_back_into_vm_and_rolls_back() {
    let program: Program = SOURCE.parse().unwrap();
    let roots = [
        "increment".into(),
        "update_cell".into(),
        "update_record".into(),
    ];
    let sealed = lower(&program, &roots).unwrap();
    let image = lower_table(&program, &roots, &sealed).unwrap();
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/test-mixed-vm");
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("program.ll");
    let binary = directory.join(if cfg!(windows) {
        "program.dll"
    } else {
        "program.dylib"
    });
    fs::write(&source, &image.ll).unwrap();
    let symbol = format!("region{}", image.symbols["increment"]);
    let update = format!("region{}", image.symbols["update_cell"]);
    let record = format!("region{}", image.symbols["update_record"]);
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        clang.arg("-Xlinker").arg(format!("/EXPORT:{symbol}"));
        clang.arg("-Xlinker").arg(format!("/EXPORT:{update}"));
        clang.arg("-Xlinker").arg(format!("/EXPORT:{record}"));
        clang.args([
            "-Xlinker",
            "/EXPORT:n6_region_load",
            "-Xlinker",
            "/EXPORT:n6_region_store",
            "-Xlinker",
            "/EXPORT:n6_region_read4",
        ]);
    }
    assert!(
        clang
            .arg(source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    let library = Rc::new(unsafe { Library::open(&binary).unwrap() });
    let sites: Vec<_> = sealed
        .sites
        .into_iter()
        .chain(image.sites.iter().cloned())
        .collect();
    let code = faux_vm::compile(&program).unwrap();
    let binding = Binding::Signed(symbol.clone());
    let mut plan = SessionPlan {
        session: program.config.session.clone(),
        entries: vec![(
            EntryKey {
                region: "increment".into(),
                instance: vec![],
                domain: Domain::Sim,
                kind: EntryKind::Call,
                meter: Meter::Base,
            },
            binding.clone(),
        )],
    };
    plan.entries.push((
        EntryKey {
            region: "update_cell".into(),
            instance: vec![],
            domain: Domain::Sim,
            kind: EntryKind::Call,
            meter: Meter::Base,
        },
        Binding::Bridge(update),
    ));
    plan.entries.push((
        EntryKey {
            region: "update_record".into(),
            instance: vec![],
            domain: Domain::Sim,
            kind: EntryKind::Call,
            meter: Meter::Base,
        },
        Binding::Bridge(record),
    ));
    let table = MixedTable {
        program: &program,
        image: &image,
        library,
        sites: sites.into(),
    };
    let mut wrong = plan.clone();
    wrong.entries[0].0.region = "main".into();
    let Err(error) = (unsafe { table.session(&code, &wrong) }) else {
        panic!("装载时必须拒绝错绑的符号");
    };
    assert!(error.contains("不属于区域 main"));
    let mut session = unsafe { table.session(&code, &plan) }.unwrap();
    let main = session.link("main").unwrap();
    let waiter = session.link("waiter").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(
        matches!(frame.enter(&main, vec![], None).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(8))
    );
    assert_eq!((frame.meter().budget, frame.meter().fuel), (4, 6));
    let root = Place {
        root: Root::Resource(frame.symbol("count")),
        path: vec![],
    };
    let field = frame.runtime_ids().fields.resolve("n").unwrap();
    let place = frame
        .world()
        .project(&root, faux_runtime::Step::Field(field))
        .unwrap();
    assert_eq!(frame.world().load_place_word(&place), Ok(8));
    frame.rollback();
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert_eq!(frame.world().load_place_word(&place), Ok(7));
    frame
        .world()
        .store_place_word(&place, i32::MIN as u32 as u64)
        .unwrap();
    frame.publish_segment();
    let Err(failure) = frame.enter(&main, vec![], None).unwrap() else {
        panic!("内层 VM 须报溢出")
    };
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::Overflow, 0, 1, "delta.add:0".parse().unwrap())
    );
    assert!(frame.commit().is_err());
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert_eq!(frame.world().load_place_word(&place), Ok(7));
    frame.commit().unwrap();

    let mut limited = FrameMeter { budget: 8, fuel: 1 };
    let mut frame = session.begin(0, vec![], &mut limited).unwrap();
    let Err(failure) = frame.enter(&main, vec![], None).unwrap() else {
        panic!("后一个计费位点应耗尽燃料");
    };
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::FuelExhausted, 0, 0, "inc.charge:0".parse().unwrap()),
    );
    assert_eq!((frame.meter().budget, frame.meter().fuel), (4, 0));
    frame.rollback();

    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let MixedOutcome::Suspended(waiting) = frame
        .enter(&waiter, vec![MixedArgument::Place(place.clone())], None)
        .unwrap()
        .unwrap()
    else {
        panic!("任务应保留位置并挂起");
    };
    frame.commit().unwrap();

    let mut frame = session.begin(2, vec![], &mut meter).unwrap();
    frame
        .world()
        .store_place_word(&place, i32::MIN as u32 as u64)
        .unwrap();
    let Err(failure) = frame.resume(&waiting).unwrap() else {
        panic!("恢复后原生调用的内层 VM 应报溢出");
    };
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::Overflow, 2, 0, "delta.add:0".parse().unwrap()),
    );
    frame.rollback();

    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(2, vec![], &mut meter).unwrap();
    assert_eq!(frame.world().load_place_word(&place), Ok(7));
    assert!(
        matches!(frame.resume(&waiting).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(8))
    );
    assert_eq!(frame.world().load_place_word(&place), Ok(8));
    assert_eq!((frame.meter().budget, frame.meter().fuel), (4, 6));
    frame.commit().unwrap();

    let update_cell = session.link("update_cell").unwrap();
    let counter = session.runtime_ids().fields.resolve("counter").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 1 };
    let mut frame = session.begin(3, vec![], &mut meter).unwrap();
    let mut world = frame.world();
    let born = world.spawn().unwrap();
    world
        .attach(born, "cell", &json!({"counter":{"n":41}}))
        .unwrap();
    let root = world.component(born, "cell").unwrap();
    let cell = world
        .project(&root, faux_runtime::Step::Field(counter))
        .unwrap();
    assert!(
        matches!(frame.enter(&update_cell, vec![MixedArgument::Place(cell.clone())], None).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(42))
    );
    assert_eq!((frame.meter().budget, frame.meter().fuel), (7, 0));
    frame.commit().unwrap();

    let mut meter = FrameMeter { budget: 8, fuel: 0 };
    let mut frame = session.begin(4, vec![], &mut meter).unwrap();
    let failure = frame
        .enter(&update_cell, vec![MixedArgument::Place(cell.clone())], None)
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::FuelExhausted, 4, 0, "cell.charge:0".parse().unwrap())
    );
    frame.rollback();

    let mut meter = FrameMeter { budget: 8, fuel: 1 };
    let mut frame = session.begin(4, vec![], &mut meter).unwrap();
    assert!(
        matches!(frame.enter(&update_cell, vec![MixedArgument::Place(cell.clone())], None).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(43))
    );
    frame.commit().unwrap();

    let mut meter = FrameMeter { budget: 8, fuel: 1 };
    let mut frame = session.begin(5, vec![], &mut meter).unwrap();
    frame
        .world()
        .attach(born, "cell", &json!({"counter":{"n":5}}))
        .unwrap();
    let failure = frame
        .enter(&update_cell, vec![MixedArgument::Place(cell)], None)
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (Fault::InvalidLocation, 5, 0, "cell.load:0".parse().unwrap())
    );
    assert_eq!((frame.meter().budget, frame.meter().fuel), (8, 1));
    frame.rollback();

    let update_record = session.link("update_record").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 0 };
    let mut frame = session.begin(5, vec![], &mut meter).unwrap();
    let failure = frame
        .enter(&update_record, vec![], None)
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(
        (failure.kind, failure.frame, failure.segment, failure.site),
        (
            Fault::FuelExhausted,
            5,
            0,
            "record.charge:0".parse().unwrap()
        )
    );
    assert!(frame.commit().is_err());
    let mut meter = FrameMeter { budget: 8, fuel: 1 };
    let mut frame = session.begin(5, vec![], &mut meter).unwrap();
    assert_eq!(frame.world().load_place_word(&place), Ok(8));
    let counts = Place {
        root: Root::Resource(frame.symbol("counts")),
        path: vec![],
    };
    assert_eq!(
        frame.world().read(&counts),
        Ok(faux_runtime::Value::Map(Default::default()))
    );
    assert!(matches!(
        frame.enter(&update_record, vec![], None).unwrap().unwrap(),
        MixedOutcome::Returned(value) if value == json!({"n":23})
    ));
    assert_eq!(frame.world().load_place_word(&place), Ok(19));
    let reed = frame.runtime_ids().entries.resolve("reed").unwrap();
    let element = frame
        .world()
        .project(
            &counts,
            faux_runtime::Step::Key(faux_runtime::Key::registry(reed)),
        )
        .unwrap();
    let count = frame
        .world()
        .project(&element, faux_runtime::Step::Field(field))
        .unwrap();
    assert_eq!(frame.world().load_place_word(&count), Ok(23));
    frame.commit().unwrap();
}
