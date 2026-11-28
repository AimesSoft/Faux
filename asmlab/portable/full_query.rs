use super::{Context, Instruction, lab_full};
use faux_exec::{ir::Program, model::Fault, reference::{FrameMeter, Operand, Status}};
use faux_runtime::{Cursor, Declaration, Fast, Kind, Layout, Query, Row, Value};
use serde_json::json;

const QUERY_OPEN: u32 = 14;
const QUERY_ADVANCE: u32 = 15;

struct RuntimeCursor {
    outer: Cursor,
    pairs: bool,
    pair: Option<(Cursor, u64, Cursor)>,
}

enum QueryRows {
    Single(Row),
    Pair(Row, Row),
}

impl RuntimeCursor {
    fn advance(&mut self, world: &Fast) -> Option<QueryRows> {
        if !self.pairs {
            return world.row(&mut self.outer).map(QueryRows::Single);
        }
        loop {
            if let Some((snapshot, born, inner)) = &mut self.pair {
                let mut left = snapshot.clone();
                if let Some(row) = world.row(&mut left).filter(|row| row.born == *born)
                    && let Some(right) = world.row(inner)
                {
                    return Some(QueryRows::Pair(row, right));
                }
            }
            let snapshot = self.outer.clone();
            let born = world.next_born(&mut self.outer)?;
            self.pair = Some((snapshot, born, self.outer.clone()));
        }
    }
}

fn service(world: &mut Fast, plans: &[Query], cursors: &mut [Option<RuntimeCursor>],
           context: &mut Context, instruction: Instruction, exit: u32) -> Option<QueryRows> {
    match exit {
        QUERY_OPEN => {
            let outer = world.open(&plans[instruction.imm as usize]);
            cursors[instruction.dst as usize] = Some(RuntimeCursor {
                outer, pairs: instruction.flags & 1 != 0, pair: None,
            });
            context.pc += 1;
            None
        }
        QUERY_ADVANCE => {
            let rows = cursors[instruction.left as usize].as_mut().unwrap().advance(world);
            context.pc = if rows.is_some() { context.pc + 1 } else { instruction.imm as u32 };
            rows
        }
        _ => unreachable!("不是查询出口"),
    }
}

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    let terms = json!([["value","Write"],["hint","Optional"],["blocked","Without"]]);
    let mut cases = 0;
    let mut rows_checked = 0;
    let mut faults = 0;
    for pairs in [false, true] {
        for (edit, fuel) in [(false,40),(true,40),(false,0)] {
            let mut slots = json!({"query":{"QueryCursor":[terms,pairs]},"result":{"Value":"i32"}});
            let mut bindings = Vec::new();
            for suffix in if pairs { &['a','b'][..] } else { &['a'][..] } {
                for (prefix, ty) in [
                    ("entity",json!({"Value":"entity"})),
                    ("required",json!({"Inout":"i32"})),
                    ("optional",json!({"Value":"optional<i32>"})),
                ] {
                    let name = format!("{prefix}{suffix}");
                    slots[&name] = ty;
                    bindings.push(name);
                }
            }
            let installed: Vec<_> = (1..=6).map(|born| json!([born,"value",born*10])).collect();
            let text = format!(r#"{{"session":"query","entry":"main","layouts":{{"entity":"Entity","i32":"I32","bool":"Bool","unit":{{"Record":{{}}}},"optional<i32>":{{"Sum":{{"some":"i32","none":"unit"}}}}}},"resources":{{}},"components":{{"value":"i32","hint":"i32","blocked":"i32"}},"installed":{installed},"before_resume":null,"budget":45,"fuel":{fuel}}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{slots},"owner":"patch","lower":null}}
setup:0 - Int ["result",7]
open:1 - OpenQuery ["query",{terms},{pairs}]
open:2 - Yield
advance:3 - AdvanceQuery ["query",{bindings},"done:0"]
body:4 - Yield
loop:5 ! Back "advance:3"
done:0 - Return "result""#, installed=json!(installed), bindings=json!(bindings));
            let program: Program = text.parse().unwrap();
            let mut reference = program.start().unwrap();
            let mut world = Fast::default();
            for id in 0..3 {
                world.declare(Kind::Component(id),&Declaration {base:Layout::Word,extensions:vec![]});
            }
            for born in 1..=6 {
                assert_eq!(world.spawn(),born);
                world.install(born,0,&Value::Word(born*10)).unwrap();
            }
            let plans = [Query { required:vec![0], optional:vec![1], without:vec![2] }];
            let mut cursors = [None];
            let code = [
                Instruction { opcode:opcode("Int"), flags:1, imm:7, ..Default::default() },
                Instruction { opcode:opcode("QueryOpen"), flags:pairs.into(), site:1, ..Default::default() },
                Instruction { opcode:opcode("Yield"), site:2, ..Default::default() },
                Instruction { opcode:opcode("QueryAdvance"), site:3, imm:6, ..Default::default() },
                Instruction { opcode:opcode("Yield"), site:4, ..Default::default() },
                Instruction { opcode:opcode("Back"), flags:1, site:5, imm:3, ..Default::default() },
                Instruction { opcode:opcode("Return"), flags:1, ..Default::default() },
            ];
            let mut meter = FrameMeter { budget:45, fuel };
            let mut context = Context { code:code.as_ptr(), budget:45, fuel, ..Default::default() };
            let mut frame = [0];
            for segment in 10.. {
                let reference_frame = reference.frame;
                let expected = reference.advance_metered(&program,&mut Vec::new(),&mut meter,segment).unwrap();
                let mut bindings = None;
                let status = loop {
                    let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                    if !matches!(status, QUERY_OPEN | QUERY_ADVANCE) { break status; }
                    let instruction = code[context.pc as usize];
                    bindings = service(&mut world,&plans,&mut cursors,&mut context,instruction,status);
                };
                match expected {
                    Ok(Status::Suspended) => {
                        assert_eq!(status,11);
                        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
                        if context.pc == 4 {
                            let slots = &reference.task.segments.last().unwrap().slots;
                            let mut compare = |suffix: char, row: Row| {
                                assert_eq!(slots[&format!("entity{suffix}")],Operand::Data(json!(row.born)));
                                let Operand::Place(required) = &slots[&format!("required{suffix}")] else {
                                    panic!("必需组件不是位置");
                                };
                                assert_eq!(world.read(&row.required[0]).unwrap(),Value::Word(reference.world.read(required).unwrap().as_u64().unwrap()));
                                let optional = row.optional[0].as_ref().map_or_else(|| json!({"none":{}}), |value| {
                                    let Value::Word(word) = value else { panic!("可选组件不是标量"); };
                                    json!({"some":word})
                                });
                                assert_eq!(slots[&format!("optional{suffix}")],Operand::Data(optional));
                            };
                            match bindings.unwrap() {
                                QueryRows::Single(row) => compare('a',row),
                                QueryRows::Pair(left,right) => { compare('a',left); compare('b',right); }
                            }
                            rows_checked += 1;
                        } else {
                            assert_eq!(context.pc,2);
                            assert!(bindings.is_none());
                        }
                        if edit && segment == 11 {
                            world.detach(2,0).unwrap();
                            world.install(2,0,&Value::Word(200)).unwrap();
                            world.install(3,2,&Value::Word(1)).unwrap();
                            world.destroy(4).unwrap();
                            world.install(1,1,&Value::Word(901)).unwrap();
                            world.install(5,1,&Value::Word(905)).unwrap();
                            let newborn = world.spawn();
                            world.install(newborn,0,&Value::Word(70)).unwrap();
                            reference.world.detach(2,"value").unwrap();
                            for (born,key,word) in [(2,"value",200),(3,"blocked",1),(1,"hint",901),(5,"hint",905)] {
                                reference.world.install(born,key,&json!(word),&program.config).unwrap();
                            }
                            reference.world.destroy(4);
                            assert_eq!(reference.world.spawn().unwrap(),newborn);
                            reference.world.install(newborn,"value",&json!(70),&program.config).unwrap();
                        }
                        context.pc += 1;
                    }
                    Ok(Status::Done(result)) => {
                        assert_eq!((status,context.pc,context.result),(8,6,result.as_u64().unwrap()));
                        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
                        assert!(bindings.is_none());
                        break;
                    }
                    Err(fault) => {
                        assert_eq!((status,context.pc),(5,5));
                        assert_eq!((Fault::FuelExhausted,reference_frame,segment,"loop",context.site),
                                   (fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                        assert_eq!((context.budget + 1,context.fuel),(meter.budget,meter.fuel));
                        faults += 1;
                        break;
                    }
                    _ => panic!("查询裁判出口不符"),
                }
            }
            cases += 1;
        }
    }
    json!({"linked_query":cases,"query_rows":rows_checked,"query_faults":faults,"arch":std::env::consts::ARCH})
}
