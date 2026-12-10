use faux_exec::{model::Fault, number::{Number, NumericOp, Overflow}, ir::Program, reference::{FrameMeter, Status}};
use serde_json::{Value, json};

#[repr(C)]
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(default)]
struct Instruction { opcode: u32, dst: u32, left: u32, right: u32, site: u32, bits: u32, sign: u32, flags: u32, imm: u64 }
#[repr(C)]
struct Slot { stamp: *const u64, expected: u64, word: *mut u64, writable: *const u8 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Link { offset: u32, resume: u32, dst: u32 }
#[repr(C)]
struct WordRows { words: *const u64, count: u64 }
#[repr(C)]
struct PlaceKey { path: *const u64, root: u64, length: u32 }
#[repr(C)]
struct InoutWindow { sources: *const u32, count: u32 }
#[repr(C)]
#[derive(serde::Deserialize)]
struct PageView { first: u32, stride: u32, count: u32 }
#[repr(C)]
#[derive(Default)]
struct Context { code: *const Instruction, slots: *const Slot, pc: u32, site: u32, budget: u64, fuel: u64, links: *mut Link, depth: u32, offset: u32, result: u64, rows: *const WordRows, places: *const PlaceKey, windows: *const InoutWindow, pages: *const PageView, region: *const std::ffi::c_void }
unsafe extern "C" { fn lab_full(context: &mut Context, frame: *mut u64) -> u32; }

pub type Serial = u64;
mod record_page {
    include!(env!("C34_RECORD_PAGE"));

    pub(super) fn slots(page: &mut RecordPage, writable: &u8) -> [super::Slot; 2] {
        assert_eq!(page.width, 2);
        let words = page.row_mut(0).as_mut_ptr();
        let stamp = &page.witnesses[0];
        std::array::from_fn(|column| super::Slot { stamp, expected:0, word:unsafe { words.add(column) }, writable })
    }
}

fn page_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    use record_page::RecordPage;
    let mut cases = 0;
    for stale in [false,true] {
        let erase = if stale { "erase:0 ! Erase [\"array\",\"index\"]\n" } else { "" };
        let text = format!(r#"{{"session":"page","entry":"main","layouts":{{"i32":"I32","bool":"Bool","point":{{"Record":{{"x":"i32","y":"i32"}}}},"points":{{"Array":"point"}}}},"resources":{{"a":["points",[{{"x":23,"y":81}}]]}},"components":{{}},"installed":[],"before_resume":null,"budget":5,"fuel":4}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"array":{{"Inout":"points"}},"record":{{"Inout":"point"}},"field":{{"Inout":"i32"}},"index":{{"Value":"i32"}},"v":{{"Value":"i32"}}}}}}
root:0 - Resource ["array","a"]
root:1 - Int ["index",0]
index:0 ! Index ["record","array","index"]
field:0 ! Field ["field","record","x"]
value:0 - Int ["v",42]
write:0 ! Write ["field","v"]
{erase}read:0 ! Read ["v","field"]
done:0 - Return "v""#);
        let program: Program = text.parse().unwrap();
        let mut state = program.start().unwrap();
        let checkpoint = state.clone();
        let mut meter = FrameMeter { budget:5, fuel:4 };
        let expected = state.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap();

        let mut page = RecordPage::new(2);
        page.replace(0,11,&[23,81]);
        let code = [
            Instruction { opcode:opcode("Index"), dst:2, right:1, flags:1, ..Default::default() },
            Instruction { opcode:opcode("Field"), dst:4, left:2, flags:1, ..Default::default() },
            Instruction { opcode:opcode("Write"), dst:4, flags:1, ..Default::default() },
            Instruction { opcode:opcode("Resource"), ..Default::default() },
            Instruction { opcode:opcode("Read"), left:4, flags:1, ..Default::default() },
            Instruction { opcode:opcode("Return"), flags:1, ..Default::default() },
        ];
        let mut frame = [42,0,0,0,0,0];
        let pages = [PageView { first:0, stride:2, count:1 }];
        let mut context = Context { code:code.as_ptr(), pages:pages.as_ptr(), budget:5, fuel:4, ..Default::default() };
        let clean = 0;
        let writable = 1;
        let slots = record_page::slots(&mut page,&clean);
        context.slots = slots.as_ptr();
        assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },7);
        assert_eq!((context.pc,page.row(0),frame[5]),(2,&[23,81][..],11));

        let mut undo = Vec::new();
        let backup = page.backup(&mut undo);
        let slots = record_page::slots(&mut page,&writable);
        context.slots = slots.as_ptr();
        assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },3);
        assert_eq!((context.pc,page.row(0),page.witness(0)),(3,&[42,81][..],Some(11)));

        if stale { page.remove(0); }
        let slots = record_page::slots(&mut page,&writable);
        context.slots = slots.as_ptr();
        context.pc = 4;
        frame[0] = 66;
        let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
        match expected {
            Ok(Status::Done(value)) => assert_eq!((status,context.pc,context.result),(8,5,word(&value))),
            Err(fault) => {
                assert_eq!((status,context.pc,frame[0]),(6,4,66));
                assert_eq!((Fault::InvalidLocation,0,7,"read",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                page.restore(backup,&undo);
                assert!(page.matches(0,11));
                assert_eq!(page.row(0),&[23,81]);
                assert_eq!(state,checkpoint);
            }
            _ => panic!("非预期页裁判出口"),
        }
        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
        cases += 1;
    }
    cases
}

fn array_cursor_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    use record_page::RecordPage;
    for (items, erase) in [(&[][..], false), (&[json!({"x":23,"y":81})][..], false), (&[json!({"x":23,"y":81})][..], true)] {
        let edit = if erase { "edit:0 ! Erase [\"array\",\"index\"]\n" } else { "" };
        let text = format!(r#"{{"session":"array_cursor","entry":"main","layouts":{{"i32":"I32","bool":"Bool","point":{{"Record":{{"x":"i32","y":"i32"}}}},"points":{{"Array":"point"}}}},"resources":{{"a":["points",{}]}},"components":{{}},"installed":[],"before_resume":null,"budget":5,"fuel":4}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"array":{{"Inout":"points"}},"cursor":{{"ArrayCursor":["point",true]}},"record":{{"Inout":"point"}},"field":{{"Inout":"i32"}},"index":{{"Value":"i32"}},"v":{{"Value":"i32"}}}}}}
root:0 - Resource ["array","a"]
root:1 - Int ["index",0]
root:2 - Int ["v",5]
open:0 ! OpenArray ["cursor","array",true]
{edit}advance:0 ! AdvanceArray ["cursor","record","done:0"]
field:0 ! Field ["field","record","x"]
read:0 ! Read ["v","field"]
again:0 ! AdvanceArray ["cursor","record","done:0"]
extra:0 ! Todo
done:0 - Return "v""#,json!(items));
        let program: Program = text.parse().unwrap();
        let mut state = program.start().unwrap();
        let mut meter = FrameMeter { budget:5, fuel:4 };
        let expected = state.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap().unwrap();
        let code = [
            Instruction { opcode:opcode("OpenArray"), flags:1, ..Default::default() },
            Instruction { opcode:opcode(if erase {"Erase"} else {"Mark"}), ..Default::default() },
            Instruction { opcode:opcode("AdvanceArray"), dst:2, flags:1, imm:7, ..Default::default() },
            Instruction { opcode:opcode("Field"), dst:4, left:2, flags:1, ..Default::default() },
            Instruction { opcode:opcode("Read"), dst:6, left:4, flags:1, ..Default::default() },
            Instruction { opcode:opcode("AdvanceArray"), dst:2, flags:1, imm:7, ..Default::default() },
            Instruction { opcode:opcode("Todo"), ..Default::default() },
            Instruction { opcode:opcode("Return"), left:6, flags:1, ..Default::default() },
        ];
        let mut page = RecordPage::new(2);
        page.replace(0,11,&[23,81]);
        let writable = 0;
        let mut pages = [PageView { first:0, stride:2, count:items.len() as u32 }];
        let slots = record_page::slots(&mut page,&writable);
        let mut context = Context { code:code.as_ptr(), pages:pages.as_ptr(), slots:slots.as_ptr(), budget:5, fuel:4, ..Default::default() };
        let mut frame = [91,92,93,94,95,96,5];
        if erase {
            assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },3);
            assert_eq!((context.pc,frame[0],frame[1]),(1,0,0));
            page.remove(0);
            pages[0].count = 0;
            let slots = record_page::slots(&mut page,&writable);
            context.pages = pages.as_ptr();
            context.slots = slots.as_ptr();
            context.pc = 2;
            assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
        } else {
            assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
        }
        let advanced = !items.is_empty() && !erase;
        assert_eq!((context.pc,Status::Done(json!(context.result)),context.budget,context.fuel),(7,expected,meter.budget,meter.fuel));
        assert_eq!((frame[1],frame[2],frame[3]),if advanced {(1,0,11)} else {(0,93,94)});
    }
    3
}

fn step_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    let mut cases = 0;
    for owned in [false,true] {
        for (start, increment, limit) in [(0,1,1),(i32::MAX-1,2,i32::MAX)] {
            for budget in 0..3 {
                for fuel in 0..3 {
                    let owner = if owned { "\"patch\"" } else { "null" };
                    let text = format!(r#"{{"session":"step","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":{budget},"fuel":{fuel}}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"v":{{"Value":"i32"}},"inc":{{"Value":"i32"}},"limit":{{"Value":"i32"}},"more":{{"Value":"bool"}}}},"owner":{owner},"lower":null}}
entry:0 - Int ["v",{start}]
entry:1 - Int ["inc",{increment}]
entry:2 - Int ["limit",{limit}]
head:0 - Less ["more","v","limit"]
head:1 - Branch ["more","step:0","exit:0"]
step:0 ! Add ["v","v","inc"]
step:1 ! Back "head:0"
exit:0 - Return "v"
"#);
                    let program: Program = text.parse().unwrap();
                    let mut meter = FrameMeter { budget, fuel };
                    let mut trace = Vec::new();
                    let expected = program.start().unwrap().advance_metered(&program, &mut trace, &mut meter, 4).unwrap();
                    let code = [Instruction { opcode:opcode("Mark"), ..Default::default() }, Instruction { opcode:opcode("Step"), dst:0, left:1, right:2, flags:owned.into(), imm:1, ..Default::default() }, Instruction { opcode:opcode("Return"), site:2, ..Default::default() }];
                    let mut frame = [start as u64,increment as u64,limit as u64];
                    let mut context = Context { code:code.as_ptr(), budget, fuel, ..Default::default() };
                    let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                    match expected {
                        Ok(Status::Done(value)) => assert_eq!((status,context.pc,frame[0],context.budget,context.fuel),(3,2,word(&value),meter.budget,meter.fuel)),
                        Err(fault) => {
                            let (kind, expected_budget, expected_word) = match status {
                                1 => (Fault::Overflow,budget,start as u64),
                                4 => (Fault::Abandoned,budget,1),
                                5 => (Fault::FuelExhausted,budget-1,1),
                                _ => panic!("非预期故障出口"),
                            };
                            assert_eq!((kind,0,4,"step",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                            assert_eq!((context.pc,context.budget,context.fuel,frame[0]),(1,expected_budget,fuel,expected_word));
                        }
                        _ => panic!("非预期裁判出口"),
                    }
                    cases += 1;
                }
            }
        }
    }
    cases
}

fn transfer_cases(opcode: &impl Fn(&str) -> u32) -> (usize, usize) {
    let mut cases = 0;
    let mut direct = 0;
    for (name, owned) in [("Call",false),("Call",true),("Next",true),("ChargeNext",true)] {
        for budget in 0..3 {
            for fuel in 0..3 {
                let owner = if owned { "\"patch\"" } else { "null" };
                let operation = match name {
                    "Call" => r#"Call ["v","body",{"x":"v"}]"#,
                    "Next" => r#"Next ["v",{}]"#,
                    _ => "ChargeNext",
                };
                let lower = if name == "Next" { "\"body\"" } else { "null" };
                let body = if name == "Call" {
                    r#"region body {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{}}
body:0 - Return "x""#
                } else {
                    r#"region body {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}}}
body:0 - Int ["x",42]
body:1 - Return "x""#
                };
                let text = format!(r#"{{"session":"transfer","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":{budget},"fuel":{fuel}}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"v":{{"Value":"i32"}}}},"owner":{owner},"lower":{lower}}}
entry:0 - Int ["v",42]
transfer:20 ! {operation}
exit:0 - Return "v"
{body}"#);
                let program: Program = text.parse().unwrap();
                let mut meter = FrameMeter { budget, fuel };
                let expected = program.start().unwrap().advance_metered(&program,&mut Vec::new(),&mut meter,5).unwrap();
                let code = [Instruction { opcode:opcode(name), flags:2 | u32::from(owned), site:20, ..Default::default() }, Instruction { opcode:opcode("Return"), site:23, ..Default::default() }];
                let mut frame = [42];
                let mut context = Context { code:code.as_ptr(), budget, fuel, ..Default::default() };
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                match &expected {
                    Ok(Status::Done(value)) => {
                        let (exit,pc,site) = if name == "ChargeNext" { (3,1,23) } else { (9,0,22) };
                        assert_eq!((status,context.pc,context.site,context.budget,context.fuel,frame[0]),(exit,pc,site,meter.budget,meter.fuel,word(value)));
                    }
                    Err(fault) => {
                        let (kind, remaining) = match status { 4 => (Fault::Abandoned,budget), 5 => (Fault::FuelExhausted,budget-1), _ => panic!("非预期调用出口") };
                        assert_eq!((kind,0,5,"transfer",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                        assert_eq!((context.pc,context.budget,context.fuel,frame[0]),(0,remaining,fuel,42));
                    }
                    _ => panic!("非预期调用裁判出口"),
                }
                if name != "ChargeNext" {
                    let code = [
                        Instruction { opcode:opcode(name), dst:0, left:1, flags:6 | u32::from(owned), site:20, imm:2, ..Default::default() },
                        Instruction { opcode:opcode("Return"), flags:1, site:23, ..Default::default() },
                        Instruction { opcode:opcode("Return"), flags:1, site:24, ..Default::default() },
                    ];
                    let mut links = [Link::default();1];
                    let mut context = Context { code:code.as_ptr(), links:links.as_mut_ptr(), budget, fuel, ..Default::default() };
                    let mut frame = [99,42];
                    let generated = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                    if let Ok(Status::Done(value)) = expected {
                        assert_eq!((generated,context.pc,context.result,context.budget,context.fuel),(8,1,word(&value),meter.budget,meter.fuel));
                        assert_eq!((links[0].resume,frame),(1,[42,42]));
                    } else {
                        assert_eq!((generated,context.pc,context.site,context.budget,context.fuel),(status,0,context.site,if status == 5 {budget-1} else {budget},fuel));
                        assert_eq!((context.site,links[0].resume,frame),(21,0,[99,42]));
                    }
                    assert_eq!((context.depth,context.offset),(0,0));
                    direct += 1;
                }
                cases += 1;
            }
        }
    }
    (cases,direct)
}

fn inout_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    let mut cases = 0;
    for name in ["Call", "Next", "GuardInout"] {
        for relation in ["same", "prefix", "sibling", "root"] {
            for (budget,fuel) in [(0,0),(1,0),(1,1)] {
                let (project,right,kind) = match relation {
                    "prefix" => ("", "a", "record"),
                    "same" => ("projection:1 ! Field [\"right\",\"a\",\"x\"]", "right", "i32"),
                    "sibling" => ("projection:1 ! Field [\"right\",\"a\",\"y\"]", "right", "i32"),
                    _ => ("projection:1 ! Field [\"right\",\"b\",\"x\"]", "right", "i32"),
                };
                let owner = if name == "Call" { "null" } else { "\"patch\"" };
                let lower = if name == "Next" { "\"body\"" } else { "null" };
                let operation = match name {
                    "Call" => format!(r#"Call ["v","body",{{"x":"left","y":"{right}"}}]"#),
                    "Next" => format!(r#"Next ["v",{{"x":"left","y":"{right}"}}]"#),
                    _ => format!(r#"GuardInout [["left","{right}"],true]"#),
                };
                let params = format!(r#"[["x",{{"Inout":"i32"}}],["y",{{"Inout":"{kind}"}}]]"#);
                let (entry, main_params, setup) = if name == "Next" {
                    let second = if kind == "record" { "b" } else { "field" };
                    ("entry", params.as_str(), format!(r#"region entry {{"signature":{{"params":[],"result":"i32"}},"slots":{{"a":{{"Inout":"record"}},"b":{{"Inout":"record"}},"left":{{"Inout":"i32"}},"field":{{"Inout":"i32"}},"v":{{"Value":"i32"}}}}}}
outer:0 - Resource ["a","a"]
outer:1 - Resource ["b","b"]
outer:2 ! Field ["left","a","x"]
outer:3 ! Field ["field","b","x"]
outer:4 ! Call ["v","main",{{"x":"left","y":"{second}"}}]
outer:7 - Return "v"
"#))
                } else { ("main", "[]", String::new()) };
                let initial_budget = budget + u64::from(name == "Next");
                let text = format!(r#"{{"session":"inout","entry":"{entry}","layouts":{{"i32":"I32","bool":"Bool","record":{{"Record":{{"x":"i32","y":"i32"}}}}}},"resources":{{"a":["record",{{"x":3,"y":5}}],"b":["record",{{"x":7,"y":9}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":{initial_budget},"fuel":{fuel}}}
{setup}region main {{"signature":{{"params":{main_params},"result":"i32"}},"slots":{{"a":{{"Inout":"record"}},"b":{{"Inout":"record"}},"left":{{"Inout":"i32"}},"right":{{"Inout":"i32"}},"v":{{"Value":"i32"}}}},"owner":{owner},"lower":{lower}}}
start:0 - Resource ["a","a"]
start:1 - Resource ["b","b"]
projection:0 ! Field ["left","a","x"]
{project}
value:0 - Int ["v",42]
transfer:20 ! {operation}
exit:0 - Return "v"
region body {{"signature":{{"params":{params},"result":"i32"}},"slots":{{"v":{{"Value":"i32"}}}}}}
body:0 - Int ["v",42]
body:1 - Return "v""#);
                let program: Program = text.replace("\n\n", "\n").parse().unwrap();
                let mut meter = FrameMeter { budget:initial_budget, fuel };
                let expected = program.start().unwrap().advance_metered(&program,&mut Vec::new(),&mut meter,8).unwrap();
                let flags = match name { "Call" => 8, "Next" => 9, _ => 3 };
                let code = [Instruction { opcode:opcode(name), flags, site:20, ..Default::default() }, Instruction { opcode:opcode("Return"), flags:1, left:2, ..Default::default() }];
                let sources = [0,1];
                let windows = [InoutWindow { sources:sources.as_ptr(), count:2 }];
                let left = [3];
                let right = [if relation == "sibling" {5} else {3}];
                let places = [PlaceKey { path:left.as_ptr(), root:1, length:1 }, PlaceKey { path:right.as_ptr(), root:if relation == "root" {2} else {1}, length:u32::from(relation != "prefix") }];
                let mut frame = [0,1,42];
                let mut context = Context { code:code.as_ptr(), windows:windows.as_ptr(), places:places.as_ptr(), budget, fuel, ..Default::default() };
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                match expected {
                    Ok(Status::Done(value)) => {
                        if name == "GuardInout" { assert_eq!((status,context.result),(8,word(&value))); }
                        else { assert_eq!((status,context.pc,context.site),(9,0,22)); }
                        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
                    }
                    Err(fault) => {
                        let kind = match status { 12 => Fault::OverlappingInout, 4 => Fault::Abandoned, 5 => Fault::FuelExhausted, _ => panic!("独占检查出口不符：{status}") };
                        assert_eq!((kind,0,8,"transfer",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                        assert_eq!((context.pc,context.budget,context.fuel),(0,budget-u64::from(status == 5),fuel));
                    }
                    _ => panic!("非预期裁判出口"),
                }
                cases += 1;
            }
        }
    }
    cases
}

fn child_fault(opcode: &impl Fn(&str) -> u32) {
    let text = r#"{"session":"child-fault","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}}}
call:0 ! Call ["v","body",{}]
done:0 - Return "v"
region body {"signature":{"params":[],"result":"i32"},"slots":{}}
child:4 ! Todo"#;
    let program: Program = text.parse().unwrap();
    let mut state = program.start().unwrap();
    let checkpoint = state.clone();
    let mut meter = FrameMeter { budget:1, fuel:0 };
    let fault = state.advance_metered(&program,&mut Vec::new(),&mut meter,6).unwrap().unwrap_err();
    let code = [
        Instruction { opcode:opcode("Call"), left:1, flags:6, imm:2, ..Default::default() },
        Instruction { opcode:opcode("Return"), flags:1, ..Default::default() },
        Instruction { opcode:opcode("Todo"), site:4, ..Default::default() },
    ];
    let mut links = [Link::default();1];
    let mut context = Context { code:code.as_ptr(), links:links.as_mut_ptr(), budget:1, ..Default::default() };
    let mut frame = [99,0];
    assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },10);
    assert_eq!((Fault::Todo,0,6,"child",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
    assert_eq!((context.pc,context.depth,context.offset,context.budget,context.fuel,frame[0]),(2,1,1,0,0,99));
    assert_eq!((state,meter.budget,meter.fuel),(checkpoint,1,0));
}

fn yield_case(opcode: &impl Fn(&str) -> u32) {
    let text = r#"{"session":"yield","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}}}
start:0 - Int ["v",42]
yield:4 - Yield
done:0 - Return "v""#;
    let program: Program = text.parse().unwrap();
    let mut state = program.start().unwrap();
    let mut meter = FrameMeter { budget:1, fuel:0 };
    let first = state.advance_metered(&program,&mut Vec::new(),&mut meter,0).unwrap().unwrap();
    let code = [
        Instruction { opcode:opcode("Int"), flags:1, imm:42, ..Default::default() },
        Instruction { opcode:opcode("Yield"), site:4, ..Default::default() },
        Instruction { opcode:opcode("Return"), flags:1, ..Default::default() },
    ];
    let mut context = Context { code:code.as_ptr(), budget:1, ..Default::default() };
    let mut frame = [0];
    assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },11);
    assert_eq!((first,context.pc,context.site,context.budget,context.fuel),(Status::Suspended,1,4,meter.budget,meter.fuel));
    let saved = ("done:0",frame[0]);
    assert_eq!(state.task.segments[0].point.to_string(),saved.0);
    let mut resumed_frame = [saved.1];
    let mut resumed = Context { code:code.as_ptr(), pc:2, budget:2, fuel:3, ..Default::default() };
    let mut meter = FrameMeter { budget:2, fuel:3 };
    let second = state.advance_metered(&program,&mut Vec::new(),&mut meter,0).unwrap().unwrap();
    assert_eq!(unsafe { lab_full(&mut resumed,resumed_frame.as_mut_ptr()) },8);
    assert_eq!((Status::Done(json!(resumed.result)),resumed.budget,resumed.fuel),(second,meter.budget,meter.fuel));
}

fn cursor_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    use faux_exec::{model::{Place, Root}, reference::{Event, Session}};
    let mut cases = 0;
    for (open, advance) in [("OpenFrozen","AdvanceFrozen"),("OpenInputs","AdvanceInput")] {
        for items in [&[][..], &[19][..], &[19,43][..]] {
            let rows = if open == "OpenFrozen" { format!(r#"["c","i32",{}]"#,json!(items)) } else { r#"["c","i32"]"#.to_owned() };
            let cursor_ty = if open == "OpenFrozen" { "FrozenCursor" } else { "InputCursor" };
            let text = format!(r#"{{"session":"cursor","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{"r":["i32",0]}},"components":{{}},"installed":[],"before_resume":null,"budget":0,"fuel":0}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"r":{{"Inout":"i32"}},"v":{{"Value":"i32"}},"c":{{"{cursor_ty}":"i32"}}}}}}
entry:0 - Resource ["r","r"]
entry:1 - Int ["v",5]
open:0 - {open} {rows}
cursor:0 - {advance} ["c",null,"done:0"]
cursor:1 - {advance} ["c","v","done:0"]
cursor:2 - {advance} ["c",null,"done:0"]
error:0 ! Todo
done:0 ! Write ["r","v"]
done:1 - Return "v""#);
            let program: Program = text.parse().unwrap();
            let mut session = Session::new(&program).unwrap();
            let input = if open == "OpenInputs" {
                std::iter::once(Event {layout:"bool".into(),value:json!(true)})
                    .chain(items.iter().map(|word| Event { layout:"i32".into(), value:json!(word) })).collect()
            } else { Vec::new() };
            session.step(&["main".into()],input,FrameMeter {budget:0,fuel:0}).unwrap().unwrap();
            let expected = session.world.read(&Place { root:Root::Resource("r".into()), path:Vec::new() }).unwrap();
            let code = [
                Instruction { opcode:opcode(open), flags:1, ..Default::default() },
                Instruction { opcode:opcode(advance), flags:1, imm:5, ..Default::default() },
                Instruction { opcode:opcode(advance), dst:2, flags:3, imm:5, ..Default::default() },
                Instruction { opcode:opcode(advance), flags:1, imm:5, ..Default::default() },
                Instruction { opcode:opcode("Todo"), ..Default::default() },
                Instruction { opcode:opcode("Return"), flags:1, left:2, ..Default::default() },
            ];
            let rows = [WordRows { words:items.as_ptr(), count:items.len() as u64 }];
            let mut context = Context { code:code.as_ptr(), rows:rows.as_ptr(), ..Default::default() };
            let mut frame = [99,97,5];
            assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
            assert_eq!((context.pc,context.result,context.budget,context.fuel,frame[1]),(5,word(&expected),0,0,items.len() as u64));
            cases += 1;
        }
    }
    cases
}

fn word(value: &Value) -> u64 {
    if let Some(boolean) = value.as_bool() { boolean as u64 }
    else if let Some(signed) = value.as_i64() { signed as u64 }
    else { value.as_u64().unwrap() }
}

fn number_tag(bits: u32, sign: bool, flags: u32) -> String {
    match flags {
        3 => "fix".into(),
        4 => format!("f{bits}"),
        _ => format!("{}{bits}", if sign { "i" } else { "u" }),
    }
}

fn linked_storage_case(opcode: &impl Fn(&str) -> u32) {
    let text = r#"{"session":"linked-storage","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"r":["i32",19]},"components":{},"installed":[],"before_resume":null,"budget":31,"fuel":13}
region main {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Inout":"i32"},"initial":{"Value":"i32"},"updated":{"Value":"i32"},"local":{"Inout":"i32"},"result":{"Value":"i32"}}}
init:0 - Resource ["r","r"]
init:1 ! Read ["initial","r"]
init:2 - Local ["local","initial"]
change:0 - Int ["updated",42]
change:1 ! Write ["local","updated"]
done:0 ! Read ["result","local"]
done:1 - Return "result""#;
    let program: Program = text.parse().unwrap();
    let mut state = program.start().unwrap();
    let mut meter = FrameMeter { budget:31, fuel:13 };
    let expected = state.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap().unwrap();
    let code = [
        Instruction { opcode:opcode("ResourceSlot"), ..Default::default() },
        Instruction { opcode:opcode("Read"), dst:2, flags:1, ..Default::default() },
        Instruction { opcode:opcode("LocalWord"), dst:3, left:2, ..Default::default() },
        Instruction { opcode:opcode("Int"), dst:4, imm:42, flags:1, ..Default::default() },
        Instruction { opcode:opcode("WriteLocalWord"), dst:3, left:4, ..Default::default() },
        Instruction { opcode:opcode("ReadLocalWord"), dst:5, left:3, ..Default::default() },
        Instruction { opcode:opcode("Return"), left:5, flags:1, site:1, ..Default::default() },
    ];
    let mut frame = [0;6];
    let (mut resource,stamp,writable) = (19,17,0);
    let slots = [Slot { stamp:&stamp, expected:stamp, word:&mut resource, writable:&writable }];
    let mut context = Context { code:code.as_ptr(), slots:slots.as_ptr(), budget:31, fuel:13, ..Default::default() };
    assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
    assert_eq!((context.pc,Status::Done(json!(context.result)),context.budget,context.fuel,resource,frame[2]),(6,expected,meter.budget,meter.fuel,19,19));
}

fn proved_place_case(opcode: &impl Fn(&str) -> u32, proved: &impl Fn(&str, &str) -> u32) {
    let code = [
        Instruction { opcode:opcode("ResourceSlot"), ..Default::default() },
        Instruction { opcode:proved("local_no_escape","Local"), dst:3, left:2, ..Default::default() },
        Instruction { opcode:proved("place_valid","Read"), dst:4, ..Default::default() },
        Instruction { opcode:proved("local_no_escape","Write"), dst:3, left:4, ..Default::default() },
        Instruction { opcode:proved("local_no_escape","Read"), dst:5, left:3, ..Default::default() },
        Instruction { opcode:proved("place_valid","Write"), left:2, site:17, ..Default::default() },
        Instruction { opcode:opcode("Return"), left:5, flags:1, site:18, ..Default::default() },
    ];
    let mut frame = [0,0,42,0,0,0];
    // 宿主保持资源字可访问，用不同的见证确认选中的读写段直接使用该字。
    let (mut original,mut backed_up,stamp,clean,writable) = (19,19,11,0,1);
    let slot = Slot { stamp:&stamp, expected:23, word:&mut original, writable:&clean };
    let mut context = Context { code:code.as_ptr(), slots:&slot, budget:31, fuel:13, ..Default::default() };
    assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },7);
    assert_eq!((context.pc,context.site,original,frame[5]),(5,17,19,19));
    let slot = Slot { stamp:&stamp, expected:23, word:&mut backed_up, writable:&writable };
    context.slots = &slot;
    assert_eq!(unsafe { lab_full(&mut context,frame.as_mut_ptr()) },8);
    assert_eq!((context.pc,context.site,context.result,context.budget,context.fuel,original,backed_up),
        (6,18,19,31,13,19,42));
}

fn guarded_charge_cases(opcode: &impl Fn(&str) -> u32, proved: &impl Fn(&str, &str) -> u32) -> usize {
    let mut cases = 0;
    for metered in [0,1] {
        let covered = proved("meter_covered","ChargeNext");
        let code = [
            Instruction { opcode:opcode("MeterGuard"), dst:3, right:1, bits:2, flags:metered, ..Default::default() },
            Instruction { opcode:opcode("Branch"), left:3, imm:2, right:5, ..Default::default() },
            Instruction { opcode:covered, flags:1, imm:1, ..Default::default() },
            Instruction { opcode:covered, flags:metered, imm:2, ..Default::default() },
            Instruction { opcode:opcode("Jump"), imm:8, ..Default::default() },
            Instruction { opcode:opcode("Back"), flags:1, imm:6, site:17, ..Default::default() },
            Instruction { opcode:opcode("Back"), flags:metered, imm:7, site:18, ..Default::default() },
            Instruction { opcode:opcode("Back"), flags:metered, imm:8, site:19, ..Default::default() },
            Instruction { opcode:opcode("Return"), flags:1, left:4, site:20, ..Default::default() },
        ];
        for (needed_fuel, inherited) in [(1,2), (u64::MAX,1)] {
            for budget in [0,1,2,3,4,u64::MAX] {
                for fuel in [0,1,2,3,4,u64::MAX] {
                    let mut frame = [3,needed_fuel,inherited,42,19];
                    let mut actual = Context { code:code.as_ptr(), budget, fuel, ..Default::default() };
                    let mut checked = Context { pc:5, ..actual };
                    let expected = unsafe { lab_full(&mut checked,frame.as_mut_ptr()) };
                    let status = unsafe { lab_full(&mut actual,frame.as_mut_ptr()) };
                    let required = needed_fuel.checked_add(if metered == 0 { 0 } else { inherited });
                    assert_eq!(frame[3],u64::from(budget >= 3 && required.is_some_and(|required| fuel >= required)));
                    assert_eq!((status,actual.pc,actual.site,actual.budget,actual.fuel,actual.result),
                        (expected,checked.pc,checked.site,checked.budget,checked.fuel,checked.result));
                    cases += 1;
                }
            }
        }
    }
    cases
}

fn typed_execution_cases(opcode: &impl Fn(&str) -> u32) -> usize {
    use faux_exec::abi::Layout;
    let tiny = Layout::Number(Number::integer(8,false,Overflow::Check));
    let saturated = Layout::Number(Number::integer(8,true,Overflow::Saturate));
    let wrapped = Layout::Number(Number::integer(8,false,Overflow::Wrap));
    let fixed = Layout::Number(Number::Fix);
    let float = Layout::Number(Number::F32);
    let cases = [
        ("Add_u8_Check", "Numeric", Some("Add"), &tiny, &tiny, &tiny, 255, 1),
        ("Mul_i8_Sat", "Numeric", Some("Mul"), &saturated, &saturated, &saturated, -128, 2),
        ("Shl_u8_Wrap", "Numeric", Some("Shl"), &wrapped, &Layout::I32, &wrapped, 1, 129),
        ("Shl_u8_Check", "Numeric", Some("Shl"), &tiny, &Layout::I32, &tiny, 1, -1),
        ("Shr_u8_Check", "Numeric", Some("Shr"), &tiny, &Layout::I32, &tiny, 255, 8),
        ("Div_fix", "Numeric", Some("Div"), &fixed, &fixed, &fixed, 1 << 32, 0),
        ("Rem_f32", "Numeric", Some("Rem"), &float, &float, &float, i64::from(3.5f32.to_bits()), i64::from(2.0f32.to_bits())),
        ("Ne_f32", "Numeric", Some("Ne"), &float, &float, &Layout::Bool, i64::from(f32::NAN.to_bits()), 0),
        ("Convert_i32_u8_Check", "Convert", None, &Layout::I32, &Layout::I32, &tiny, 256, 0),
        ("Convert_f32_fix", "Convert", None, &float, &Layout::I32, &fixed, i64::from((-1.5f32).to_bits()), 0),
    ];
    for (name, operation, kind, lhs, rhs, result, left, right) in &cases {
        let result_layout = if *result == &Layout::Bool { "bool" } else if kind.is_some() { "lhs" } else { "out" };
        let rhs_layout = if matches!(kind, Some("Shl" | "Shr")) { "i32" } else if kind.is_some() { "lhs" } else { "rhs" };
        let cfg = json!({"session":"typed-exec","entry":"main","layouts":{"i32":"I32","bool":"Bool","lhs":lhs,"rhs":rhs,"out":result},"resources":{"a":["lhs",left],"b":[rhs_layout,right]},"components":{},"installed":[],"before_resume":null,"budget":31,"fuel":13});
        let header = json!({"signature":{"params":[],"result":result_layout},"slots":{"a":{"Inout":"lhs"},"b":{"Inout":rhs_layout},"left":{"Value":"lhs"},"right":{"Value":rhs_layout},"out":{"Value":result_layout}}});
        let args = kind.map_or_else(|| json!(["out","left"]), |kind| json!(["out",kind,"left","right"]));
        let text = format!("{cfg}\nregion main {header}\nroot:0 - Resource [\"a\",\"a\"]\nroot:1 - Resource [\"b\",\"b\"]\nload:0 ! Read [\"left\",\"a\"]\nload:1 ! Read [\"right\",\"b\"]\noperation:2 ! {operation} {args}\ndone:0 - Return \"out\"");
        let program: Program = text.parse().unwrap();
        let mut state = program.start().unwrap();
        let mut meter = FrameMeter { budget:31, fuel:13 };
        let expected = state.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap();
        let code = [
            Instruction { opcode:opcode("Int"), flags:1, imm:*left as u64, ..Default::default() },
            Instruction { opcode:opcode("Int"), dst:1, flags:1, imm:*right as u64, ..Default::default() },
            Instruction { opcode:opcode(name), dst:2, right:1, site:2, ..Default::default() },
            Instruction { opcode:opcode("Return"), left:2, flags:1, ..Default::default() },
        ];
        let sites = ["load","load","operation","done"];
        let mut frame = [0,0,42];
        let mut context = Context { code:code.as_ptr(), budget:31, fuel:13, ..Default::default() };
        let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
        match expected {
            Ok(Status::Done(value)) => assert_eq!((status,context.pc,context.result),(8,3,word(&value))),
            Err(fault) => {
                let kind = match status { 1 => Fault::Overflow, 2 => Fault::DivideZero, _ => panic!("数值出口不符：{status}") };
                assert_eq!((kind,0,7,sites[context.pc as usize],context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                assert_eq!(frame[2],42);
            }
            _ => panic!("非预期数值裁判出口"),
        }
        assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
    }
    cases.len()
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 4 {
        micro::run();
        return;
    }
    let manifest: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap()).unwrap();
    let appended = ["Mul_fix_Wrap","Div_fix_Wrap","ReadValid","WriteValid","MeterGuard","ChargeUnchecked"];
    let first_appended = manifest.len()-appended.len();
    for (offset,name) in appended.into_iter().enumerate() {
        assert_eq!(manifest[first_appended+offset]["name"],name);
    }
    for entry in &manifest {
        if let Some(replaces) = entry["proof"]["replaces"].as_array() {
            for original in replaces {
                let original = original.as_str().unwrap();
                assert!(manifest.iter().any(|op| op["name"] == original), "清单的 {original} 替换源不存在");
            }
        }
    }
    let opcode = |name: &str| manifest.iter().find(|op| op["name"] == name).unwrap()["opcode"].as_u64().unwrap() as u32;
    let proved = |fact: &str, name: &str| {
        let mut variants = manifest.iter().filter(|op| op["proof"]["fact"] == fact
            && op["proof"]["replaces"].as_array().unwrap().iter().any(|original| original == name));
        let op = variants.next().unwrap_or_else(|| panic!("缺少 {name} 的 {fact} 段"));
        assert!(variants.next().is_none(), "{name} 的 {fact} 段不唯一");
        op["opcode"].as_u64().unwrap() as u32
    };
    #[cfg(c34_region)]
    if args.get(2).is_some_and(|arg| arg == "--array-window") {
        region::bench_scan(&opcode,&args[3],args[4].parse().unwrap());
        return;
    }
    let mut numbers = Vec::new();
    for bits in [8,16,32,64] {
        for sign in [false,true] {
            for (policy, flag) in [(Overflow::Check,0),(Overflow::Saturate,1),(Overflow::Wrap,2)] {
                let values = if sign {
                    let max = (1i64 << (bits-2)) + ((1i64 << (bits-2))-1);
                    vec![json!(-max-1),json!(-1),json!(0),json!(1),json!(7),json!(max)]
                } else {
                    vec![json!(0),json!(1),json!(7),json!(127),json!(u64::MAX >> (64-bits))]
                };
                numbers.push((Number::integer(bits,sign,policy), u32::from(bits), sign, flag, values));
            }
        }
    }
    numbers.push((Number::Fix,64,true,3,vec![json!(i64::MIN),json!(i64::MAX),json!(-4294967297i64),json!(0),json!(1),json!(4294967296u64)]));
    numbers.push((Number::F32,32,false,4,[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0., 0., 1.5, -2.25].map(|value| json!(value.to_bits())).to_vec()));
    numbers.push((Number::F64,64,false,4,[f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0., 0., 1.5, -2.25].map(|value| json!(value.to_bits())).to_vec()));
    let mut conversions = 0;
    let mut conversion_nan = 0;
    let mut typed_conversions = 0;
    for (source, source_bits, source_sign, source_flags, values) in &numbers {
        let source_kind = if *source_flags >= 3 { *source_flags } else { 0 };
        for (target, bits, sign, flags, _) in &numbers {
            let extra = [f64::MAX, -f64::MAX, 0.5 / 4294967296., -0.5 / 4294967296., 9223372036854775808., 18446744073709551616.].map(|value| json!(value.to_bits()));
            let extra = if *source == Number::F64 { &extra[..] } else { &[] };
            for value in values.iter().chain(extra) {
                let code = [
                    Instruction { opcode:opcode("Convert"), dst:1, right:source_bits | (u32::from(*source_sign)<<8) | (source_kind<<9), bits:*bits, sign:u32::from(*sign), flags:*flags, site:17, ..Default::default() },
                    Instruction { opcode:opcode("Return"), flags:1, left:1, site:18, ..Default::default() },
                ];
                let mut frame = [word(value),42];
                let mut context = Context { code:code.as_ptr(), budget:31, fuel:13, ..Default::default() };
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                let target_policy = ["_Check","_Sat","_Wrap","",""][*flags as usize];
                let name = format!("Convert_{}_{}{}", number_tag(*source_bits,*source_sign,*source_flags), number_tag(*bits,*sign,*flags), target_policy);
                check_typed(opcode(&name),code,[word(value),42],status,&context,frame);
                typed_conversions += 1;
                let expected = source.convert(value,*target);
                match expected {
                    Ok(result) => {
                        let result = word(&result);
                        if (*target == Number::F32 && f32::from_bits(result as u32).is_nan()) || (*target == Number::F64 && f64::from_bits(result).is_nan()) {
                            assert_eq!((status,context.pc,context.site,frame[1]),(3,0,17,42));
                            conversion_nan += 1;
                        } else {
                            assert_eq!((status,context.pc,context.site,context.result),(8,1,18,result),"{source:?} → {target:?}: {value}");
                            conversions += 1;
                        }
                    }
                    Err(Fault::Overflow) => {
                        assert_eq!((status,context.pc,context.site,frame[1]),(1,0,17,42));
                        conversions += 1;
                    }
                    Err(other) => panic!("非预期转换故障：{other:?}"),
                }
                assert_eq!((context.budget,context.fuel),(31,13));
            }
        }
    }
    let ops = [NumericOp::Add,NumericOp::Sub,NumericOp::Mul,NumericOp::Div,NumericOp::Rem,NumericOp::Shl,NumericOp::Shr,NumericOp::Eq,NumericOp::Ne,NumericOp::Lt,NumericOp::Le,NumericOp::Gt,NumericOp::Ge];
    let mut checked = 0;
    let mut deferred = 0;
    let mut typed_numeric = 0;
    let mut proved_numeric = 0;
    let shifts = [i32::MIN,-129,-128,-1,0,1,7,8,15,16,31,32,63,64,127,128,129,i32::MAX].map(|n| json!(n));
    let wide_shifts = [0,1,127,128,129,1u64<<32,1u64<<63,u64::MAX].map(|n| json!(n));
    for (number,bits,sign,flags,values) in numbers {
        for (index, operation) in ops.into_iter().enumerate() {
            if flags >= 3 && operation.shift() { continue; }
            for left in &values {
                let right_values = if operation.shift() { &shifts[..] } else { &values[..] };
                let unsigned_values = if operation.shift() { &wide_shifts[..] } else { &[] };
                for (right,unsigned_count) in right_values.iter().map(|n| (n,false)).chain(unsigned_values.iter().map(|n| (n,true))) {
                    let code = [Instruction { opcode: opcode("Numeric"), dst: 2, left: 0, right:1, site: 7, bits, sign: u32::from(sign) | (u32::from(unsigned_count)<<1), flags, imm: index as u64 }, Instruction { opcode: opcode("Return"), site: 8, ..Default::default() }];
                    let mut context = Context { code:code.as_ptr(), budget:123, fuel:456, ..Default::default() };
                    let mut frame = [word(left),word(right),42];
                    let result = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                    let op = ["Add","Sub","Mul","Div","Rem","Shl","Shr","Eq","Ne","Lt","Le","Gt","Ge"][index];
                    let policy = if flags < 3 && index < 7 { ["_Check","_Sat","_Wrap"][flags as usize] } else { "" };
                    let suffix = if unsigned_count { "_U64Count" } else { "" };
                    let name = format!("{op}_{}{}{}",number_tag(bits,sign,flags),policy,suffix);
                    check_typed(opcode(&name),code,[word(left),word(right),42],result,&context,frame);
                    typed_numeric += 1;
                    if matches!(flags, 0 | 3) && !operation.comparison() && result != 1 {
                        check_typed(proved("no_overflow",&name),code,[word(left),word(right),42],result,&context,frame);
                        proved_numeric += 1;
                    }
                    let expected = number.binary(operation,left,right);
                    match expected {
                        Ok(value) => {
                            let bits_value = word(&value);
                            if flags==4 && !operation.comparison() && if bits==32 { f32::from_bits(bits_value as u32).is_nan() } else { f64::from_bits(bits_value).is_nan() } {
                                assert_eq!((result,context.pc,context.site,frame[2]),(3,0,7,42));
                                deferred += 1;
                                continue;
                            }
                            assert_eq!((result,context.pc,context.site,frame[2]),(3,1,8,bits_value),"{number:?} {operation:?} {left} {right}");
                        }
                        Err(Fault::Overflow) => assert_eq!((result,context.pc,context.site,frame[2]),(1,0,7,42)),
                        Err(Fault::DivideZero) => assert_eq!((result,context.pc,context.site,frame[2]),(2,0,7,42)),
                        Err(other) => panic!("非预期故障 {other:?}"),
                    }
                    assert_eq!((context.budget,context.fuel),(123,456));
                    checked += 1;
                }
            }
        }
    }
    let mut back = 0;
    for owned in [false,true] {
        for budget in 0..3 {
            for fuel in 0..3 {
                let owner = if owned { "\"patch\"" } else { "null" };
                let text = format!(r#"{{"session":"c34","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":{budget},"fuel":{fuel}}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"v":{{"Value":"i32"}},"one":{{"Value":"i32"}},"more":{{"Value":"bool"}}}},"owner":{owner},"lower":null}}
start:0 - Int ["v",0]
start:1 - Int ["one",1]
head:0 - Less ["more","v","one"]
head:1 - Branch ["more","body:0","exit:0"]
body:0 ! Add ["v","v","one"]
loop:7 ! Back "head:0"
exit:0 - Return "v"
"#);
                let program: Program = text.parse().unwrap();
                let mut state = program.start().unwrap();
                let mut meter = FrameMeter { budget, fuel };
                let expected = state.advance_metered(&program, &mut Vec::new(), &mut meter, 4).unwrap();
                let code = [
                    Instruction { opcode: opcode("Int"), flags:1, ..Default::default() },
                    Instruction { opcode: opcode("Int"), dst:1, flags:1, imm:1, ..Default::default() },
                    Instruction { opcode: opcode("Less"), dst:2, right:1, ..Default::default() },
                    Instruction { opcode: opcode("Branch"), left:2, right:6, imm:4, ..Default::default() },
                    Instruction { opcode: opcode("Add"), right:1, ..Default::default() },
                    Instruction { opcode: opcode("Back"), flags:owned.into(), site:7, imm:2, ..Default::default() },
                    Instruction { opcode:opcode("Return"), site:8, ..Default::default() },
                ];
                let mut frame = [0u64;3];
                let mut context = Context { code:code.as_ptr(), budget, fuel, ..Default::default() };
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                match expected {
                    Ok(Status::Done(value)) => assert_eq!((status,context.pc,frame[0],context.budget,context.fuel),(3,6,word(&value),meter.budget,meter.fuel)),
                    Err(fault) => {
                        let kind = match status { 4 => Fault::Abandoned, 5 => Fault::FuelExhausted, _ => panic!("故障不符") };
                        assert_eq!((kind,0,4,"loop",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                        assert_eq!((context.budget,context.fuel),(if status == 5 {budget-1} else {budget},fuel));
                    }
                    _ => panic!("非预期出口"),
                }
                back += 1;
            }
        }
    }
    let mut flat = 0;
    for (name, write) in [("FlatRead",false),("FlatWrite",true)] {
        for live in [false,true] {
            for dirty in [0u8,1u8] {
                let stamp = if live { 11u64 } else { 12 };
                let mut data = 23u64;
                let slot = Slot { stamp: &stamp, expected: 11, word: &mut data, writable: &dirty };
                let code = [Instruction { opcode:opcode(name), dst:0, left:0, site:7, ..Default::default() }, Instruction { opcode:opcode("Return"), site:8, ..Default::default() }];
                let mut context = Context { code:code.as_ptr(), slots:&slot, budget:41, fuel:19, ..Default::default() };
                let mut frame = [42u64];
                let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
                let expected = if !live { (6,0,7,23,42) }
                    else if !write { (3,1,8,23,23) }
                    else if dirty == 0 { (7,0,7,23,42) }
                    else { (3,1,8,42,42) };
                assert_eq!((status,context.pc,context.site,data,frame[0]),expected);
                assert_eq!((context.budget,context.fuel),(41,19));
                flat += 1;
            }
        }
    }
    let mut exits = 0;
    for entry in &manifest {
        if ["inline", "verified_linked_storage", "verified_borrowed_span", "verified_region_page", "linked_query_bridge", "linked_event_bridge", "linked_place_bridge"].iter().any(|route| entry["route"] == *route) { continue; }
        let name = entry["name"].as_str().unwrap();
        let code = [Instruction { opcode:opcode(name), site:59, ..Default::default() }];
        let mut context = Context { code:code.as_ptr(), budget:41, fuel:19, ..Default::default() };
        let mut frame = [42u64];
        let status = unsafe { lab_full(&mut context,frame.as_mut_ptr()) };
        assert_eq!((status,context.pc,context.site,context.budget,context.fuel,frame[0]),(3,0,59,41,19,42));
        exits += 1;
    }
    let step = step_cases(&opcode);
    let (transfers,direct) = transfer_cases(&opcode);
    child_fault(&opcode);
    yield_case(&opcode);
    let cursors = cursor_cases(&opcode);
    let pages = page_cases(&opcode);
    let array_cursors = array_cursor_cases(&opcode);
    let inout = inout_cases(&opcode);
    let typed_exec = typed_execution_cases(&opcode);
    linked_storage_case(&opcode);
    proved_place_case(&opcode, &proved);
    let guarded_charge = guarded_charge_cases(&opcode, &proved);
    println!("{}", span::check(&opcode));
    #[cfg(c34_region)]
    println!("{}", region::check(&opcode));
    println!("{}", query::check(&opcode));
    println!("{}", events::check(&opcode));
    println!("{}", places::check(&opcode));
    #[cfg(c34_region)]
    println!("{}", places::check_array_pages(&opcode));
    #[cfg(c34_region)]
    println!("{}", region::check_scan(&opcode));
    println!("{}", transfer::check(&opcode));
    if manifest.iter().any(|entry| entry["name"] == "Charge") {
        println!("{}", transfer::check_charge(&opcode));
    }
    println!("{}",json!({"numeric":checked,"typed_numeric":typed_numeric,"proved_numeric":proved_numeric,"conversions":conversions,"typed_conversions":typed_conversions,"typed_exec":typed_exec,"linked_storage":1,"proved_place":1,"guarded_charge":guarded_charge,"conversion_nan_host_exits":conversion_nan,"scalar_cursor":cursors,"array_cursor":array_cursors,"nan_host_exits":deferred,"back":back,"step":step,"transfer_charge":transfers,"direct_scalar_transfer":direct,"child_todo":1,"yield_resume":1,"synthetic_flat":flat,"record_page_fixture":pages,"inout":inout,"host_boundary":exits,"arch":std::env::consts::ARCH}));
}

fn check_typed<const N: usize>(opcode: u32, mut code: [Instruction;2], mut frame: [u64;N], status: u32, generic: &Context, expected: [u64;N]) {
    code[0].opcode = opcode;
    let mut typed = Context { code:code.as_ptr(), budget:generic.budget, fuel:generic.fuel, ..Default::default() };
    let result = unsafe { lab_full(&mut typed,frame.as_mut_ptr()) };
    assert_eq!((result,typed.pc,typed.site,typed.budget,typed.fuel,typed.result,frame),
        (status,generic.pc,generic.site,generic.budget,generic.fuel,generic.result,expected),"专用段 {opcode}");
}

#[path = "c34_micro.rs"]
mod micro;
#[path = "c34_span.rs"]
mod span;
#[path = "c34_query.rs"]
mod query;
#[path = "c34_events.rs"]
mod events;
#[path = "c34_places.rs"]
mod places;
#[path = "c34_transfer.rs"]
mod transfer;
#[cfg(c34_region)]
#[path = "c34_region.rs"]
mod region;
