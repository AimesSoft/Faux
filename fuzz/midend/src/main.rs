//! 中端的随机差分：同一份随机执行形程序分别走优化形求值器（随机挑一组遍）、优化后的解释器
//! 字节码、优化后的原生代码，在充裕、恰好够用和差一点的预算与燃料下与参考执行器对照。
//!
//! 用法：faux-midend-fuzz <起始种子> <数量> [线程数] [--native] [--out 目录]
//!       faux-midend-fuzz show <种子>
//! 发现分叉时缩小用例，写到输出目录并以非零状态结束。

mod program;

use faux_exec::{
    ir::Program,
    reference::{ExecutionFault, FrameMeter, Session},
};
use faux_mid::{build, checks, eval::Differ, fold, inline, ir::Module, memory, meter, promote, verify, version};
use faux_vm::{Budget, Passes, compile, compile_optimized};
use program::{Random, Source, generate, smaller};
use std::{
    collections::BTreeSet,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

const AMPLE: u64 = 4096;
const FRAMES: usize = 3;

#[derive(Default)]
struct Totals {
    programs: AtomicU64,
    comparisons: AtomicU64,
    faults: AtomicU64,
    versioned: AtomicU64,
    /// 原生后端尚不支持的程序。
    unsupported: AtomicU64,
}

/// 按遍掩码跑一条管线；全开时与原生的全速版管线同序。
fn pipeline(program: &Program, mask: u64) -> Result<(Module, bool), String> {
    let on = |bit: u64| mask & (1 << bit) != 0;
    let mut module = build::module(program)?;
    if on(0) {
        module = inline::run(&module, inline::Options::capped(4000))?.module;
    }
    if on(1) {
        module = promote::run(&module)?.module;
    }
    if on(2) {
        module = fold::run(&module, &Default::default(), fold::Options::closed())?;
    }
    if on(3) {
        memory::eliminate(&mut module);
    }
    if on(4) {
        checks::eliminate(&mut module);
    }
    let mut versioned = false;
    if on(5) {
        meter::localize(&mut module);
        if on(6) {
            let changed = version::run(&mut module);
            versioned = !changed.is_empty();
            if on(4) {
                checks::eliminate_in(&mut module, &changed);
            }
        }
    }
    verify::verify(&module).map_err(|errors| format!("校验失败：{errors:?}"))?;
    Ok((module, versioned))
}

/// 围绕恰好够用的用量取几个边界点，再加几个随机点。
fn points(random: &mut Random, budget: u64, fuel: u64) -> Vec<(u64, u64)> {
    let mut points = BTreeSet::from([(AMPLE, AMPLE), (budget, fuel)]);
    for back in 1..=4 {
        points.insert((budget.saturating_sub(back), AMPLE));
        points.insert((AMPLE, fuel.saturating_sub(back)));
    }
    for _ in 0..4 {
        points.insert((random.below(budget + 2), AMPLE));
        points.insert((AMPLE, random.below(fuel + 2)));
    }
    points.into_iter().collect()
}

fn check_mid(program: &Program, seed: u64, totals: &Totals) -> Result<(), String> {
    let mut random = Random::new(seed ^ 0xa5a5);
    for mask in [0x7f, random.below(0x80)] {
        let (module, versioned) = pipeline(program, mask).map_err(|error| format!("遍 {mask:#x}：{error}"))?;
        totals.versioned.fetch_add(versioned.into(), Ordering::Relaxed);
        for owner in [None, Some("entry".to_owned())] {
            let start = Differ::new_with_owner(program, &module, owner.clone())?;
            let at = |budget, fuel| format!("求值器，遍 {mask:#x}，归属 {owner:?}，预算 {budget} 燃料 {fuel}");
            let ample = start.clone().advance(AMPLE, AMPLE).map_err(|error| format!("{}：{error}", at(AMPLE, AMPLE)))?;
            totals.faults.fetch_add(ample.outcome.is_err().into(), Ordering::Relaxed);
            for (budget, fuel) in points(&mut random, AMPLE - ample.budget, AMPLE - ample.fuel) {
                start.clone().advance(budget, fuel).map_err(|error| format!("{}：{error}", at(budget, fuel)))?;
                totals.comparisons.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    Ok(())
}

/// 被测的一侧：推进一帧，读出整个资源。
trait Engine {
    fn step(&mut self, budget: u64, fuel: u64) -> Result<(), ExecutionFault>;
    fn grid(&self) -> serde_json::Value;
}

struct Interpreter<'a> {
    simulation: faux_vm::Simulation<'a>,
    systems: [String; 1],
}

impl Engine for Interpreter<'_> {
    fn step(&mut self, budget: u64, fuel: u64) -> Result<(), ExecutionFault> {
        self.simulation
            .step::<true>(&self.systems, vec![], FrameMeter { budget, fuel })
            .unwrap()
            .map(|_| ())
            .map_err(|failure| ExecutionFault {
                kind: failure.kind,
                frame: failure.frame,
                segment: failure.segment,
                site: failure.site.clone(),
            })
    }

    fn grid(&self) -> serde_json::Value {
        self.simulation.resources()["grid"].clone()
    }
}

struct Native<'a> {
    session: faux_native::program::run::Session<'a>,
    systems: [String; 1],
}

impl Engine for Native<'_> {
    fn step(&mut self, budget: u64, fuel: u64) -> Result<(), ExecutionFault> {
        self.session.step(&self.systems, vec![], budget, fuel).map(|_| ())
    }

    fn grid(&self) -> serde_json::Value {
        self.session.resource("grid")
    }
}

/// 参考执行器从头以充裕计量推进 `frames` 帧，再以给定计量推进一帧。
fn replay(program: &Program, frames: usize, budget: u64, fuel: u64) -> Result<Result<(), ExecutionFault>, String> {
    let systems = [program.config.entry.clone()];
    let mut reference = Session::new(program)?;
    for _ in 0..frames {
        reference.step(&systems, vec![], FrameMeter { budget: AMPLE, fuel: AMPLE })?.map_err(|fault| format!("{fault:?}"))?;
    }
    Ok(reference.step(&systems, vec![], FrameMeter { budget, fuel })?.map(|_| ()))
}

/// 第 `frame` 帧结局与充裕时相同所需的最少预算（或燃料）。
fn need(program: &Program, frame: usize, axis: usize, ample: &Result<(), ExecutionFault>) -> Result<u64, String> {
    let (mut low, mut high) = (0, AMPLE);
    while low < high {
        let middle = (low + high) / 2;
        let (budget, fuel) = if axis == 0 { (middle, AMPLE) } else { (AMPLE, middle) };
        if replay(program, frame, budget, fuel)? == *ample { high = middle } else { low = middle + 1 }
    }
    Ok(low)
}

/// 一帧要走的计量点：差一点和随机偏少的在前（耗尽的帧回滚，不改世界），恰好够用的最后。
fn schedule(program: &Program, seed: u64) -> Result<Vec<Vec<(u64, u64)>>, String> {
    let mut random = Random::new(seed ^ 0x5a5a);
    let mut frames = vec![];
    for frame in 0..FRAMES {
        let ample = replay(program, frame, AMPLE, AMPLE)?;
        let (budget, fuel) = (need(program, frame, 0, &ample)?, need(program, frame, 1, &ample)?);
        let mut points = vec![];
        for _ in 0..3 {
            points.push((random.below(budget + 1), AMPLE));
            points.push((AMPLE, random.below(fuel + 1)));
        }
        for back in (1..=4).rev() {
            points.push((budget.saturating_sub(back), AMPLE));
            points.push((AMPLE, fuel.saturating_sub(back)));
        }
        points.retain(|&(b, f)| b < budget || f < fuel);
        points.push((budget, fuel));
        frames.push(points);
        if ample.is_err() {
            break;
        }
    }
    Ok(frames)
}

fn against_reference(
    program: &Program,
    schedule: &[Vec<(u64, u64)>],
    totals: &Totals,
    name: &str,
    mut engine: impl Engine,
) -> Result<(), String> {
    let systems = [program.config.entry.clone()];
    let mut reference = Session::new(program)?;
    for (frame, points) in schedule.iter().enumerate() {
        for &(budget, fuel) in points {
            let expected = reference.step(&systems, vec![], FrameMeter { budget, fuel })?.map(|_| ());
            let actual = engine.step(budget, fuel);
            totals.comparisons.fetch_add(1, Ordering::Relaxed);
            if actual != expected {
                return Err(format!("{name}，第 {frame} 帧，预算 {budget} 燃料 {fuel}：得到 {actual:?}，应为 {expected:?}"));
            }
            let (got, want) = (engine.grid(), reference.world.resource_snapshot()["grid"].clone());
            if got != want {
                return Err(format!("{name}，第 {frame} 帧，预算 {budget} 燃料 {fuel}：资源为 {got}，应为 {want}"));
            }
        }
    }
    Ok(())
}

fn check_interpreter(program: &Program, seed: u64, schedule: &[Vec<(u64, u64)>], totals: &Totals) -> Result<(), String> {
    let systems = || [program.config.entry.clone()];
    let code = compile(program)?;
    against_reference(program, schedule, totals, "未优化解释器", Interpreter { simulation: code.simulation(), systems: systems() })?;
    let mask = Random::new(seed ^ 0x3c3c).next();
    let some = Passes {
        inline: mask & 1 != 0,
        promote: mask & 2 != 0,
        fold: mask & 4 != 0,
        checks: mask & 8 != 0,
        memory: mask & 16 != 0,
    };
    for passes in [Passes::ALL, some] {
        let (code, _) = compile_optimized(program, passes, Budget::default())?;
        let name = format!("优化解释器 {passes:?}");
        against_reference(program, schedule, totals, &name, Interpreter { simulation: code.simulation(), systems: systems() })?;
    }
    Ok(())
}

fn check_native(program: &Program, schedule: &[Vec<(u64, u64)>], totals: &Totals) -> Result<(), String> {
    use faux_native::program::{lower_all_native_hosted, run::{Library, Session}};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let roots = [program.config.entry.clone()];
    let image = match lower_all_native_hosted(program, &roots, &roots) {
        Ok(image) => image,
        Err(error) if error.starts_with("无法降低区域入口") => {
            if std::env::var_os("SHOW_UNSUPPORTED").is_some() {
                eprintln!("{error}");
            }
            totals.unsupported.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        Err(error) => return Err(format!("原生降级：{error}")),
    };
    let dir = std::env::temp_dir().join(format!("midend-fuzz-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let result = (|| {
        let write = |name: &str, text: &str| fs::write(dir.join(name), text).map_err(|error| error.to_string());
        let library = dir.join(format!("region.{}", std::env::consts::DLL_EXTENSION));
        write("program.ll", &image.ll)?;
        let mut clang = Command::new(faux_native::aot::find_clang().map_err(|error| format!("{error:?}"))?);
        clang.current_dir(&dir).args(["-O2", "-w", "program.ll"]);
        if let Some((header, source)) = image.hosted_source() {
            write("n3.h", &header)?;
            write("hosted.c", &source)?;
            clang.arg("hosted.c");
        }
        clang.arg(if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" }).arg("-fPIC").arg("-o").arg(&library);
        if !clang.status().map_err(|error| error.to_string())?.success() {
            return Err("clang 编译失败".to_owned());
        }
        let library = unsafe { Library::open(&library) }.map_err(|error| error.to_string())?;
        let session = unsafe { Session::new(program, &image, &library) }.map_err(|error| error.to_string())?;
        against_reference(program, schedule, totals, "原生", Native { session, systems: roots.clone() })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

fn check(source: &Source, seed: u64, native: bool, totals: &Totals) -> Result<(), String> {
    catch_unwind(AssertUnwindSafe(|| {
        let program: Program = source.text().parse()?;
        program.check().map_err(|error| format!("生成器出错：{error}"))?;
        check_mid(&program, seed, totals)?;
        let schedule = schedule(&program, seed)?;
        check_interpreter(&program, seed, &schedule, totals)?;
        if native {
            check_native(&program, &schedule, totals)?;
        }
        Ok(())
    }))
    .unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()));
        Err(format!("崩溃：{}", text.unwrap_or_default().lines().next().unwrap_or_default()))
    })
}

/// 错误的种类：缩小时只接受同一类的失败，避免滑到另一个问题上。
fn class(error: &str) -> String {
    error.split(['，', '：', ' ']).next().unwrap_or_default().to_owned()
}

fn shrink(mut source: Source, seed: u64, native: bool, mut error: String) -> (Source, String) {
    let totals = Totals::default();
    let wanted = class(&error);
    // 只要错误不出在原生一侧，缩小时就不必每次都编译原生代码。
    let native = native && check(&source, seed, false, &totals).is_ok();
    let mut tries = 0;
    'again: loop {
        for next in smaller(&source) {
            tries += 1;
            if tries > if native { 40 } else { 4000 } {
                break 'again;
            }
            if let Err(found) = check(&next, seed, native, &totals)
                && class(&found) == wanted
            {
                (source, error) = (next, found);
                continue 'again;
            }
        }
        break;
    }
    (source, error)
}

/// 原生代码出错可能直接弄垮进程，所以按批放进子进程；垮掉的批逐个种子重跑，指出是哪一个。
fn supervise(first: u64, count: u64, threads: usize, out: &std::path::Path) -> i32 {
    const BATCH: u64 = 200;
    let run = |first: u64, count: u64, threads: usize| {
        Command::new(std::env::current_exe().unwrap())
            .args([first.to_string(), count.to_string(), threads.to_string()])
            .args(["--native", "--worker", "--out"])
            .arg(out)
            .status()
            .unwrap()
            .code()
    };
    let mut failed = false;
    let mut at = first;
    while at < first + count && !failed {
        let size = BATCH.min(first + count - at);
        match run(at, size, threads) {
            Some(0) => {}
            Some(_) => failed = true,
            None => {
                failed = true;
                let seed = (at..at + size).find(|seed| run(*seed, 1, 1).is_none());
                println!("分叉：原生进程被信号终止，种子 {seed:?}（{at} 起的 {size} 个之中）");
            }
        }
        at += size;
    }
    failed.into()
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let native = args.iter().position(|arg| arg == "--native").map(|at| args.remove(at)).is_some();
    let worker = args.iter().position(|arg| arg == "--worker").map(|at| args.remove(at)).is_some();
    let out = args.iter().position(|arg| arg == "--out").map(|at| args.drain(at..at + 2).nth(1).unwrap());
    let out = PathBuf::from(out.unwrap_or_else(|| "midend-found".into()));
    let number = |text: &String| text.parse::<u64>().expect("需要整数");
    if args.first().map(String::as_str) == Some("show") {
        let seed = number(&args[1]);
        let source = generate(seed, native);
        print!("{}", source.text());
        eprintln!("{:?}", check(&source, seed, native, &Totals::default()));
        return;
    }
    let [first, count, rest @ ..] = args.as_slice() else {
        eprintln!("用法：faux-midend-fuzz <起始种子> <数量> [线程数] [--native] [--out 目录]");
        std::process::exit(2);
    };
    let (first, count) = (number(first), number(count));
    let threads = rest.first().map_or(4, |text| number(text) as usize);
    if native && !worker {
        std::process::exit(supervise(first, count, threads, &out));
    }
    // 崩溃在 `check` 里接住并记成失败，这里不刷屏。
    std::panic::set_hook(Box::new(|_| {}));
    let totals = Totals::default();
    let next = AtomicU64::new(first);
    let found = Mutex::new(vec![]);
    let failures = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let worker = || {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= first + count || failures.load(Ordering::Relaxed) >= 8 {
                        break;
                    }
                    let source = generate(seed, native);
                    totals.programs.fetch_add(1, Ordering::Relaxed);
                    if let Err(error) = check(&source, seed, native, &totals) {
                        failures.fetch_add(1, Ordering::Relaxed);
                        let (source, error) = shrink(source, seed, native, error);
                        found.lock().unwrap().push((seed, source.text(), error));
                    }
                }
            };
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, worker).unwrap();
        }
    });
    let load = |value: &AtomicU64| value.load(Ordering::Relaxed);
    println!(
        "程序 {}，对照 {} 次，充裕计量下仍出故障的运行 {} 次，做了循环快版的管线 {} 条，原生不支持 {} 个",
        load(&totals.programs), load(&totals.comparisons), load(&totals.faults), load(&totals.versioned), load(&totals.unsupported)
    );
    let found = found.into_inner().unwrap();
    for (seed, text, error) in &found {
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join(format!("{seed}.exec")), format!("# 种子 {seed}\n# {}\n{text}", error.replace('\n', " "))).unwrap();
        println!("分叉：种子 {seed}：{}", error.chars().take(600).collect::<String>());
    }
    std::process::exit(i32::from(!found.is_empty()));
}
