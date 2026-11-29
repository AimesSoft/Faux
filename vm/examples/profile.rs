//! 单独计时或剖析一个引擎，支持与逐帧对照相同的输入脚本。
use faux_exec::reference::{Event, FrameMeter, Session};
use std::time::Instant;
mod support;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("缺执行形路径")?;
    let root = args.next().ok_or("缺开局入口")?;
    let frames: usize = args.next().ok_or("缺帧数")?.parse().map_err(|_| "帧数不合法")?;
    let mut systems: Vec<_> = args.collect();
    let (mut reference, mut scripted, mut cache, mut rust) = (false, false, false, false);
    let mut host_exits = false;
    while let Some(flag) = systems.last() {
        match flag.as_str() {
            "--exec" => reference = true,
            "--script" => scripted = true,
            "--leaf-cache" => cache = true,
            "--rust" => rust = true,
            "--host-exits" => host_exits = true,
            _ => break,
        }
        systems.pop();
    }
    let (source, inputs, warmup) = support::load(&path, frames, scripted)?;
    if host_exits && (reference || rust || !cfg!(feature = "portable")) {
        return Err("宿主出口计量需要整函数核心".into());
    }
    let meter = || FrameMeter { budget: source.config.budget, fuel: source.config.fuel };
    if reference {
        let start = Instant::now();
        let mut session = Session::new(&source)?;
        session.root(&root, 0, false, meter())?.map_err(|error| format!("开局失败：{error:?}"))?;
        println!("开局 {:.6} ms", start.elapsed().as_secs_f64() * 1000.0);
        return measure(inputs, warmup, |input| session.step(&systems, input, meter())?.map(|_| ()).map_err(|error| format!("帧故障：{error:?}")));
    }
    let mut code = faux_vm::compile(&source)?;
    if rust {
        #[cfg(feature = "portable")]
        code.disable_portable();
    }
    if cache {
        code.set_leaf_cache(true);
    }
    let start = Instant::now();
    let mut vm = code.simulation();
    vm.root::<true>(&root, meter())?.map_err(|error| format!("开局失败：{error:?}"))?;
    println!("开局 {:.6} ms", start.elapsed().as_secs_f64() * 1000.0);
    #[cfg(feature = "portable")]
    let steady_frames = inputs.len().saturating_sub(warmup);
    #[cfg(feature = "portable")]
    let mut frame = 0;
    measure(inputs, warmup, |input| {
        #[cfg(feature = "portable")]
        {
            if host_exits && frame == warmup { vm.profile_whole_exits(); }
            frame += 1;
        }
        vm.step::<true>(&systems, input, meter())?.map(|_| ()).map_err(|error| format!("帧故障：{error:?}"))
    })?;
    #[cfg(feature = "portable")]
    if host_exits {
        for (kind, count, ns) in vm.whole_exit_stats() {
            println!("宿主出口 {kind}：{:.3} 次/帧，{:.1} ns/次，{:.3} µs/帧",
                count as f64 / steady_frames as f64, ns as f64 / count as f64,
                ns as f64 / (1000. * steady_frames as f64));
        }
    }
    println!("实体 {}", vm.entities().len());
    println!("叶缓存（探测、命中、桶字节）{:?}", vm.leaf_cache_stats());
    println!("生成段（进入次数、操作数）{:?}", vm.portable_stats());
    println!("整函数入口 {}", vm.whole_entries());
    Ok(())
}

fn measure(inputs: Vec<Vec<Event>>, warmup: usize, mut step: impl FnMut(Vec<Event>) -> Result<(), String>) -> Result<(), String> {
    let mut samples = vec![];
    for (frame, input) in inputs.into_iter().enumerate() {
        let start = Instant::now();
        step(input)?;
        if frame >= warmup {
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    samples.sort_by(f64::total_cmp);
    if samples.is_empty() { return Err("缺少预热后的帧".into()); }
    println!("稳态 {} 帧，中位数 {:.6} ms/帧；P10 {:.6}；P90 {:.6}", samples.len(), (samples[(samples.len()-1)/2]+samples[samples.len()/2])/2., samples[samples.len()/10], samples[samples.len()*9/10]);
    println!("稳态均值 {:.6} ms/帧", samples.iter().sum::<f64>() / samples.len() as f64);
    Ok(())
}
