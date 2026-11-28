use faux_exec::{
    abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan},
    ir::Program,
    model::Fault,
    reference::FrameMeter,
};
use faux_native::program::{
    lower, lower_table,
    region::{FieldAccess, field_image},
    run::{Bridge, Library},
};
use faux_runtime::{Place, Root};
use faux_vm::{
    Failure, MixedArgument, MixedEntry, MixedNative, MixedNativeContext, MixedNativeOutcome,
    MixedOutcome, MixedVmOutcome,
};
use serde_json::json;
use std::{cell::OnceCell, ffi::c_void, fs, process::Command, ptr, rc::Rc};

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
    let binary = dir.join(if cfg!(windows) { "fields.dll" } else { "fields.dylib" });
    fs::write(&source, field_image()).unwrap();
    let mut clang = Command::new("clang");
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        clang.args(["-Xlinker", "/EXPORT:n6_region_store", "-Xlinker", "/EXPORT:n6_region_load"]);
    }
    assert!(clang.arg(source).arg("-o").arg(&binary).status().unwrap().success());
    let library = unsafe { Library::open(&binary).unwrap() };
    let store: faux_runtime::RegionEntry = unsafe { std::mem::transmute(library.symbol("n6_region_store").unwrap()) };
    let load: faux_runtime::RegionEntry = unsafe { std::mem::transmute(library.symbol("n6_region_load").unwrap()) };
    let entity = Rc::new(std::cell::Cell::new(0));
    let target = entity.clone();
    let spans = Rc::new(OnceCell::new());
    let linked = spans.clone();
    let plan = SessionPlan {
        session: "region".into(),
        entries: vec![(EntryKey { region: "access".into(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind: EntryKind::Call }, Binding::Bridge("field".into()))],
    };
    let binding = OnceCell::new();
    let mut session = code.mixed_session_with_ids(&plan, |_, ids| {
        binding.set((ids.components.resolve("pair").unwrap(), ids.fields.resolve("left").unwrap(), ids.fields.resolve("right").unwrap())).unwrap();
        let target = target.clone();
        let linked = linked.clone();
        Some(Rc::new(move |ctx, _| {
            let (left, right) = linked.get().unwrap();
            let world = ctx.world();
            let entity = target.get();
            let page = u64::from(world.entity_slot(entity).unwrap().slot) / 64;
            assert_ne!(page, entity / 64);
            let Root::Component(born, component, install) = world.component(entity, "pair").unwrap().root else { unreachable!() };
            let fields = [(left, page), (right, page)];
            let mut data = FieldAccess { binding: 0, born, install, component, kind: 2, value: 99 };
            assert_eq!(ctx.with_region(&fields, store, ptr::from_mut(&mut data).cast()), Ok(0));
            data.binding = 1;
            data.value = 101;
            assert_eq!(ctx.with_region(&fields, store, ptr::from_mut(&mut data).cast()), Ok(0));
            data.binding = 0;
            assert_eq!(ctx.with_region(&fields, load, ptr::from_mut(&mut data).cast()), Ok(0));
            assert_eq!(data.value, 99);
            data.install += 1;
            assert_eq!(ctx.with_region(&fields, load, ptr::from_mut(&mut data).cast()), Ok(1));
            Err(ctx.failure(Fault::InvalidLocation, "access:0".parse().unwrap()))
        }))
    }).unwrap();
    let (component, left, right) = binding.into_inner().unwrap();
    assert!(spans.set((session.link_field_span(component, &[left]).unwrap(), session.link_field_span(component, &[right]).unwrap())).is_ok());
    let main = session.link("main").unwrap();
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    for _ in 0..64 {
        let born = frame.world().spawn().unwrap();
        frame.world().destroy(born);
    }
    entity.set(frame.world().spawn().unwrap());
    frame.world().attach(entity.get(), "pair", &json!({"left":7,"right":11})).unwrap();
    frame.commit().unwrap();
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let failure = frame.enter(&main, vec![], None).unwrap().err().unwrap();
    assert_eq!((failure.kind, failure.frame, failure.segment, failure.site), (Fault::InvalidLocation, 1, 0, "access:0".parse().unwrap()));
    assert!(frame.commit().is_err());
    let mut frame = session.begin(1, vec![], &mut meter).unwrap();
    let world = frame.world();
    let root = world.component(entity.get(), "pair").unwrap();
    let read = |field| world.load_place_word(&world.project(&root, faux_runtime::Step::Field(field)).unwrap());
    assert_eq!((read(left), read(right)), (Ok(7), Ok(11)));
    frame.commit().unwrap();
}

const SOURCE: &str = r#"{"session":"native.mixed.vm","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"count":["i32",7]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["p","count"]
call:0 ! Call ["out","increment",{"target":"p"}]
read:0 ! Read ["out","p"]
end:0 - Return "out"
region increment {"signature":{"params":[["target",{"Inout":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
inc.read:0 ! Read ["value","target"]
inc.call:0 ! Call ["one","delta",{"target":"target"}]
inc.add:0 ! Add ["value","value","one"]
inc.write:0 ! Write ["target","value"]
inc.end:0 - Return "value"
region delta {"signature":{"params":[["target",{"ReadOnly":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"},"six":{"Value":"i32"}},"owner":null,"lower":null}
delta.read:0 ! Read ["value","target"]
delta.six:0 - Int ["six",-6]
delta.add:0 ! Add ["value","value","six"]
delta.end:0 - Return "value""#;

struct Probe<'frame, 'code, 'call> {
    native: &'call mut MixedNativeContext<'frame, 'code>,
    target: &'call Place,
    delta: &'call MixedEntry,
    failure: Option<Failure>,
}

unsafe extern "C" fn bridge(
    context: *mut c_void,
    _region: u64,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    let probe = unsafe { &mut *context.cast::<Probe<'_, '_, '_>>() };
    if pc as i64 == -6 {
        assert_eq!(left, 1);
        let [meter, _, args, _] = unsafe { extra.cast::<[usize; 4]>().read() };
        assert_eq!(unsafe { (args as *const u64).read() }, 0);
        let native_meter = unsafe { &mut *(meter as *mut [u64; 2]) };
        let (budget, fuel) = probe.native.meter();
        [*budget, *fuel] = *native_meter;
        let result = probe
            .native
            .enter(
                probe.delta,
                vec![MixedArgument::Place(probe.target.clone())],
            )
            .unwrap();
        let (budget, fuel) = probe.native.meter();
        *native_meter = [*budget, *fuel];
        return match result {
            Ok(MixedVmOutcome::Returned(value)) => {
                unsafe { out.write(value.as_i64().unwrap() as u32 as u64) };
                0
            }
            Ok(MixedVmOutcome::Suspended(_)) => unreachable!("探针内层不可让出"),
            Err(failure) => {
                probe.failure = Some(failure);
                11
            }
        };
    }
    assert_eq!(left, 0);
    let mut world = probe.native.world();
    match pc {
        0 => match world.load_place_word(probe.target) {
            Ok(word) => {
                unsafe { out.write(word) };
                0
            }
            Err(_) => 5,
        },
        3 => world
            .store_place_word(probe.target, right)
            .err()
            .map_or(0, |_| 5),
        _ => unreachable!("探针桥位点不符"),
    }
}

#[test]
fn frozen_llvm_entry_calls_back_into_vm_and_rolls_back() {
    let program: Program = SOURCE.parse().unwrap();
    let roots = ["increment".into()];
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
    fs::write(&source, image.ll).unwrap();
    let symbol = format!("region{}", image.symbols["increment"]);
    let mut clang = Command::new("clang");
    clang.args(["-O3", "-shared", "-Wno-override-module"]);
    if cfg!(windows) {
        clang.arg("-Xlinker").arg(format!("/EXPORT:{symbol}"));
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
    type Entry = unsafe extern "C" fn(
        *mut c_void,
        *mut u64,
        *mut u64,
        Bridge,
        *mut u64,
        *const u64,
        *const u64,
        u64,
    ) -> u32;
    let entry: Entry = unsafe { std::mem::transmute(library.symbol(&symbol).unwrap()) };
    let sites: Vec<_> = sealed.sites.into_iter().chain(image.sites).collect();
    let delta = Rc::new(OnceCell::new());
    let linked_delta = delta.clone();
    let native: MixedNative = Rc::new(move |ctx, args| {
        let _library = &library;
        let [MixedArgument::Place(target)] = args.as_slice() else {
            panic!("原生入口要求一个位置")
        };
        let mut meter = {
            let (budget, fuel) = ctx.meter();
            [*budget, *fuel]
        };
        let metered = u64::from(ctx.metered());
        let mut site = 0;
        let mut value = 0;
        let activation = ctx.activation();
        let mut probe = Probe {
            native: ctx,
            target,
            delta: linked_delta.get().unwrap(),
            failure: None,
        };
        let status = unsafe {
            entry(
                ptr::from_mut(&mut probe).cast(),
                meter.as_mut_ptr(),
                &mut site,
                bridge,
                &mut value,
                &0,
                &activation,
                metered,
            )
        };
        let failure = probe.failure;
        let (budget, fuel) = ctx.meter();
        [*budget, *fuel] = meter;
        let fault = match status {
            0 => return Ok(MixedNativeOutcome::Returned(json!(value as i32))),
            1 => Fault::Overflow,
            5 => Fault::InvalidLocation,
            11 => return Err(failure.unwrap()),
            _ => unreachable!("探针故障状态不符"),
        };
        Err(ctx.failure(fault, sites[site as usize].clone()))
    });
    let code = faux_vm::compile(&program).unwrap();
    let binding = Binding::Signed(symbol.clone());
    let plan = SessionPlan {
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
    let mut session = code
        .mixed_session_with_backend(&plan, |request| {
            matches!(request, Binding::Signed(name) if name == &symbol).then(|| native.clone())
        })
        .unwrap();
    let main = session.link("main").unwrap();
    assert!(delta.set(session.link("delta").unwrap()).is_ok());
    let mut meter = FrameMeter { budget: 8, fuel: 8 };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    assert!(
        matches!(frame.enter(&main, vec![], None).unwrap().unwrap(), MixedOutcome::Returned(value) if value == json!(8))
    );
    assert_eq!(frame.meter().budget, 6);
    let place = Place {
        root: Root::Resource(frame.symbol("count")),
        path: vec![],
    };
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
}
