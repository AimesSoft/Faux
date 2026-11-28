use super::{Context, Instruction, lab_full, span};
use faux_exec::{ir::Program, model::Fault, reference::{FrameMeter, Status}};
use faux_runtime::{ARRAY_PAGE_ROWS, ArrayBackup, ArrayPage, Declaration, Fast, Kind, Layout, Place, RegionContext, Step, Value};
use serde_json::json;
use std::ffi::c_void;

#[repr(C)]
struct RegionRun<'a> { context: &'a mut Context, arena: *mut u64 }

unsafe extern "C" {
    safe fn lab_full_region(region: *const RegionContext, data: *mut c_void) -> u32;
}

pub(super) fn run(world: &mut Fast, born: u64, context: &mut Context, frame: &mut [u64]) -> u32 {
    let span = world.link_field_span(0,&[1]).unwrap();
    let number = u64::from(world.entity_slot(born).unwrap().slot / 64);
    let mut budget = context.budget;
    let mut fuel = context.fuel;
    let mut run = RegionRun { context, arena:frame.as_mut_ptr() };
    let status = world.with_region(&[(&span,number)],&mut budget,&mut fuel,
        lab_full_region,(&mut run as *mut RegionRun<'_>).cast()).unwrap();
    assert!(context.region.is_null());
    assert_eq!((context.budget,context.fuel),(budget,fuel));
    if status == 13 { context.pc += 1; }
    status
}

pub(super) fn check(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    span::check_region(opcode)
}

#[repr(C)]
struct ArrayRegion {
    stamps: *const u64, words: *mut u64,
    first: u64, count: u64, width: u64, epoch: u64, length: u64,
    writable: u32,
}

impl ArrayRegion {
    fn new<Words>(page: &ArrayPage<'_,Words>, words: *mut u64, writable: u32, length: u64) -> Self {
        Self { stamps:page.witnesses.as_ptr(), words, first:page.first as u64,
            count:page.witnesses.len() as u64, width:page.width as u64, epoch:page.epoch, length, writable }
    }

    fn empty() -> Self {
        Self { stamps:std::ptr::null(), words:std::ptr::null_mut(), first:0,
            count:0, width:0, epoch:0, length:0, writable:0 }
    }

    fn enter(&self, context: &mut Context, frame: &mut [u64]) -> u32 {
        context.region = (self as *const Self).cast();
        let status = unsafe { lab_full(context,frame.as_mut_ptr()) };
        context.region = std::ptr::null();
        status
    }
}

fn record(value: u64) -> Value { Value::Record([(0,Value::Word(11)),(1,Value::Word(value))].into()) }

fn array(length: usize) -> (Fast,Place) {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0),&Declaration {
        base:Layout::Array(Box::new(Layout::Record(vec![(0,Layout::Word),(1,Layout::Word)]))),
        extensions:vec![],
    });
    let root = world.resource(0,&Value::Array((1..=length as u64).map(record).collect()));
    (world,root)
}

fn scan_code(opcode: &impl Fn(&str) -> u32, write: bool) -> Vec<Instruction> {
    let ins = |name,dst,left,right,imm,site,flags| Instruction {
        opcode:opcode(name),dst,left,right,imm,site,flags,..Default::default()
    };
    let mut code = vec![ins("ArrayRegionAdvance",1,0,0,if write {5} else {4},0,0)];
    if write { code.push(ins("ArrayRegionWrite",1,6,0,1,1,0)); }
    code.extend([
        ins("ArrayRegionRead",4,1,0,1,0,0),
        ins("Add",5,5,4,0,1,0),
        ins("Back",0,0,0,0,2,1),
        ins("SpanEnd",0,0,0,0,0,0),
    ]);
    code
}

fn scan(world: &mut Fast, parent: &Place, context: &mut Context, frame: &mut [u64], write: bool, single: bool) -> (u32,usize) {
    let length = world.collection_len(parent).unwrap() as u64;
    if length == 0 { return (ArrayRegion::empty().enter(context,frame),0); }
    let mut borrows = 0;
    loop {
        let index = frame[0];
        let number = index as usize / ARRAY_PAGE_ROWS;
        borrows += 1;
        let mut enter = |mut view: ArrayRegion| {
            if single { view.count = index - view.first + 1; }
            view.enter(context,frame)
        };
        let status = if write {
            world.with_array_page_mut(parent,number,|page| {
                assert!(matches!(page.backup,ArrayBackup::Protected | ArrayBackup::OutsideFrame));
                let words = page.words.as_mut_ptr();
                enter(ArrayRegion::new(&page,words,1,length))
            }).unwrap()
        } else {
            world.with_array_page(parent,number,|page| {
                enter(ArrayRegion::new(&page,page.words.as_ptr().cast_mut(),0,length))
            }).unwrap()
        };
        if status != 19 { return (status,borrows); }
    }
}

pub(super) fn check_scan(opcode: &impl Fn(&str) -> u32) -> serde_json::Value {
    let cases = [(0,false,90,90),(0,true,90,90),(1,true,90,90),(64,false,90,90),
        (65,false,90,90),(65,true,90,90),(65,true,63,90),(65,true,64,90),
        (65,true,90,63),(65,true,90,64),(129,false,200,200)];
    let mut faults = 0;
    for (length,write,budget,fuel) in cases {
        let rows: Vec<_> = (1..=length).map(|value| json!({"x":11,"y":value})).collect();
        let store = if write { "store:1 ! Write [\"field\",\"new\"]\n" } else { "" };
        let text = format!(r#"{{"session":"array-region","entry":"main","layouts":{{"i32":"I32","bool":"Bool","point":{{"Record":{{"x":"i32","y":"i32"}}}},"points":{{"Array":"point"}}}},"resources":{{"a":["points",{rows}]}},"components":{{}},"installed":[],"budget":{budget},"fuel":{fuel}}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"array":{{"Inout":"points"}},"cursor":{{"ArrayCursor":["point",true]}},"item":{{"Inout":"point"}},"field":{{"Inout":"i32"}},"sum":{{"Value":"i32"}},"value":{{"Value":"i32"}},"new":{{"Value":"i32"}}}},"owner":"patch","lower":null}}
setup:0 - Resource ["array","a"]
setup:1 - Int ["sum",0]
setup:2 - Int ["new",42]
setup:3 ! OpenArray ["cursor","array",true]
advance:0 ! AdvanceArray ["cursor","item","done:0"]
field:0 ! Field ["field","item","y"]
{store}read:0 ! Read ["value","field"]
add:1 ! Add ["sum","sum","value"]
loop:2 ! Back "advance:0"
done:0 - Return "sum""#,rows=json!(rows));
        let program: Program = text.parse().unwrap();
        let mut reference = program.start().unwrap();
        let reference_root = faux_exec::model::Place { root:faux_exec::model::Root::Resource("a".into()),path:vec![] };
        let mut meter = FrameMeter { budget,fuel };
        let expected = reference.advance_metered(&program,&mut Vec::new(),&mut meter,7).unwrap();
        let (mut world,parent) = array(length);
        let code = scan_code(opcode,write);
        let mut context = Context { code:code.as_ptr(),budget,fuel,..Default::default() };
        let mut frame = [0,0,0,0,0,0,42];
        world.begin();
        let (status,borrows) = scan(&mut world,&parent,&mut context,&mut frame,write,false);
        match expected {
            Ok(Status::Done(value)) => {
                assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
                assert_eq!((status,frame[5],frame[0],borrows),(13,value.as_u64().unwrap(),length as u64,length.div_ceil(64)));
                world.finish(false);
            }
            Err(fault) => {
                let kind = match status { 4 => Fault::Abandoned, 5 => Fault::FuelExhausted, _ => panic!("数组页出口不符：{status}") };
                assert_eq!(context.pc as usize,code.len()-2);
                assert_eq!((kind,0,7,"loop",context.site),(fault.kind,fault.frame,fault.segment,fault.site.node.as_str(),fault.site.ordinal));
                assert_eq!(borrows,if frame[0] <= 64 { 1 } else { 2 });
                let paid = frame[0]-1;
                let remaining = (budget-paid-u64::from(status == 5),fuel-paid);
                assert_eq!((context.budget,context.fuel),remaining);
                world.finish(true);
                (context.budget,context.fuel) = (budget,fuel);
                assert_eq!((context.budget,context.fuel),(meter.budget,meter.fuel));
                faults += 1;
            }
            _ => panic!("数组页裁判出口不符"),
        }
        let Value::Array(rows) = world.read(&parent).unwrap() else { unreachable!() };
        let rows: Vec<_> = rows.iter().map(|row| {
            let Value::Record(row) = row else { unreachable!() };
            let Value::Word(value) = row[&1] else { unreachable!() };
            json!({"x":11,"y":value})
        }).collect();
        assert_eq!(json!(rows),reference.world.read(&reference_root).unwrap());
    }
    json!({"array_scan":cases.len(),"array_scan_faults":faults,"arch":std::env::consts::ARCH})
}

pub(super) fn bench_scan(opcode: &impl Fn(&str) -> u32, mode: &str, count: usize) {
    let (write,single) = match mode {
        "read-page" => (false,false), "read-single" => (false,true),
        "write-page" => (true,false), "write-single" => (true,true),
        _ => panic!("未知数组页计时模式：{mode}"),
    };
    let length = 129;
    let (mut world,parent) = array(length);
    let code = scan_code(opcode,write);
    let mut total = 0;
    let mut visits = 0;
    let start = std::time::Instant::now();
    for _ in 0..count {
        let mut frame = [0,0,0,0,0,0,42];
        let mut context = Context { code:code.as_ptr(),budget:length as u64,fuel:length as u64,..Default::default() };
        world.begin();
        let (status,borrows) = scan(&mut world,&parent,&mut context,&mut frame,write,single);
        world.finish(false);
        assert_eq!((status,context.budget,context.fuel),(13,0,0));
        total += frame[5];
        visits += borrows;
    }
    let ns = start.elapsed().as_nanos();
    let sum = if write { length * 42 } else { length*(length+1)/2 };
    assert_eq!(total,(count*sum) as u64);
    assert_eq!(visits,count*if single { length } else { length.div_ceil(64) });
    println!("{}",json!({"mode":mode,"ns":ns,"scans":count,"units":count*length,"borrows":visits,"total":total}));
}

pub(super) fn array_index(world: &Fast, parent: &Place, index: i32, site: u32,
                           opcode: &impl Fn(&str) -> u32) -> Result<Place, Fault> {
    let length = world.collection_len(parent).map_err(|_| Fault::InvalidLocation)? as u64;
    let code = [Instruction { opcode:opcode("ArrayRegionIndex"), dst:1, site,..Default::default() },
        Instruction { opcode:opcode("SpanEnd"),..Default::default() }];
    let mut frame = [index as u64,0,0,0];
    let mut context = Context { code:code.as_ptr(),..Default::default() };
    let mut enter = |view: &ArrayRegion| view.enter(&mut context,&mut frame);
    let status = if length == 0 {
        enter(&ArrayRegion::empty())
    } else {
        let number = if (index as u64) < length { index as usize / ARRAY_PAGE_ROWS } else { 0 };
        world.with_array_page(parent,number,|page|
            enter(&ArrayRegion::new(&page,page.words.as_ptr().cast_mut(),0,length))).unwrap()
    };
    match status {
        13 => {
            assert_eq!(frame[1],index as u64);
            let mut item = parent.clone();
            item.path.push((Step::Index(index),(frame[2],frame[3])));
            assert_eq!(item,world.project(parent,Step::Index(index)).unwrap());
            Ok(item)
        }
        20 => { assert_eq!((context.pc,context.site),(0,site)); Err(Fault::OutOfBounds) }
        _ => panic!("数组位置出口不符：{status}"),
    }
}

pub(super) fn array_access(world: &mut Fast, parent: &Place, field: &Place, input: Option<u64>, site: u32,
                           opcode: &impl Fn(&str) -> u32) -> Result<u64, Fault> {
    let [(Step::Index(index),(epoch,stamp)),(Step::Field(0),_)] = &field.path[parent.path.len()..] else { unreachable!() };
    let number = *index as usize / ARRAY_PAGE_ROWS;
    let mut frame = [*index as u64,*epoch,*stamp,input.unwrap_or_default()];
    let enter = |frame: &mut [u64;4], page: &ArrayRegion, write| {
        let code = [Instruction { opcode:opcode(if write { "ArrayRegionWrite" } else { "ArrayRegionRead" }),
            dst:if write {0} else {3}, left:if write {3} else {0}, site,..Default::default() },
            Instruction { opcode:opcode("SpanEnd"),..Default::default() }];
        let mut context = Context { code:code.as_ptr(),region:(page as *const ArrayRegion).cast(),..Default::default() };
        match unsafe { lab_full(&mut context,frame.as_mut_ptr()) } {
            13 => Ok(()),
            6 => { assert_eq!((context.pc,context.site),(0,site)); Err(Fault::InvalidLocation) }
            status => panic!("数组页处理段出口不符：{status}"),
        }
    };
    let mut probe = frame;
    world.with_array_page(parent,number,|page| {
        let view = ArrayRegion::new(&page,page.words.as_ptr().cast_mut(),0,0);
        enter(&mut probe,&view,false)
    }).map_err(|fault| { assert_eq!(fault,faux_runtime::Fault::InvalidLocation); Fault::InvalidLocation })??;
    if input.is_some() {
        world.with_array_page_mut(parent,number,|page| {
            let words = page.words.as_mut_ptr();
            assert!(matches!(page.backup,ArrayBackup::Protected | ArrayBackup::OutsideFrame));
            enter(&mut frame,&ArrayRegion::new(&page,words,1,0),true).unwrap();
        }).unwrap();
    }
    Ok(probe[3])
}
