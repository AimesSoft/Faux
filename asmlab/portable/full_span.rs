use super::{Context, Instruction, Slot, lab_full};
use faux_exec::{ir::Program, model::{Fault, Place, Projection}, reference::{FrameMeter, Status}};
use faux_runtime::{Declaration, Fast, FieldSpan, Kind, Layout, Root, Value};
use serde_json::json;
use std::ptr::null;

const SPAN_END: u32 = 13;
const INVALID: u32 = 6;

unsafe fn enter(words: *mut u64, context: &mut Context, frame: &mut [u64]) -> u32 {
    let slot = Slot { stamp:null(), expected:0, word:words, writable:null() };
    let saved = context.slots;
    context.slots = &slot;
    let status = unsafe { lab_full(context,frame.as_mut_ptr()) };
    context.slots = saved;
    status
}

unsafe fn run(world: &mut Fast, root: Root, span: &FieldSpan, write: bool, context: &mut Context, frame: &mut [u64]) -> u32 {
    let status = if write {
        world.row_words_mut(root,span).map(|words| unsafe { enter(words.as_mut_ptr(),context,frame) })
    } else {
        world.row_words(root,span).map(|words| unsafe { enter(words.as_ptr().cast_mut(),context,frame) })
    };
    match status {
        Ok(SPAN_END) => {
            context.pc += 1;
            SPAN_END
        }
        Ok(status) => status,
        Err(faux_runtime::Fault::InvalidLocation) => {
            context.site = unsafe { (*context.code.add(context.pc as usize)).site };
            INVALID
        }
        Err(fault) => unreachable!("记录页借用出口不符：{fault:?}"),
    }
}

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    check_mode(opcode, false)
}

#[cfg(c34_region)]
pub(super) fn check_region(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    check_mode(opcode, true)
}

fn check_mode(opcode: &impl Fn(&str) -> u32, region: bool) -> serde_json::Value {
    let mut failures = 0;
    let mut cases = 0;
    for (write,stale,overflow) in [(false,false,false),(true,false,false),(true,false,true),(false,true,false),(true,true,false)] {
        let first = if write { "Write [\"field\",\"new\"]" } else { "Read [\"old\",\"field\"]" };
        let second = if write { "Read [\"old\",\"field\"]" } else { "Read [\"old\",\"field\"]" };
        let tail = if overflow { "arithmetic:7 ! Add [\"old\",\"max\",\"one\"]\n" } else { "" };
        let text = format!(r#"{{"session":"span","entry":"main","layouts":{{"i32":"I32","bool":"Bool","pair":{{"Record":{{"x":"i32","y":"i32"}}}}}},"resources":{{}},"components":{{"pair":"pair"}},"installed":[[1,"pair",{{"x":19,"y":23}}]],"before_resume":null,"budget":31,"fuel":13}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"pair":{{"Inout":"pair"}},"field":{{"Inout":"i32"}},"new":{{"Value":"i32"}},"old":{{"Value":"i32"}},"max":{{"Value":"i32"}},"one":{{"Value":"i32"}}}}}}
capture:0 ! Component ["pair",1,"pair"]
capture:1 ! Field ["field","pair","y"]
setup:0 - Int ["new",42]
setup:1 - Int ["max",2147483647]
setup:2 - Int ["one",1]
suspend:0 - Yield
access:2 ! {first}
access:3 ! {second}
{tail}done:0 - Return "old""#);
        let program: Program = text.parse().unwrap();
        let mut state = program.start().unwrap();
        let mut meter = FrameMeter { budget:31, fuel:13 };
        assert_eq!(state.advance_metered(&program,&mut Vec::new(),&mut meter,6).unwrap(),Ok(Status::Suspended));

        let mut world = Fast::default();
        world.declare(Kind::Component(0),&Declaration {base:Layout::Record(vec![(0,Layout::Word),(1,Layout::Word)]),extensions:vec![]});
        let original = Value::Record([(0,Value::Word(19)),(1,Value::Word(23))].into());
        let born = world.spawn();
        let root = world.install(born,0,&original).unwrap();
        let span = world.link_field_span(0,&[]).unwrap();
        if stale {
            state.world.detach(1,"pair").unwrap();
            state.world.install(1,"pair",&json!({"x":11,"y":17}),&program.config).unwrap();
            world.detach(born,0).unwrap();
        }
        let live = if stale { world.install(born,0,&Value::Record([(0,Value::Word(11)),(1,Value::Word(17))].into())).unwrap() } else { root };
        let expected = state.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap();

        let mut code = if region { vec![
            Instruction { opcode:opcode(if write { "RegionWrite" } else { "RegionRead" }), dst:if write {4} else {1}, left:if write {0} else {4}, site:2, ..Default::default() },
            Instruction { opcode:opcode("RegionRead"), dst:1, left:4, site:3, ..Default::default() },
        ] } else { vec![
            Instruction { opcode:opcode(if write { "SpanWrite" } else { "SpanRead" }), dst:1, imm:1, site:2, ..Default::default() },
            Instruction { opcode:opcode("SpanRead"), dst:1, imm:1, site:3, ..Default::default() },
        ] };
        let mut sites = vec!["access","access"];
        if overflow {
            code.push(Instruction { opcode:opcode("Add"), dst:1, left:2, right:3, site:7, ..Default::default() });
            sites.push("arithmetic");
        }
        code.extend([
            Instruction { opcode:opcode("SpanEnd"), ..Default::default() },
            Instruction { opcode:opcode("Return"), left:1, flags:1, ..Default::default() },
        ]);
        let Root::Component(entity,component,install) = root else { unreachable!() };
        let mut frame = [42,0,i32::MAX as u64,1,entity,install,component.into()];
        let mut context = Context { code:code.as_ptr(), budget:31, fuel:13, ..Default::default() };
        world.begin();
        let copies = world.counts().0;
        let status = if region {
            #[cfg(c34_region)]
            { super::region::run(&mut world,born,&mut context,&mut frame) }
            #[cfg(not(c34_region))]
            { unreachable!() }
        } else { unsafe { run(&mut world,root,&span,write,&mut context,&mut frame) } };
        assert!(context.slots.is_null());
        assert_eq!(world.counts().0-copies,u64::from(write && !stale));
        if write && !stale { assert_eq!(world.row_words(root,&span).unwrap(),&[19,42]); }
        match expected {
            Ok(Status::Done(result)) => {
                assert_eq!(status,SPAN_END);
                assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
                assert_eq!(json!(context.result),result);
                world.finish(false);
            }
            Err(fault) => {
                let kind = match status { INVALID => Fault::InvalidLocation, 1 => Fault::Overflow, _ => panic!("记录页出口不符：{status}") };
                assert_eq!((kind,1,7,sites[context.pc as usize],context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                world.finish(true);
                failures += 1;
            }
            _ => panic!("非预期记录页裁判出口"),
        }
        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
        let reference_root = state.world.component(1,"pair").unwrap();
        for (index,name) in ["x","y"].into_iter().enumerate() {
            let field = state.world.project(Place {root:reference_root.clone(),path:vec![]},Projection::Field(name.into())).unwrap();
            assert_eq!(json!(world.row_words(live,&span).unwrap()[index]),state.world.read(&field).unwrap());
        }
        cases += 1;
    }
    if region { json!({"arch":std::env::consts::ARCH,"region_pages":cases,"region_page_faults":failures}) }
    else { json!({"arch":std::env::consts::ARCH,"runtime_spans":cases,"runtime_span_faults":failures}) }
}
