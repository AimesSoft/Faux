use super::{Context, InoutWindow, Instruction, Link, PlaceKey, lab_full};
use faux_exec::{abi::{Names, Ty}, ir::Program, model::{Fault, Place, Projection, Root, World}, reference::{FrameMeter, Operand, Status}};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn with_window<T>(places: &[&Place], check: impl FnOnce(&[PlaceKey], &InoutWindow, &mut [u64]) -> T) -> T {
    let mut roots = BTreeMap::new();
    let mut projections = Vec::<&(Projection, u64)>::new();
    let paths: Vec<Vec<u64>> = places.iter().map(|place| place.path.iter().map(|step| {
        if let Some(index) = projections.iter().position(|&key| key == step) { return index as u64; }
        projections.push(step);
        (projections.len() - 1) as u64
    }).collect()).collect();
    let keys: Vec<_> = places.iter().zip(&paths).map(|(place, path)| {
        let next = roots.len() as u64;
        PlaceKey { root:*roots.entry(&place.root).or_insert(next), path:path.as_ptr(), length:path.len().try_into().unwrap() }
    }).collect();
    let sources: Vec<u32> = (0..keys.len().try_into().unwrap()).collect();
    let mut frame: Vec<u64> = sources.iter().map(|&source| u64::from(source)).collect();
    let window = InoutWindow { sources:sources.as_ptr(), count:sources.len().try_into().unwrap() };
    check(&keys, &window, &mut frame)
}

fn window(inherited: &Names<Operand>, replacements: Names<Operand>) -> Names<Operand> {
    let mut result = inherited.clone();
    result.extend(replacements);
    result
}

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> Value {
    let mut checked = 0;
    for fault_after_resume in [false, true] {
        let tail = if fault_after_resume { "fault:7 ! Todo" } else { "done:2 - Return \"n\"" };
        let text = format!(r#"{{"session":"transfer-resume","entry":"entry","layouts":{{"i32":"I32","bool":"Bool","record":{{"Record":{{"x":"i32","y":"i32"}}}}}},"resources":{{"a":["record",{{"x":3,"y":5}}],"b":["record",{{"x":7,"y":9}}]}},"components":{{}},"installed":[],"budget":2,"fuel":1}}
region entry {{"signature":{{"params":[],"result":"i32"}},"slots":{{"a":{{"Inout":"record"}},"b":{{"Inout":"record"}},"x":{{"Inout":"i32"}},"y":{{"Inout":"i32"}},"n":{{"Value":"i32"}}}}}}
setup:0 - Resource ["a","a"]
setup:1 - Resource ["b","b"]
setup:2 ! Field ["x","a","x"]
setup:3 ! Field ["y","b","x"]
setup:4 - Int ["n",10]
call:0 ! Call ["n","upper",{{"x":"x","y":"y","n":"n"}}]
done:0 - Return "n"
region upper {{"signature":{{"params":[["x",{{"Inout":"i32"}}],["y",{{"Inout":"i32"}}],["n",{{"Value":"i32"}}]],"result":"i32"}},"slots":{{"a":{{"Inout":"record"}},"new":{{"Inout":"i32"}},"replacement":{{"Value":"i32"}},"out":{{"Value":"i32"}}}},"owner":"patch","lower":"lower"}}
replace:0 - Resource ["a","a"]
replace:1 ! Field ["new","a","y"]
replace:2 - Int ["replacement",41]
next:10 ! Next ["out",{{"y":"new","n":"replacement"}}]
done:1 - Return "out"
region lower {{"signature":{{"params":[["x",{{"Inout":"i32"}}],["y",{{"Inout":"i32"}}],["n",{{"Value":"i32"}}]],"result":"i32"}},"slots":{{}}}}
suspend:4 - Yield
{tail}"#);
        let program: Program = text.parse().unwrap();
        let mut reference = program.start().unwrap();
        let mut world = World::new(&program.config);
        let mut field = |resource: &str, key: &str| {
            let parent = Place { root:Root::Resource(resource.into()), path:vec![] };
            Operand::Place(world.project(parent, Projection::Field(key.into())).unwrap())
        };
        let upper = window(&Names::new(), [
            ("x".into(), field("a","x")), ("y".into(), field("b","x")), ("n".into(), Operand::Data(json!(10))),
        ].into_iter().collect());
        let lower = window(&upper, [("y".into(),field("a","y")), ("n".into(),Operand::Data(json!(41)))].into_iter().collect());
        let mut meter = FrameMeter { budget:2, fuel:1 };
        let mut context = Context { budget:2, fuel:1, ..Default::default() };
        for (name, target, input, flags, site) in [("Call","upper",&upper,8,0),("Next","lower",&lower,9,10)] {
            let places: Vec<_> = program.regions[target].header.signature.params.iter().filter_map(|(id, ty)| {
                if !matches!(ty,Ty::Inout(_)) { return None; }
                let Operand::Place(place) = &input[id] else { unreachable!() };
                Some(place)
            }).collect();
            with_window(&places, |keys, window, frame| {
                let code = [Instruction { opcode:opcode(name), flags, site, ..Default::default() }];
                context = Context { code:code.as_ptr(), windows:window, places:keys.as_ptr(), budget:context.budget, fuel:context.fuel, ..Default::default() };
                assert_eq!(unsafe { lab_full(&mut context, frame.as_mut_ptr()) },9);
                assert_eq!((context.pc,context.site,context.depth),(0,site+2,0));
            });
        }
        let Operand::Data(value) = &lower["n"] else { unreachable!() };
        let mut frame = [value.as_u64().unwrap()];
        let ret = |site| Instruction { opcode:opcode("Return"),flags:1,site,..Default::default() };
        let code = [Instruction { opcode:opcode("Yield"),site:4,..Default::default() },
            if fault_after_resume { Instruction { opcode:opcode("Todo"),site:7,..Default::default() } }
            else { ret(2) },ret(1),ret(0)];
        context = Context { code:code.as_ptr(),budget:context.budget,fuel:context.fuel,..Default::default() };
        assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },11);
        assert_eq!((context.pc,context.site),(0,4));
        assert_eq!(reference.advance_metered(&program,&mut Vec::new(),&mut meter,5).unwrap(),Ok(Status::Suspended));
        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
        assert_eq!(reference.task.segments.len(),3);
        let caller = &reference.task.segments[1];
        let callee = &reference.task.segments[2];
        assert_eq!((&caller.window,&callee.window),(&upper,&lower));
        assert_eq!((caller.layer,callee.layer,callee.activation,callee.owner.as_deref()),(false,true,caller.activation,Some("patch")));
        let logical_pc = if fault_after_resume { "fault:7" } else { "done:2" };
        assert_eq!(callee.point.to_string(),logical_pc);
        let mut links = [Link { offset:0,resume:3,dst:0 },Link { offset:1,resume:2,dst:0 }];
        let mut resumed = Context { code:code.as_ptr(),pc:1,budget:7,fuel:3,links:links.as_mut_ptr(),depth:2,offset:2,..Default::default() };
        let mut restored_frame = [10,0,frame[0]];
        let exit = unsafe { lab_full(&mut resumed,restored_frame.as_mut_ptr()) };
        let mut meter = FrameMeter { budget:7, fuel:3 };
        match reference.advance_metered(&program,&mut Vec::new(),&mut meter,6).unwrap() {
            Ok(Status::Done(expected)) => {
                assert_eq!((exit,json!(resumed.result)),(8,expected));
                assert_eq!((resumed.depth,resumed.offset,restored_frame),(0,0,[41,41,41]));
            }
            Err(fault) => {
                assert_eq!(exit,10);
                assert_eq!((Fault::Todo,1,6,"fault",resumed.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                assert_eq!((resumed.depth,resumed.offset,restored_frame),(2,2,[10,0,41]));
            }
            _ => panic!("恢复出口与裁判不符"),
        }
        assert_eq!((resumed.budget,resumed.fuel),(meter.budget,meter.fuel));
        checked += 1;
    }
    json!({"linked_transfer_resume":checked,"transfer_resume_faults":1,"arch":std::env::consts::ARCH})
}

pub(super) fn check_charge(opcode: &impl Fn(&str) -> u32) -> Value {
    let program: Program = r#"{"session":"standalone-charge","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"budget":2,"fuel":2}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}}}
start:0 - Int ["n",42]
first:3 ! Charge {"node":"first","ordinal":3}
second:8 ! Charge {"node":"second","ordinal":8}
end:0 - Return "n""#.parse().unwrap();
    let code = [Instruction { opcode:opcode("Charge"), site:3,..Default::default() },
        Instruction { opcode:opcode("Charge"), site:8,..Default::default() },
        Instruction { opcode:opcode("Return"), flags:1,..Default::default() }];
    let mut faults = 0;
    for (budget,fuel) in [(0,0),(0,1),(1,0),(1,1),(2,1),(2,2)] {
        let mut reference = program.start().unwrap();
        let mut meter = FrameMeter { budget,fuel };
        let mut context = Context { code:code.as_ptr(),budget,fuel,..Default::default() };
        let mut frame = [42];
        let exit = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
        match reference.advance_metered(&program,&mut Vec::new(),&mut meter,4).unwrap() {
            Ok(Status::Done(value)) => assert_eq!((exit,context.pc,json!(context.result),context.budget,context.fuel),(8,2,value,meter.budget,meter.fuel)),
            Err(fault) => {
                let kind = match exit { 4 => Fault::Abandoned, 5 => Fault::FuelExhausted, _ => panic!("计费出口不符：{exit}") };
                let node = ["first","second"][context.pc as usize];
                assert_eq!((kind,0,4,node,context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                let charged = u64::from(context.pc);
                assert_eq!((context.budget,context.fuel),(budget-charged-u64::from(exit == 5),fuel-charged));
                assert_eq!((meter.budget,meter.fuel),(budget,fuel));
                faults += 1;
            }
            _ => panic!("计费裁判出口不符"),
        }
    }
    json!({"standalone_charge":6,"charge_faults":faults,"arch":std::env::consts::ARCH})
}
