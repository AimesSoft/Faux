//! 只跑快版，给系统剖析器用：参数同 simulation，打印稳态每帧耗时。
use faux_exec::{ir::Program, reference::{FrameMeter, Session}};
use std::time::Instant;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("缺执行形路径")?;
    let root = args.next().ok_or("缺开局入口")?;
    let frames: usize = args.next().ok_or("缺帧数")?.parse().map_err(|_| "帧数不合法")?;
    let systems: Vec<_> = args.collect();
    let source: Program = std::fs::read_to_string(path)
        .map_err(|error| format!("读取执行形失败：{error}"))?
        .parse()?;
    let code = faux_vm::compile(&source)?;
    let meter = || FrameMeter { budget: source.config.budget, fuel: source.config.fuel };
    let reference = systems.last().is_some_and(|flag| flag == "--exec");
    let mut systems = systems;
    if reference { systems.pop(); }
    if reference {
        let mut session = Session::new(&source)?;
        session.root(&root, 0, false, meter())?.map_err(|error| format!("开局失败：{error:?}"))?;
        return measure(frames, || session.step(&systems, vec![], meter())?.map(|_| ()).map_err(|error| format!("帧故障：{error:?}")));
    }
    let mut vm = code.simulation();
    vm.root::<true>(&root, meter())?.map_err(|error| format!("开局失败：{error:?}"))?;
    measure(frames, || vm.step::<true>(&systems, vec![], meter())?.map(|_| ()).map_err(|error| format!("帧故障：{error:?}")))?;
    println!("实体 {}", vm.entities().len());
    Ok(())
}

fn measure(frames: usize, mut step: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    let mut samples = vec![];
    for frame in 0..frames {
        let start = Instant::now();
        step()?;
        if frame >= 60 {
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    samples.sort_by(f64::total_cmp);
    if samples.is_empty() { return Err("缺少预热后的帧".into()); }
    println!("稳态 {} 帧，中位数 {:.6} ms/帧；P10 {:.6}；P90 {:.6}", samples.len(), (samples[(samples.len()-1)/2]+samples[samples.len()/2])/2., samples[samples.len()/10], samples[samples.len()*9/10]);
    Ok(())
}
