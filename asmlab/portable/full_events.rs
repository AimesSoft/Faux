use super::{Context, Instruction, lab_full};
use faux_exec::{ir::Program, model::{Fault, Place, Root}, reference::{FrameMeter, Session}};
use faux_runtime::{Fast, Packet, Value};
use serde_json::json;

const EMIT: u32 = 16;
const READ: u32 = 17;
const DONE: u32 = 8;
const TODO: u32 = 10;
const SUSPENDED: u32 = 11;

fn service(world: &mut Fast, segment: u64, values: &mut [Value], instruction: Instruction, exit: u32) {
    let kind = instruction.imm as u32;
    match exit {
        EMIT => { world.enqueue(segment, Packet::Event(kind,values[instruction.left as usize].clone())); }
        READ => values[instruction.dst as usize] = Value::Array(world.events(segment,kind).cloned().collect()),
        _ => unreachable!("不是事件出口"),
    }
}

fn run(world: &mut Fast, segment: u64, values: &mut [Value], code: &[Instruction], context: &mut Context) -> u32 {
    let mut frame = [0];
    context.code = code.as_ptr();
    loop {
        let status = unsafe { lab_full(context,frame.as_mut_ptr()) };
        match status {
            EMIT | READ => {
                service(world,segment,values,code[context.pc as usize],status);
                context.pc += 1;
            }
            DONE | SUSPENDED => {
                world.publish(segment);
                if status == SUSPENDED { context.pc += 1; }
                return status;
            }
            _ => return status,
        }
    }
}

fn event(word: u64) -> Value {
    Value::Record([(0,Value::Word(word))].into())
}

fn word(value: &Value) -> u64 {
    let Value::Record(fields) = value else { panic!("不是事件记录"); };
    let Value::Word(word) = fields[&0] else { panic!("事件字段不符"); };
    word
}

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    let mut text = r#"{"session":"events","entry":"emit","layouts":{"i32":"I32","bool":"Bool","event":{"Record":{"x":"i32"}},"events":{"Array":"event"}},"resources":{"early":["events",[]],"late":["events",[]]},"components":{},"installed":[],"budget":45,"fuel":34}
region emit {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"},"v":{"Value":"event"},"seen":{"Value":"events"}}}
prepare:0 - Int ["x",7]
prepare:1 - PackRecord ["v",{"x":"x"}]
emit:2 - Emit ["event","v"]
emit:3 - Events ["seen","event"]
emit:4 - Yield
resume:0 - Int ["x",8]
resume:1 - PackRecord ["v",{"x":"x"}]
resume:2 - Emit ["event","v"]
resume:3 - Return "x"
region fresh {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"},"v":{"Value":"event"}}}
fresh:0 - Int ["x",99]
fresh:1 - PackRecord ["v",{"x":"x"}]
fresh:2 - Emit ["event","v"]
fresh:3 - Return "x"
region fault {"signature":{"params":[],"result":"i32"},"slots":{}}
failure:7 ! Todo
"#.to_owned();
    for region in ["early","late"] {
        text.push_str(&format!(r#"region {region} {{"signature":{{"params":[],"result":"i32"}},"slots":{{"r":{{"Inout":"events"}},"v":{{"Value":"events"}},"result":{{"Value":"i32"}}}}}}
{region}:0 - Events ["v","event"]
{region}:1 - Resource ["r","{region}"]
{region}:2 ! Write ["r","v"]
{region}:3 - Int ["result",0]
{region}:4 - Return "result"
"#));
    }
    let program: Program = text.parse().unwrap();
    let emit = |left,site| Instruction { opcode:opcode("EventEmit"), left, site, ..Default::default() };
    let read = Instruction { opcode:opcode("EventRead"), dst:2, site:3, ..Default::default() };
    let ret = Instruction { opcode:opcode("Return"), flags:1, ..Default::default() };
    let producer = [emit(0,2),read,Instruction { opcode:opcode("Yield"), site:4, ..Default::default() },emit(1,2),ret];
    let fresh = [emit(3,2),ret];
    let consumer = [read,ret];
    let bad = [Instruction { opcode:opcode("Todo"), site:7, ..Default::default() }];
    let new_context = || Context { budget:45,fuel:34,..Default::default() };
    let meter = || FrameMeter { budget:45,fuel:34 };
    let mut checked = 0;
    for fail in [false,true] {
        let mut reference = Session::new(&program).unwrap();
        let mut world = Fast::default();
        let first_runtime_frame = world.frame();
        let mut values = [event(7),event(8),Value::Unit,event(99)];
        let mut producer_context = new_context();
        let mut observe = |world: &mut Fast, values: &mut [Value], segment, reference: &mut Session, key: &str| {
            let mut context = new_context();
            assert_eq!(run(world,segment,values,&consumer,&mut context),DONE);
            let Value::Array(items) = &values[2] else { panic!("可见事件不是数组"); };
            let expected = reference.world.read(&Place { root:Root::Resource(key.into()),path:vec![] }).unwrap();
            let actual: Vec<_> = items.iter().map(|item| json!({"x":word(item)})).collect();
            assert_eq!(json!(actual),expected);
            assert_eq!((context.budget,context.fuel),(45,34));
            checked += 1;
        };
        assert_eq!(reference.step(&["early".into(),"emit".into(),"late".into()],vec![],meter()).unwrap(),Ok(3));
        world.begin();
        observe(&mut world,&mut values,0,&mut reference,"early");
        assert_eq!(run(&mut world,1,&mut values,&producer,&mut producer_context),SUSPENDED);
        assert_eq!(values[2],Value::Array(vec![]));
        observe(&mut world,&mut values,2,&mut reference,"late");
        world.finish(false);
        let checkpoint: Vec<_> = world.packets().map(|(id,packet)| (id,packet.clone())).collect();
        let systems = if fail { ["fresh".into(),"fault".into()] } else { ["early".into(),"late".into()] };
        let expected = reference.step(&systems,vec![],meter()).unwrap();
        world.begin();
        if fail {
            assert_eq!(run(&mut world,0,&mut values,&fresh,&mut new_context()),DONE);
            let mut context = new_context();
            assert_eq!(run(&mut world,1,&mut values,&bad,&mut context),TODO);
            let fault = expected.unwrap_err();
            assert_eq!((Fault::Todo,world.frame()-first_runtime_frame,1,"failure",context.site),
                       (fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
            assert_eq!((context.budget,context.fuel),(45,34));
            world.finish(true);
            assert_eq!(world.packets().collect::<Vec<_>>(),checkpoint.iter().map(|(id,packet)| (*id,packet)).collect::<Vec<_>>());
            assert_eq!(reference.events.iter().map(|event| event.value.clone()).collect::<Vec<_>>(),[json!({"x":7})]);
        } else {
            assert_eq!(expected,Ok(3));
            observe(&mut world,&mut values,0,&mut reference,"early");
            observe(&mut world,&mut values,1,&mut reference,"late");
            assert_eq!(run(&mut world,2,&mut values,&producer,&mut producer_context),DONE);
            assert_eq!((producer_context.budget,producer_context.fuel),(45,34));
            world.finish(false);
            assert_eq!(reference.step(&["early".into()],vec![],meter()).unwrap(),Ok(1));
            world.begin();
            observe(&mut world,&mut values,0,&mut reference,"early");
            world.finish(false);
            assert_eq!(reference.step(&["early".into()],vec![],meter()).unwrap(),Ok(1));
            world.begin();
            observe(&mut world,&mut values,0,&mut reference,"early");
            world.finish(false);
        }
    }
    json!({"linked_events":2,"event_visibility_checks":checked,"event_faults":1,"arch":std::env::consts::ARCH})
}
