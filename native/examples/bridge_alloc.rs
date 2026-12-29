//! cargo run --manifest-path native/Cargo.toml --features faux-vm/count --example bridge_alloc
//! 同一进程预热后统计一次顶层调用的 Rust 分配请求。计边另跑一次，不计入分配。
use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::{
    aot::AotSession,
    delivery::{Executable, Profile},
};
use faux_pipeline::release::Release;
use faux_vm::count;
use serde_json::{Value, json};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

struct CountAlloc;
#[global_allocator]
static ALLOC: CountAlloc = CountAlloc;
static REQUESTS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: 所有操作都按原布局转交给系统分配器，计数本身不分配内存。
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        REQUESTS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        REQUESTS.fetch_add(1, Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        REQUESTS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

fn run(session: &mut AotSession, entry: &str, args: &[Value]) -> i64 {
    session
        .invoke(
            entry,
            args,
            FrameMeter {
                budget: 100_000_000,
                fuel: 100_000_000,
            },
        )
        .unwrap()
        .unwrap()
        .unwrap()
        .as_i64()
        .unwrap()
}

fn main() -> Result<(), String> {
    let release = Release::compile(&[SourceFile {
        path: "base.fx".into(),
        text: include_str!("../../bench/evolution/base.fx").into(),
        is_mod: false,
    }])?;
    let edit = include_str!("../../bench/evolution/edit.fx");
    let next = release.derive(&release.change(&json!([{"add":edit}]))?)?;
    let cache = std::env::temp_dir().join(format!("faux-bridge-alloc-{}", std::process::id()));
    let base = Executable::build(
        release,
        serde_json::from_value(json!({"frames":0})).unwrap(),
        &cache,
        Profile::Interpreter,
    )?;
    let delta = base.prepare(next)?;
    let mut session = delta.session(None)?;
    println!("entry hot result requests native_to_vm");
    for hot in [0, 1, 20, 200, 2000] {
        let args = [json!(41), json!(hot), json!(2000)];
        let expected = (0..2000).fold(41_i64, |x, i| (3 * x + if i < hot { 7 } else { 5 }) % 32749);
        for entry in ["load::inner", "load::outer"] {
            for _ in 0..4 {
                assert_eq!(run(&mut session, entry, &args), expected);
            }
            let start = REQUESTS.load(Relaxed);
            let result = run(&mut session, entry, &args);
            let allocations = REQUESTS.load(Relaxed) - start;
            assert_eq!(result, expected);
            let edges = if count::ENABLED {
                count::start();
                assert_eq!(run(&mut session, entry, &args), expected);
                let edges = count::take().native_to_vm;
                assert_eq!(
                    edges as i64,
                    if entry == "load::inner" {
                        hot
                    } else {
                        hot.min(1)
                    }
                );
                edges.to_string()
            } else {
                "-".into()
            };
            println!("{entry} {hot} {result} {allocations} {edges}");
        }
    }
    std::fs::remove_dir_all(cache).map_err(|e| e.to_string())
}
