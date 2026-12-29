use crate::{
    MODS,
    engine::{Game, Module, Paths},
    symbols,
};
use serde_json::{Value, json};
use std::{fs, time::Instant};

const WARMUP: usize = 60;
const ROUND: usize = 1000;

fn advance(game: &mut Game<'_>) -> Result<(), String> {
    if game.advance(vec![])?.is_none() || !game.view_errors.is_empty() {
        return Err(format!("采样中断：{:?} {:?}", game.fault, game.view_errors));
    }
    Ok(())
}

fn distribution(times: &mut [u64]) -> Value {
    times.sort_unstable();
    let n = times.len();
    let ms = |i: usize| times[i] as f64 / 1_000_000.0;
    json!({
        "median_ms": (ms(n / 2 - 1) + ms(n / 2)) / 2.0,
        "p95_ms": ms((95 * n).div_ceil(100) - 1),
        "p99_ms": ms((99 * n).div_ceil(100) - 1),
        "max_ms": ms(n - 1),
    })
}

fn measure(paths: &Paths, enabled: &[&str]) -> Result<Value, String> {
    let names: Vec<_> = enabled.iter().map(|s| s.to_string()).collect();
    let start = Instant::now();
    let module = Module::load(paths, &names)?;
    let mut warm = module.start()?;
    let load_ms = start.elapsed().as_secs_f64() * 1000.0;
    let reload = Instant::now();
    let cached = Module::load(paths, &names)?;
    let reopened = cached.start()?;
    let reload_ms = reload.elapsed().as_secs_f64() * 1000.0;
    drop(reopened);
    if cached.metrics["interpreted"] != json!([]) && cached.metrics["cache_hit"] != true {
        return Err("相同制品再次装载没有命中字节码缓存".into());
    }
    drop(cached);
    for _ in 0..WARMUP {
        advance(&mut warm)?;
    }
    drop(warm);

    // 两组都计两局 [0,1000)，每局重开不计时。
    let mut times = Vec::with_capacity(2 * ROUND);
    for _ in 0..2 {
        let mut game = module.start()?;
        for _ in 0..ROUND {
            let begin = Instant::now();
            advance(&mut game)?;
            times.push(begin.elapsed().as_nanos() as u64);
        }
    }
    let stats = distribution(&mut times);

    // 两局输入与种子相同。另重放一局追踪实际进入的独立入口，不把内联体算作一次调用。
    let mut replay = module.session(true)?;
    symbols::take(&module.image);
    faux_vm::count::start();
    let replayed = (0..ROUND).try_for_each(|_| advance(&mut replay));
    let counts = faux_vm::count::take();
    let native = symbols::take(&module.image);
    replayed?;
    let interpreted = counts.regions.keys().collect::<Vec<_>>();
    let all_native = module.metrics["interpreted"] == json!([]);
    if native.is_empty() || all_native != interpreted.is_empty() {
        return Err("重放未进入预期的执行引擎".into());
    }
    Ok(json!({
        "mods":names, "load_ms":load_ms, "reload_ms":reload_ms, "load":module.metrics,
        "warmup_frames":WARMUP, "round_frames":ROUND, "frames":times.len(),
        "frame":stats, "entered":{"native":native, "interpreted":interpreted},
    }))
}

pub fn run(paths: &Paths) -> Result<Value, String> {
    let platform = if cfg!(target_abi = "sim") {
        "ios-simulator"
    } else {
        std::env::consts::OS
    };
    let mut results = vec![];
    for mods in [&[][..], MODS] {
        let result = measure(paths, mods)?;
        println!("FAUX_BENCH {platform} {result}");
        results.push(result);
    }
    let report = json!({"platform":platform, "results":results});
    fs::create_dir_all(&paths.data).map_err(|e| e.to_string())?;
    fs::write(paths.data.join("benchmark.json"), report.to_string()).map_err(|e| e.to_string())?;
    Ok(json!({"platform":platform,"frames":2*ROUND,"cases":2}))
}

#[test]
fn percentiles_use_sorted_frame_times() {
    let mut times: Vec<_> = (1..=2000).rev().map(|n| n * 1_000_000).collect();
    assert_eq!(
        distribution(&mut times),
        json!({
            "median_ms":1000.5, "p95_ms":1900.0, "p99_ms":1980.0, "max_ms":2000.0,
        })
    );
}
