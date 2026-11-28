use faux_exec::{ir::Site, model::Fault, reference::FrameMeter};
use faux_vm::{MixedArgument, MixedOutcome};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{ffi::c_void, fs, hint::black_box, path::Path, time::Instant};

#[repr(C)]
#[derive(Default, Deserialize)]
#[serde(default)]
struct Instruction {
    opcode: u32, dst: u32, left: u32, right: u32, site: u32,
    bits: u32, sign: u32, flags: u32, imm: u64,
}

#[repr(C)]
#[derive(Default)]
struct Context {
    code: *const Instruction, slots: *const c_void, pc: u32, site: u32,
    budget: u64, fuel: u64, links: *mut c_void, depth: u32, offset: u32,
    result: u64, rows: *const c_void, places: *const c_void, windows: *const c_void,
    pages: *const c_void, region: *const c_void,
}

unsafe extern "C" { fn lab_full(context: &mut Context, frame: *mut u64) -> u32; }

#[derive(Deserialize)]
struct Image {
    region: String, code: Vec<Instruction>, initial: Vec<u64>, args: Vec<Value>,
    budget: u64, fuel: u64, result: Value, end_budget: u64, end_fuel: u64,
    owner: Option<String>, sites: Vec<Site>, frame: u64, segment: u64,
    #[serde(default)] faults: Vec<Edge>,
}

#[derive(Deserialize)]
struct Edge { budget: u64, fuel: u64, fault: Coordinates, end_budget: u64, end_fuel: u64 }

#[derive(Debug, PartialEq, Deserialize, serde::Serialize)]
struct Coordinates { kind: Fault, frame: u64, segment: u64, site: Site }

fn word(value: &Value) -> u64 {
    value.as_bool().map(u64::from).or_else(|| value.as_u64())
        .or_else(|| value.as_i64().map(|signed| signed as u64)).expect("非标量结果")
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [prefix, mode, count] = args.as_slice() else { panic!("用法：c34_leaf 样本前缀 模式 次数") };
    let count: u64 = count.parse().unwrap();
    let prefix = Path::new(prefix);
    let image: Image = serde_json::from_slice(&fs::read(prefix.with_extension("json")).unwrap()).unwrap();
    let code = faux_vm::compile_text(&fs::read_to_string(prefix.with_extension("exec")).unwrap()).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link(&image.region).unwrap();
    let owner = image.owner.as_ref().map(|_| session.link("c34-root").unwrap());
    if mode == "faults" {
        let mut words = image.initial.clone();
        for edge in &image.faults {
            words.copy_from_slice(&image.initial);
            let mut ctx = Context { code: image.code.as_ptr(), budget: edge.budget,
                fuel: edge.fuel, ..Context::default() };
            let status = unsafe { lab_full(&mut ctx, words.as_mut_ptr()) };
            let kind = match status {
                4 => Fault::Abandoned,
                5 => Fault::FuelExhausted,
                _ => panic!("未知的账本故障出口：{status}"),
            };
            assert_eq!(Coordinates { kind, frame: image.frame, segment: image.segment,
                site: image.sites[ctx.site as usize].clone() }, edge.fault);
            assert_eq!((ctx.budget, ctx.fuel), (edge.end_budget, edge.end_fuel));
            let mut meter = FrameMeter { budget: edge.budget, fuel: edge.fuel };
            let mut frame = session.begin(image.frame, vec![], &mut meter).unwrap();
            for _ in 0..image.segment { frame.publish_segment(); }
            let args = image.args.iter().cloned().map(MixedArgument::Value).collect();
            let Err(fault) = frame.enter(&entry, args, owner.as_ref()).unwrap() else { panic!("Rust 未报账本故障") };
            assert_eq!(Coordinates { kind: fault.kind, frame: fault.frame, segment: fault.segment,
                site: fault.site }, edge.fault);
            let meter = frame.meter();
            assert_eq!((meter.budget, meter.fuel), (edge.end_budget, edge.end_fuel));
            println!("{}", json!({"region":image.region,"initial_budget":edge.budget,"initial_fuel":edge.fuel,
                "fault":edge.fault,"budget":edge.end_budget,"fuel":edge.end_fuel}));
        }
        return;
    }
    let mut meter = FrameMeter { budget: image.budget, fuel: image.fuel };
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let mut words = image.initial.clone();
    let mut generated = || {
        words.copy_from_slice(&image.initial);
        let mut ctx = Context {
            code: image.code.as_ptr(), budget: image.budget, fuel: image.fuel, ..Context::default()
        };
        let status = unsafe { lab_full(&mut ctx, words.as_mut_ptr()) };
        (status, ctx.result, ctx.budget, ctx.fuel)
    };
    let mut rust = || {
        *frame.meter() = FrameMeter { budget: image.budget, fuel: image.fuel };
        let args = image.args.iter().cloned().map(MixedArgument::Value).collect();
        let result = frame.enter(&entry, args, owner.as_ref()).unwrap().unwrap();
        let MixedOutcome::Returned(value) = result else { panic!("叶区意外让出") };
        let meter = frame.meter();
        (8, word(&value), meter.budget, meter.fuel)
    };
    let expected = (8, word(&image.result), image.end_budget, image.end_fuel);
    assert_eq!(generated(), expected, "生成端不符：{}", image.region);
    assert_eq!(rust(), expected, "Rust 端不符：{}", image.region);
    let run: &mut dyn FnMut() -> (u32, u64, u64, u64) = match mode.as_str() {
        "full" => &mut generated,
        "vm" => &mut rust,
        _ => panic!("未知模式：{mode}"),
    };
    for _ in 0..count.min(1024) { black_box(run()); }
    let start = Instant::now();
    let mut total = 0u64;
    for _ in 0..count {
        let (_, value, _, _) = black_box(run());
        total = total.wrapping_add(value);
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(total, expected.1.wrapping_mul(count));
    println!("{}", json!({"region":image.region,"mode":mode,"count":count,"ns":ns,
        "result":image.result,"budget":expected.2,"fuel":expected.3}));
}
