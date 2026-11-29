use faux_exec::reference::FrameMeter;
use faux_vm::{MixedArgument, MixedOutcome, compile_text};
use serde_json::Value;
use std::{alloc::{GlobalAlloc, Layout, System}, hint::black_box, path::Path, sync::atomic::{AtomicU64, Ordering::Relaxed}, time::Instant};

struct Allocator;
static ALLOCS: AtomicU64 = AtomicU64::new(0);

// 原样转发系统分配器的地址和布局，只统计分配请求。
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, address: *mut u8, layout: Layout) {
        unsafe { System.dealloc(address, layout) }
    }
    unsafe fn realloc(&self, address: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.realloc(address, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [prefix, mode, count] = args.as_slice() else { panic!("用法：entry_cost 样本前缀 owned|borrowed 次数") };
    assert!(matches!(mode.as_str(), "owned" | "borrowed"));
    let count: u64 = count.parse().unwrap();
    let prefix = Path::new(prefix);
    let image: Value = serde_json::from_slice(&std::fs::read(prefix.with_extension("json")).unwrap()).unwrap();
    let code = compile_text(&std::fs::read_to_string(prefix.with_extension("exec")).unwrap()).unwrap();
    let mut session = code.mixed_session();
    let entry = session.link(image["region"].as_str().unwrap()).unwrap();
    let owner = image["owner"].as_str().map(|_| session.link("c34-root").unwrap());
    let input = image["args"].as_array().unwrap();
    let initial = || FrameMeter { budget: image["budget"].as_u64().unwrap(), fuel: image["fuel"].as_u64().unwrap() };
    let mut meter = initial();
    let mut frame = session.begin(0, vec![], &mut meter).unwrap();
    let mut run = || {
        *frame.meter() = initial();
        let result = if mode == "owned" {
            frame.enter(&entry, input.iter().cloned().map(MixedArgument::Value).collect(), owner.as_ref())
        } else {
            frame.enter_values(&entry, input, owner.as_ref())
        }.unwrap().unwrap();
        let MixedOutcome::Returned(value) = result else { panic!("叶区意外让出") };
        assert_eq!(value, image["result"]);
        assert_eq!(frame.meter().budget, image["end_budget"].as_u64().unwrap());
        assert_eq!(frame.meter().fuel, image["end_fuel"].as_u64().unwrap());
        black_box(value);
    };
    for _ in 0..256 { run(); }
    let before = ALLOCS.load(Relaxed);
    let start = Instant::now();
    for _ in 0..count { run(); }
    let ns = start.elapsed().as_nanos();
    let alloc = ALLOCS.load(Relaxed) - before;
    println!("{}", serde_json::json!({"region":image["region"], "mode":mode, "count":count, "ns":ns as u64, "alloc":alloc}));
}
