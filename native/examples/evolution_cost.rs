//! cargo run --manifest-path native/Cargo.toml --release --features faux-vm/count --example evolution_cost
use faux::SourceFile;
use faux_exec::reference::FrameMeter;
use faux_native::{
    aot::{AotModule, AotSession},
    delivery::{Executable, Instance, Profile, Report},
};
use faux_pipeline::{Script, release::Release};
use faux_vm::count;
use serde_json::{Value, json};
use std::{env, fs, path::Path, process::Command, rc::Rc, time::Instant};

const TOTAL: i32 = 2_000;
const WARMUP: usize = 8;
const ROUNDS: usize = 11;
const REPEAT: usize = 16;
const SEED: i32 = 41;
const BASE: &str = include_str!("../../bench/evolution/base.fox");
const EDIT: &str = include_str!("../../bench/evolution/edit.fox");
const LEAF: &str = include_str!("../../bench/evolution/leaf.fox");

// 另取当前线程实际获得的 CPU 时间，用来区分工作量和等候调度的时间。
// 只在有明确 timespec 布局的实验平台使用，其他平台保留原有的墙钟数据。
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn thread_ns() -> Option<u128> {
    use std::ffi::{c_int, c_long};
    #[repr(C)]
    struct Timespec {
        sec: c_long,
        nsec: c_long,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: c_int, output: *mut Timespec) -> c_int;
    }
    const CLOCK_THREAD_CPUTIME_ID: c_int = 3;
    let mut time = Timespec { sec: 0, nsec: 0 };
    // SAFETY: Linux LP64 的 timespec 为两个 long，指针在调用期间有效且可写。
    (unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut time) } == 0)
        .then(|| time.sec as u128 * 1_000_000_000 + time.nsec as u128)
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn thread_ns() -> Option<u128> {
    None
}

fn script() -> Script {
    serde_json::from_value(json!({"frames":0})).unwrap()
}

fn memory() -> Value {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |label: &str| {
        status.lines().find_map(|line| {
            line.strip_prefix(label)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
    };
    json!({"rss_kib":kb("VmRSS:"), "peak_kib":kb("VmHWM:")})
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

fn sample(version: &str, name: &str, input: &[i32], sessions: &mut [(&str, AotSession)]) -> Value {
    let entry = format!("load::{name}");
    let args: Vec<_> = input.iter().map(|n| json!(n)).collect();
    let expected = run(&mut sessions[0].1, &entry, &args);
    let mut result = json!({"version":version,"entry":name,"input":input,"result":expected,
        "warmup":WARMUP,"rounds":ROUNDS,"repeat":REPEAT,"instrumented":count::ENABLED});
    for (mode, session) in sessions.iter_mut() {
        for _ in 0..WARMUP {
            assert_eq!(run(session, &entry, &args), expected, "{mode} {entry}");
        }
    }
    // 轮流改变各策略的先后顺序，计数时单独再跑一次。
    let start = Instant::now();
    let cpu_start = thread_ns();
    let mut times = vec![vec![]; sessions.len()];
    let mut intervals = vec![vec![]; sessions.len()];
    let mut cpu = vec![vec![]; sessions.len()];
    for round in 0..ROUNDS {
        for shift in 0..sessions.len() {
            let i = (shift + round) % sessions.len();
            let (mode, session) = &mut sessions[i];
            let cpu_begin = thread_ns();
            let begin = Instant::now();
            for _ in 0..REPEAT {
                assert_eq!(run(session, &entry, &args), expected, "{mode} {entry}");
            }
            let elapsed = begin.elapsed().as_nanos();
            if let Some(start) = cpu_start {
                let begin = cpu_begin.expect("线程时钟不可用");
                let end = thread_ns().expect("线程时钟不可用");
                cpu[i].push((begin - start, end - begin));
            }
            times[i].push(elapsed as f64 / REPEAT as f64);
            intervals[i].push((begin.duration_since(start).as_nanos(), elapsed));
        }
    }
    for ((((mode, session), mut timings), intervals), cpu) in
        sessions.iter_mut().zip(times).zip(intervals).zip(cpu)
    {
        timings.sort_by(f64::total_cmp);
        result[*mode] = json!({
            "intervals_ns":intervals, "ns": timings[ROUNDS/2], "min":timings[0], "max":timings[ROUNDS-1],
        });
        if cpu_start.is_some() {
            result[*mode]["thread_intervals_ns"] = json!(cpu);
        }
        if count::ENABLED {
            count::start();
            assert_eq!(run(session, &entry, &args), expected);
            let stats = count::take();
            assert_ne!(stats.native_calls + stats.ops, 0);
            if *mode != "interp" {
                assert_eq!(stats.ops, 0);
            }
            let row = &mut result[*mode];
            row["bridges"] = json!(stats.bridges);
            row["ops"] = json!(stats.ops);
            row["to_vm"] = json!(stats.native_to_vm);
            row["to_native"] = json!(stats.vm_to_native);
            row["to_jit"] = json!(stats.aot_to_jit);
            row["to_aot"] = json!(stats.jit_to_aot);
        }
    }
    if count::ENABLED && result.get("interp").is_some() {
        assert_eq!(result["interp"]["to_vm"], result["jit"]["to_jit"]);
        assert_eq!(result["interp"]["to_native"], result["jit"]["to_aot"]);
    }
    result
}

fn built(release: &Release, cache: &Path, profile: Profile) -> Result<Executable, String> {
    let app = Executable::build(release.clone(), script(), cache, profile)?;
    assert!(app.report().compiled.is_empty() && app.report().bytecode.is_empty());
    Ok(app)
}

fn prepare(base: &Rc<Executable>, next: &Release) -> Result<Rc<Executable>, String> {
    let mut instance = Instance::shared(base.clone()).map_err(|e| e.to_string())?;
    let before = memory();
    let start = Instant::now();
    let plan = instance
        .prepare(next.clone(), Default::default())
        .map_err(|e| e.to_string())?;
    let wall = start.elapsed().as_nanos();
    let after = memory();
    let start = Instant::now();
    instance.adopt(plan).map_err(|e| e.to_string())?;
    let pause = start.elapsed().as_nanos();
    let exe = instance.executable().clone();
    let report = exe.report();
    assert_eq!(instance.current_release().version(), next.version());
    println!(
        "{}",
        json!({
            "prepare":report.profile,"version":report.version,"before":before,"after":after,"adopt_ns":pause,
            "wall_ns":wall,"select_ns":report.prepare_ns,"compile_ns":report.compile_ns,
            "rejected":report.rejected.iter().map(|r|(&r.entry.region, &r.symbol, &r.fact)).collect::<Vec<_>>(),
            "reused":report.aot, "inlined":report.aot_inlines, "compiled":report.compiled,"bytecode":report.bytecode,
        })
    );
    Ok(exe)
}

fn reopen(
    path: &Path,
    profile: Profile,
    active: Option<(&Report, std::thread::ThreadId)>,
) -> Result<(), String> {
    let before = memory();
    let start = Instant::now();
    let app = Executable::load(path, profile)?;
    let wall = start.elapsed().as_nanos();
    let report = app.report();
    let origin = if let Some((original, owner)) = active {
        assert_eq!(original.version, report.version);
        assert_eq!(original.aot, report.aot);
        assert_eq!(original.bytecode, report.bytecode);
        assert_eq!(original.compiled, report.reused_jit);
        assert!(report.compiled.is_empty() && report.compile_ns == 0);
        if owner == std::thread::current().id() {
            "same_thread"
        } else {
            "worker"
        }
    } else {
        assert!(report.reused_jit.is_empty());
        assert_eq!(!report.compiled.is_empty(), profile == Profile::Jit);
        "new_process"
    };
    let result = run(
        &mut app.session(None)?,
        "load::outer",
        &[json!(SEED), json!(TOTAL), json!(TOTAL)],
    );
    assert_eq!(
        result,
        (0..TOTAL).fold(SEED, |x, _| (x * 3 + 7) % 32749) as i64
    );
    println!(
        "{}",
        json!({"restart":profile,"reload":origin,"version":report.version,
        "result":result,"input":[SEED,TOTAL,TOTAL],"wall_ns":wall,"compile_ns":report.compile_ns,
        "compiled":report.compiled,"reused_jit":report.reused_jit,"bytecode":report.bytecode,
        "before":before,"after":memory()})
    );
    Ok(())
}

// 同一份未改程序、同一运行 ABI。按实际写出的入口和库文件比较构建差异。
// 镜像字节数不包含清单、JIT 或运行时，计数构建与计时构建的字节数可不同。
fn controls(dir: &Path, fixed: &AotModule, editable: &Executable) -> Result<Value, String> {
    let plain = dir.join("fixed");
    let app = dir.join("editable");
    let read = |file| -> Result<Value, String> {
        let bytes = fs::read(file).map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    };
    let one = read(fixed.export_bundle(&plain, &Default::default())?)?;
    editable.export(&app)?;
    let two = read(app.join("release.json"))?;
    let catalog = &two["catalog"];
    let measure = |catalog: &Value, file: std::path::PathBuf| -> Result<Value, String> {
        let image = &catalog["image"];
        let table = match catalog.get("table") {
            None => 0,
            Some(symbols) => symbols.as_object().ok_or("无效的读表入口")?.len(),
        };
        let hosted = image["hosted"].as_array().ok_or("缺少区域目录")?;
        let tabled = hosted.iter().filter(|h| h["tabled"] == true).count();
        let guarded = hosted
            .iter()
            .filter(|h| {
                h["guards"]
                    .as_array()
                    .is_some_and(|guards| !guards.is_empty())
            })
            .count();
        Ok(json!({
            "image_bytes":fs::metadata(file).map_err(|e| e.to_string())?.len(),
            "bridges":image["symbols"].as_object().ok_or("缺少原生入口")?.len(),
            "table_bridges":table,
            "closed":hosted.len()-tabled,
            "tabled":tabled,
            "guarded":guarded,
        }))
    };
    let left = measure(
        &one,
        plain.join(one["library_file"].as_str().ok_or("缺少固定镜像")?),
    )?;
    let file = format!(
        "base-{}.{}",
        two["library"].as_str().ok_or("缺少基础镜像")?,
        env::consts::DLL_EXTENSION
    );
    let right = measure(catalog, app.join(file))?;
    assert_eq!(left["table_bridges"], 0);
    assert_eq!(left["tabled"], 0);
    assert_eq!(left["guarded"], 0);
    assert_eq!(left["bridges"], right["bridges"]);
    assert_eq!(left["closed"], right["closed"]);
    assert_ne!(right["table_bridges"], 0);
    assert_ne!(right["tabled"], 0);
    Ok(json!({"plain":left, "unchanged":right}))
}

fn experiment(dir: &Path) -> Result<(), String> {
    let cache = dir.join("cache");
    let release = Release::compile(&[SourceFile {
        path: "base.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])?;
    let initial = Rc::new(built(&release, &cache, Profile::Interpreter)?);
    let jit = Rc::new(built(&release, &cache, Profile::Jit)?);
    let loaded = initial.loaded();
    let roots: Vec<_> = loaded
        .systems()
        .iter()
        .chain(loaded.views())
        .cloned()
        .collect();
    let plain = AotModule::compile_fixed(&loaded.program, &roots, loaded.views(), &cache)?;
    assert!(plain.bytecode_entries().is_empty());
    for root in ["load::inner", "load::outer"] {
        assert!(plain.hosted_entries().contains(&root));
        assert!(initial.report().aot_inlines.contains_key(root));
    }
    let controls = controls(dir, &plain, &initial)?;
    for name in ["inner", "outer"] {
        let mut row = sample(
            release.version(),
            name,
            &[SEED, TOTAL, TOTAL],
            &mut [
                ("plain", plain.session(None)?),
                ("unchanged", initial.session(None)?),
            ],
        );
        row["controls"] = controls.clone();
        println!("{row}");
    }

    for (kind, edit) in [("kernel", EDIT), ("tree", LEAF)] {
        let changed = release.derive(&release.change(&json!([{"add":edit}]))?)?;
        println!("{}", json!({"edit":kind,"version":changed.version()}));
        let full = built(&changed, &cache, Profile::Interpreter)?;
        let delta = prepare(&initial, &changed)?;
        let machine = prepare(&jit, &changed)?;
        for app in [&delta, &machine] {
            assert_eq!(app.report().version, full.report().version);
        }
        let mut sessions = [
            ("aot", full.session(None)?),
            ("interp", delta.session(None)?),
            ("jit", machine.session(None)?),
        ];
        if kind == "tree" {
            println!(
                "{}",
                sample(changed.version(), "tree", &[SEED, 256], &mut sessions)
            );
            continue;
        }
        let path = dir.join("published");
        delta.export(&path)?;
        for mode in ["interp", "jit"] {
            let status = Command::new(env::current_exe().unwrap())
                .arg(&path)
                .arg(mode)
                .status()
                .unwrap();
            assert!(status.success());
        }
        // 保留同一基础镜像的活动会话，另从磁盘重开。上面两个子进程没有这些引用。
        let owner = std::thread::current().id();
        for report in [delta.report(), machine.report()] {
            let load = || reopen(&path, report.profile, Some((report, owner)));
            load()?;
            std::thread::scope(|scope| scope.spawn(load).join().unwrap())?;
        }
        for n in [0, TOTAL] {
            println!(
                "{}",
                sample(changed.version(), "kernel", &[SEED, n], &mut sessions)
            );
        }
        for name in ["empty", "narrow", "wide"] {
            let row = sample(changed.version(), name, &[SEED, 256], &mut sessions);
            if count::ENABLED {
                assert_eq!(row["interp"]["to_vm"], 256);
                assert_eq!(
                    row["interp"]["to_native"],
                    if name == "empty" { 0 } else { 256 }
                );
            }
            println!("{row}");
        }
        for hot in [0, TOTAL / 100, TOTAL / 10, TOTAL / 2, TOTAL] {
            let mut answers = vec![];
            for name in ["inner", "outer"] {
                let row = sample(changed.version(), name, &[SEED, hot, TOTAL], &mut sessions);
                if count::ENABLED {
                    assert_eq!(
                        row["interp"]["to_vm"],
                        if name == "inner" { hot } else { hot.signum() }
                    );
                    assert_eq!(row["interp"]["to_native"], 0);
                }
                answers.push(row["result"].clone());
                println!("{row}");
            }
            assert_eq!(answers[0], answers[1]);
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    if let Some(path) = env::args_os().nth(1) {
        return reopen(
            Path::new(&path),
            match env::args().nth(2).as_deref() {
                Some("interp") => Profile::Interpreter,
                Some("jit") => Profile::Jit,
                _ => return Err("重启模式无效".into()),
            },
            None,
        );
    }
    let work = env::temp_dir().join(format!("faux-evolution-cost-{}", std::process::id()));
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let result = experiment(&work);
    fs::remove_dir_all(work).map_err(|e| e.to_string())?;
    result
}
