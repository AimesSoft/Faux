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
thread_local! { static LOCAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
fn local_requests() -> u64 {
    LOCAL.get()
}
fn record() {
    REQUESTS.fetch_add(1, Relaxed);
    LOCAL.set(local_requests().wrapping_add(1));
}

// SAFETY: 所有操作都按原布局转交给系统分配器，计数本身不分配内存。
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record();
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
        path: "base.fox".into(),
        text: include_str!("../../bench/evolution/base.fox").into(),
        is_mod: false,
    }])?;
    let edit = include_str!("../../bench/evolution/edit.fox");
    let next = release.derive(&release.change(&json!([{"add":edit}]))?)?;
    let cache = std::env::temp_dir().join(format!("faux-bridge-alloc-{}", std::process::id()));
    if std::env::args().nth(1).as_deref() == Some("--sites") {
        by_site(release, next, &cache)?;
        return std::fs::remove_dir_all(cache).map_err(|e| e.to_string());
    }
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

// 先测整次调用，再建计数表，最后重放一次把分配归到已知的调用位置。
// 样例都是纯函数，三次独立测量都必须得到与改后全量原生相同的结果。
fn by_site(base: Release, next: Release, cache: &std::path::Path) -> Result<(), String> {
    use count::Direction::*;
    if !count::ENABLED {
        return Err("--sites 需要 faux-vm/count".into());
    }
    let build = |p, profile| {
        Executable::build(
            p,
            serde_json::from_value(json!({"frames":0})).unwrap(),
            cache,
            profile,
        )
    };
    let full = build(next.clone(), Profile::Interpreter)?;
    let mut oracle = full.session(None)?;
    for (mode, profile, forward, reverse) in [
        ("interpreter", Profile::Interpreter, NativeToVm, VmToNative),
        ("jit", Profile::Jit, AotToJit, JitToAot),
    ] {
        let delta = build(base.clone(), profile)?.prepare(next.clone())?;
        let mut session = delta.session(None)?;
        for (entry, input, n, back) in [
            ("load::inner", json!([41, 0, 2000]), 0, 0),
            ("load::inner", json!([41, 2000, 2000]), 2000, 0),
            ("load::outer", json!([41, 2000, 2000]), 1, 0),
            ("load::narrow", json!([41, 256]), 256, 256),
            ("load::wide", json!([41, 256]), 256, 256),
        ] {
            let args = input.as_array().unwrap();
            let expected = run(&mut oracle, entry, args);
            let mut invoke = || assert_eq!(run(&mut session, entry, args), expected);
            for _ in 0..4 {
                invoke();
            }
            let begin = local_requests();
            invoke();
            let total = local_requests() - begin;
            count::start();
            invoke();
            let stats = count::take();
            assert_eq!(stats.native_to_vm + stats.aot_to_jit, n);
            assert_eq!(stats.vm_to_native + stats.jit_to_aot, back);
            let sites = count::measure_requests(&stats.bridges, local_requests, invoke)?;
            let calls = |direction| {
                sites
                    .iter()
                    .filter(|s| s.key.direction == direction)
                    .map(|s| s.calls)
                    .sum::<u64>()
            };
            assert_eq!(calls(forward), n, "{mode} {entry} {sites:?}");
            assert_eq!(calls(reverse), back, "{mode} {entry} {sites:?}");
            assert!(sites.iter().all(|s| s.key.site.is_some()));
            let inside = sites.iter().map(|row| row.requests.unwrap()).sum::<u64>();
            println!(
                "{}",
                json!({"entry":entry, "profile":mode, "input":input,
                "version":next.version(), "result":expected, "requests":total,
                "inside":inside,"sites":sites})
            );
        }
    }
    Ok(())
}
