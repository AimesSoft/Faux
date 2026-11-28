use super::{Context, Fault, FrameMeter, Instruction, Link, PageView, Program, Slot, Status, lab_full};
use faux_exec::{ir::Site, model::{Place, Root}};
use serde::Deserialize;
use serde_json::json;
use std::{fs, time::Instant};

#[derive(Deserialize)]
struct Image {
    code: Vec<Instruction>, sites: Vec<Site>, words: Vec<i64>, pages: Vec<PageView>,
    entry: u32, depth: usize, stride: usize, total: usize, turn: usize,
}

struct Machine<'a> {
    image: &'a Image, words: Box<[u64]>, slots: Vec<Slot>,
    links: Vec<Link>, arena: Vec<u64>,
}

impl<'a> Machine<'a> {
    fn new(image: &'a Image) -> Self {
        static LIVE: u64 = 1;
        static WRITABLE: u8 = 1;
        let mut words: Box<[_]> = image.words.iter().map(|&word| word as u64).collect();
        let base = words.as_mut_ptr();
        let slots = (0..words.len()).map(|offset| Slot {
            stamp: &LIVE, expected: LIVE, word: unsafe { base.add(offset) }, writable: &WRITABLE,
        }).collect();
        Self { image, words, slots, links:vec![Link::default(); image.depth - 1], arena:vec![0; image.depth * image.stride] }
    }

    fn unit(&mut self, budget: u64, fuel: u64) -> (u32, Context) {
        let mut ctx = Context {
            code:self.image.code.as_ptr(), pc:self.image.entry, slots:self.slots.as_ptr(),
            pages:self.image.pages.as_ptr(), links:self.links.as_mut_ptr(), budget, fuel, ..Default::default()
        };
        let status = unsafe { lab_full(&mut ctx,self.arena.as_mut_ptr()) };
        (status,ctx)
    }
}

fn check(program: &Program, image: &Image) {
    let mut machine = Machine::new(image);
    let resource = |name: &str| Place { root:Root::Resource(name.into()), path:vec![] };
    let mut next = program.clone();
    for turn in 1..=17 {
        let mut meter = FrameMeter { budget:program.config.budget, fuel:program.config.fuel };
        let mut state = next.start().unwrap();
        let expected = state.advance_metered(&next,&mut Vec::new(),&mut meter,0).unwrap().unwrap();
        let (status, ctx) = machine.unit(program.config.budget,program.config.fuel);
        assert_eq!((status,ctx.depth,ctx.offset),(8,0,0),"核心没有返回，指令 {}",ctx.pc);
        assert_eq!((Status::Done(json!(ctx.result as i32)),ctx.budget,ctx.fuel),(expected,meter.budget,meter.fuel));
        assert_eq!(state.world.read(&resource("total")).unwrap(),json!(machine.words[image.total] as i32));
        assert_eq!(state.world.read(&resource("turn")).unwrap(),json!(machine.words[image.turn]));
        assert_eq!(machine.words[image.turn],turn);
        for key in ["turn","total"] {
            next.config.resources.get_mut(key).unwrap().1 = state.world.read(&resource(key)).unwrap();
        }
    }
    let mut faults = 0;
    for (budget,fuel) in [(0,0),(1,0),(2,0),(3,0),(4,0),(5,0),(10000,0),(10000,1),(10000,2),(10000,3),(10000,1535),(510,10000),(511,10000),(512,10000),(513,10000),(514,10000),(585,10000),(1024,10000),(2048,10000)] {
        let mut state = program.start().unwrap();
        let checkpoint = state.clone();
        let mut meter = FrameMeter { budget, fuel };
        let expected = state.advance_metered(program,&mut Vec::new(),&mut meter,0).unwrap();
        let mut machine = Machine::new(image);
        let (status, ctx) = machine.unit(budget,fuel);
        match expected {
            Ok(Status::Done(result)) => assert_eq!((status,json!(ctx.result as i32),ctx.budget,ctx.fuel),(8,result,meter.budget,meter.fuel)),
            Err(fault) => {
                let kind = match status { 4 => Fault::Abandoned, 5 => Fault::FuelExhausted, _ => panic!("没有得到计费出口，状态 {status}，指令 {}",ctx.pc) };
                let site = &image.sites[ctx.pc as usize];
                assert_eq!((kind,0,0,&site.node,ctx.site),(fault.kind,fault.frame,fault.segment,&fault.site.node,fault.site.ordinal));
                assert_eq!(state,checkpoint);
                assert_eq!((meter.budget,meter.fuel),(budget,fuel));
                faults += 1;
            }
            _ => panic!("封闭基准不应让出"),
        }
    }
    println!("{}",json!({"case":program.config.session,"arch":std::env::consts::ARCH,"prefixes":17,"meter_cases":19,"fault_tuples":faults}));
}

pub(super) fn run() {
    let args: Vec<_> = std::env::args().collect();
    let program: Program = fs::read_to_string(&args[1]).unwrap().parse().unwrap();
    let image: Image = serde_json::from_slice(&fs::read(&args[2]).unwrap()).unwrap();
    let count: usize = args[3].parse().unwrap();
    if count == 0 {
        check(&program,&image);
        return;
    }
    let mut machine = Machine::new(&image);
    let start = Instant::now();
    let mut result = 0;
    for _ in 0..count {
        let (status, ctx) = machine.unit(program.config.budget,program.config.fuel);
        assert_eq!(status,8,"核心没有返回，指令 {}",ctx.pc);
        result = ctx.result as i32;
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(machine.words[image.turn],count as u64);
    println!("{}",json!({"ns":ns,"total":result}));
}
