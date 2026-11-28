use super::{Context, Instruction, lab_full};
use faux_exec::{ir::Program, model::{Fault, Place as ReferencePlace, Root}, reference::{FrameMeter, Status}};
use faux_runtime::{Declaration, Edit, Fast, Kind, Layout, Place, Step, Value};
use serde_json::json;

const PLACE_BRIDGE: u32 = 18;

#[derive(Clone, Copy)]
enum Operation { Index, Field, Read, Write, Open, Advance }

struct ArrayCursor { parent: Place, index: i32 }

fn missing(fault: faux_runtime::Fault) -> Fault {
    assert_eq!(fault,faux_runtime::Fault::InvalidLocation);
    Fault::InvalidLocation
}

fn service(operation: Operation, world: &mut Fast, instruction: Instruction, frame: &mut [u64],
           places: &mut [Place], values: &mut [Value], cursors: &mut [Option<ArrayCursor>], pc: u32) -> Result<u32, Fault> {
    let dst = instruction.dst as usize;
    let left = instruction.left as usize;
    match operation {
        Operation::Index => {
            let index = frame[instruction.right as usize] as i32;
            let parent = &places[left];
            let item = match world.project(parent,Step::Index(index)) {
                Ok(place) => place,
                Err(error) => {
                    missing(error);
                    let len = world.collection_len(parent).map_err(missing)?;
                    assert!(index < 0 || index >= len,"合法下标未能形成位置");
                    return Err(Fault::OutOfBounds);
                }
            };
            places[dst] = item;
        }
        Operation::Field => places[dst] = world.project(&places[left],Step::Field(instruction.imm as u32)).map_err(missing)?,
        Operation::Read => values[dst] = world.read(&places[left]).map_err(missing)?,
        Operation::Write => { world.edit(&places[dst],&Edit::Write(values[left].clone())).map_err(missing)?; }
        Operation::Open => {
            world.collection_len(&places[left]).map_err(missing)?;
            cursors[dst] = Some(ArrayCursor { parent:places[left].clone(),index:0 });
        }
        Operation::Advance => {
            let cursor = cursors[left].as_mut().unwrap();
            if cursor.index >= world.collection_len(&cursor.parent).map_err(missing)? {
                return Ok(instruction.imm as u32);
            }
            places[dst] = world.project(&cursor.parent,Step::Index(cursor.index)).map_err(missing)?;
            cursor.index += 1;
        }
    }
    Ok(pc + 1)
}

fn record(word: u64) -> Value { Value::Record([(0,Value::Word(word))].into()) }

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    check_mode(opcode,false)
}

#[cfg(c34_region)]
pub(super) fn check_array_pages(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    check_mode(opcode,true)
}

fn check_mode(opcode: &impl Fn(&str) -> u32, array_pages: bool) -> serde_json::Value {
    let ops = [
        ("PlaceIndex",Operation::Index),("PlaceField",Operation::Field),("PlaceRead",Operation::Read),
        ("PlaceWrite",Operation::Write),("PlaceOpenArray",Operation::Open),("PlaceAdvanceArray",Operation::Advance),
    ].map(|(name,op)| (opcode(name),op));
    let mut cases = 0;
    let mut faults = 0;
    for (edit,index,cursor,write) in [
        ("keep",0,false,false),("tail",0,false,true),("erase",0,false,false),
        ("erase",0,false,true),("replace",0,false,false),("keep",-1,false,false),
        ("keep",2,false,false),("clear",0,true,false),("keep",0,true,true),
        ("append",0,true,false),
    ] {
        let projection = if cursor {
            "form:0 ! OpenArray [\"cursor\",\"array\",true]\n"
        } else {
            "form:0 ! Index [\"item\",\"array\",\"index\"]\nform:1 ! Field [\"field\",\"item\",\"x\"]\n"
        };
        let advance = if cursor { "advance:0 ! AdvanceArray [\"cursor\",\"item\",\"done:0\"]\nadvance:1 ! Field [\"field\",\"item\",\"x\"]\n" } else { "" };
        let store = if write { "access:2 ! Write [\"field\",\"new\"]\n" } else { "" };
        let text = format!(r#"{{"session":"places","entry":"main","layouts":{{"i32":"I32","bool":"Bool","point":{{"Record":{{"x":"i32"}}}},"points":{{"Array":"point"}}}},"resources":{{"a":["points",[{{"x":23}},{{"x":81}}]]}},"components":{{}},"installed":[],"budget":45,"fuel":34}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"array":{{"Inout":"points"}},"item":{{"Inout":"point"}},"field":{{"Inout":"i32"}},"cursor":{{"ArrayCursor":["point",true]}},"index":{{"Value":"i32"}},"result":{{"Value":"i32"}},"new":{{"Value":"i32"}}}}}}
setup:0 - Resource ["array","a"]
setup:1 - Int ["index",{index}]
setup:2 - Int ["result",5]
setup:3 - Int ["new",42]
{projection}suspend:0 - Yield
{advance}{store}access:3 ! Read ["result","field"]
done:0 - Return "result""#);
        let program: Program = text.parse().unwrap();
        let mut reference = program.start().unwrap();
        let mut meter = FrameMeter { budget:45,fuel:34 };
        let mut world = Fast::default();
        world.declare(Kind::Resource(0),&Declaration {
            base:Layout::Array(Box::new(Layout::Record(vec![(0,Layout::Word)]))),extensions:vec![],
        });
        let root = world.resource(0,&Value::Array(vec![record(23),record(81)]));
        let reference_root = ReferencePlace { root:Root::Resource("a".into()),path:vec![] };
        let mut places = [root.clone(),root.clone(),root.clone()];
        let mut values = [Value::Word(5),Value::Word(42)];
        let mut cursors = [None];
        let mut frame = [index as u64];
        let instruction = |name, dst, left, imm, site| Instruction { opcode:opcode(name),dst,left,imm,site,..Default::default() };
        let mut code = if cursor { vec![("form",instruction("PlaceOpenArray",0,0,0,0))] } else {
            vec![("form",instruction("PlaceIndex",1,0,0,0)),("form",instruction("PlaceField",2,1,0,1))]
        };
        code.push(("suspend",instruction("Yield",0,0,0,0)));
        let advance_at = code.len();
        if cursor {
            code.push(("advance",instruction("PlaceAdvanceArray",1,0,0,0)));
            code.push(("advance",instruction("PlaceField",2,1,0,1)));
        }
        if write { code.push(("access",instruction("PlaceWrite",2,1,0,2))); }
        code.push(("access",instruction("PlaceRead",0,2,0,3)));
        if cursor { code[advance_at].1.imm = code.len() as u64; }
        code.push(("done",Instruction { opcode:opcode("Return"),flags:1,..Default::default() }));
        let instructions: Vec<_> = code.iter().map(|(_,instruction)| *instruction).collect();
        let mut context = Context { code:instructions.as_ptr(),budget:45,fuel:34,..Default::default() };
        for segment in [6,9] {
            let frame_number = reference.frame;
            let expected = reference.advance_metered(&program,&mut Vec::new(),&mut meter,segment).unwrap();
            world.begin();
            let actual = loop {
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                if status != PLACE_BRIDGE { break Ok(status); }
                let instruction = instructions[context.pc as usize];
                let operation = ops.iter().find(|(opcode,_)| *opcode == instruction.opcode).unwrap().1;
                #[cfg(c34_region)]
                if array_pages && matches!(operation,Operation::Index) {
                    match super::region::array_index(&world,&places[instruction.left as usize],frame[instruction.right as usize] as i32,instruction.site,opcode) {
                        Ok(item) => { places[instruction.dst as usize] = item; context.pc += 1; continue; }
                        Err(fault) => break Err(fault),
                    }
                }
                #[cfg(c34_region)]
                if array_pages && matches!(operation,Operation::Read | Operation::Write) {
                    let store = matches!(operation,Operation::Write);
                    let field = &places[(if store { instruction.dst } else { instruction.left }) as usize];
                    let input = if store {
                        let Value::Word(word) = values[instruction.left as usize] else { unreachable!() };
                        Some(word)
                    } else { None };
                    match super::region::array_access(&mut world,&root,field,input,instruction.site,opcode) {
                        Ok(word) => {
                            if !store { values[instruction.dst as usize] = Value::Word(word); }
                            context.pc += 1;
                            continue;
                        }
                        Err(fault) => break Err(fault),
                    }
                }
                match service(operation,&mut world,instruction,&mut frame,&mut places,&mut values,&mut cursors,context.pc) {
                    Ok(pc) => context.pc = pc,
                    Err(fault) => break Err(fault),
                }
            };
            assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
            match expected {
                Ok(Status::Suspended) => {
                    assert_eq!(actual,Ok(11));
                    world.finish(false);
                    context.pc += 1;
                    let config = &program.config;
                    match edit {
                        "keep" => {}
                        "tail" | "erase" => {
                            let erased = i32::from(edit == "tail");
                            world.edit(&root,&Edit::Erase(erased)).unwrap();
                            reference.world.resize(&reference_root,erased,None,config).unwrap();
                        }
                        "clear" | "replace" => {
                            let records = if edit == "clear" { vec![] } else { vec![record(99)] };
                            let expected = if edit == "clear" { json!([]) } else { json!([{"x":99}]) };
                            world.edit(&root,&Edit::Write(Value::Array(records))).unwrap();
                            reference.world.write(&reference_root,"points",&expected,config).unwrap();
                        }
                        "append" => {
                            world.array_push(&root,record(99)).unwrap();
                            reference.world.resize(&reference_root,2,Some(("point",&json!({"x":99}))),config).unwrap();
                        }
                        _ => unreachable!("未知编辑"),
                    }
                }
                Ok(Status::Done(expected)) => {
                    assert_eq!(actual,Ok(8));
                    assert_eq!(values[0],Value::Word(expected.as_u64().unwrap()));
                    world.finish(false);
                    break;
                }
                Err(fault) => {
                    assert_eq!((actual,frame_number,segment,code[context.pc as usize].0,context.site),
                               (Err(fault.kind),fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                    world.finish(true);
                    faults += 1;
                    break;
                }
                _ => panic!("位置裁判出口不符"),
            }
        }
        let Value::Array(records) = world.read(&root).unwrap() else { panic!("资源不是数组"); };
        let result: Vec<_> = records.into_iter().map(|record| {
            let Value::Record(record) = record else { panic!("元素不是记录"); };
            let Value::Word(word) = record[&0] else { panic!("字段不是机器字"); };
            json!({"x":word})
        }).collect();
        assert_eq!(json!(result),reference.world.read(&reference_root).unwrap());
        cases += 1;
    }
    if array_pages { json!({"array_pages":cases,"array_page_faults":faults,"arch":std::env::consts::ARCH}) }
    else { json!({"linked_place":cases,"place_faults":faults,"arch":std::env::consts::ARCH}) }
}
