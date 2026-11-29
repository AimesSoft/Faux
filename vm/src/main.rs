use faux_vm::{compile_text, verify_text};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
struct Allocator;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
// A1：不改变调用方提供的布局或返回地址；只计数，所有分配均原样转交同一系统分配器。
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) } /* A1 */
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) } /* A1 */
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, size) } /* A1 */
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    let read = |path: &str| {
        std::fs::read_to_string(path).map_err(|err| format!("读取 {path} 失败：{err}"))
    };
    if let [_, action, path, tail @ ..] = args.as_slice()
        && matches!(action.as_str(), "trace" | "compile" | "verify")
    {
        let source = read(path)?;
        match (action.as_str(), tail) {
            ("trace", []) | ("trace", [_]) => {
                let code = compile_text(&source)?;
                let run = match tail.first().map(String::as_str) {
                    None | Some("fast") => code.run_fast(),
                    Some("safe") => code.run_safe(),
                    _ => return Err("轨迹模式须为 safe 或 fast".into()),
                };
                for line in run.trace {
                    println!("{line}");
                }
            }
            ("compile", [out]) => std::fs::write(out, compile_text(&source)?.bytes())
                .map_err(|err| format!("写字节码失败：{err}"))?,
            ("verify", [image]) => {
                verify_text(
                    &source,
                    &std::fs::read(image).map_err(|err| format!("读字节码失败：{err}"))?,
                )?;
            }
            _ => return Err("命令的参数数量不符".into()),
        }
        return Ok(());
    }
    if !(3..=4).contains(&args.len()) {
        return Err("用法：trace 执行形 [safe|fast]；compile 或 verify 执行形 字节码；执行形 单元数 [safe|fast]".into());
    }
    let code = compile_text(&read(&args[1])?)?;
    let count = args[2].parse().map_err(|_| "单元数不合法")?;
    let fast = args.get(3).map(String::as_str) != Some("safe");
    let batch = |count| {
        if fast {
            code.batch_meter_detail::<true>(count, || ALLOCS.load(Relaxed))
        } else {
            code.batch_meter_detail::<false>(count, || ALLOCS.load(Relaxed))
        }
    };
    batch(17).map_err(|err| format!("预热故障：{err:?}"))?;
    let (ns, total, metrics, alloc, payload) = batch(count).map_err(|err| format!("执行故障：{err:?}"))?;
    println!(
        "{}",
        serde_json::json!({"ns":ns as u64,"total":total,"metrics":metrics,"alloc":alloc,"payload":payload})
    );
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
