use faux_exec::reference::{FrameMeter, Session};
use std::time::Instant;
mod support;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("缺执行形路径")?;
    let root = args.next().ok_or("缺开局入口")?;
    let frames: usize = args
        .next()
        .ok_or("缺帧数")?
        .parse()
        .map_err(|_| "帧数不合法")?;
    let mut systems: Vec<_> = args.collect();
    let (mut scripted, mut rust) = (false, false);
    while let Some(flag) = systems.last() {
        match flag.as_str() {
            "--script" => scripted = true,
            "--rust" => rust = true,
            _ => break,
        }
        systems.pop();
    }
    let (source, inputs, warmup) = support::load(&path, frames, scripted)?;
    let code = faux_vm::compile(&source)?;
    #[cfg(feature = "portable")]
    let code = {
        let mut code = code;
        if rust { code.disable_portable(); }
        code
    };
    #[cfg(not(feature = "portable"))]
    let _ = rust;
    let meter = || FrameMeter {
        budget: source.config.budget,
        fuel: source.config.fuel,
    };
    let start = Instant::now();
    let mut vm = code.simulation();
    vm.root::<true>(&root, meter())?
        .map_err(|error| format!("快版开局失败：{error:?}"))?;
    let vm_setup = start.elapsed();
    let start = Instant::now();
    let mut reference = Session::new(&source)?;
    reference
        .root(&root, 0, false, meter())?
        .map_err(|error| format!("参考开局失败：{error:?}"))?;
    println!("开局：快版 {:.3} ms，exec {:.3} ms", vm_setup.as_secs_f64() * 1000., start.elapsed().as_secs_f64() * 1000.);
    assert_eq!(
        vm.entities(),
        reference.world.entity_snapshot(),
        "开局实体不一致"
    );
    let mut samples = vec![];
    let mut reference_samples = vec![];
    for (frame, input) in inputs.into_iter().enumerate() {
        let reference_input = input.clone();
        let start = Instant::now();
        let actual = vm.step::<true>(&systems, input, meter())?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if frame >= warmup {
            samples.push(elapsed);
        }
        let start = Instant::now();
        let expected = reference.step(&systems, reference_input, meter())?;
        if frame >= warmup {
            reference_samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        match (actual, expected) {
            (Ok(actual), Ok(expected)) => assert_eq!(actual, expected, "第 {frame} 帧段数不一致"),
            (Err(actual), Err(expected)) => {
                assert_eq!(
                    (actual.kind, actual.frame, actual.segment, actual.site),
                    (
                        expected.kind,
                        expected.frame,
                        expected.segment,
                        expected.site
                    )
                );
                return Err(format!("第 {frame} 帧两端故障一致"));
            }
            (actual, expected) => {
                return Err(format!(
                    "第 {frame} 帧结果不一致：{actual:?} / {expected:?}"
                ));
            }
        }
        if vm.entities() != reference.world.entity_snapshot() {
            let actual = vm.entities();
            let expected = reference.world.entity_snapshot();
            let id = actual
                .keys()
                .chain(expected.keys())
                .find(|id| actual.get(id) != expected.get(id))
                .unwrap();
            return Err(format!(
                "第 {frame} 帧实体 {id} 不一致：{:?} / {:?}",
                actual.get(id),
                expected.get(id)
            ));
        }
        for (key, actual) in vm.resources() {
            let expected = reference
                .world
                .read(&faux_exec::model::Place {
                    root: faux_exec::model::Root::Resource(key.clone()),
                    path: vec![],
                })
                .unwrap();
            assert_eq!(actual, expected, "第 {frame} 帧资源 {key} 不一致");
        }
        assert_eq!(vm.events(), reference.events, "第 {frame} 帧事件不一致");
        assert_eq!(
            vm.task_count(),
            reference.task_count(),
            "第 {frame} 帧任务数不一致"
        );
        assert_eq!(vm.output, reference.output, "第 {frame} 帧输出不一致");
        assert_eq!(vm.log, reference.log, "第 {frame} 帧存档日志不一致");
        if (frame + 1) % 100 == 0 {
            eprintln!("已验证 {} 帧", frame + 1);
        }
    }
    samples.sort_by(f64::total_cmp);
    reference_samples.sort_by(f64::total_cmp);
    println!(
        "一致：{frames}/{frames}；稳态中位数：快版 {:?} ms，参考 {:?} ms",
        samples.get(samples.len() / 2),
        reference_samples.get(reference_samples.len() / 2)
    );
    println!("生成段（进入次数、操作数）{:?}", vm.portable_stats());
    println!("整函数入口 {}", vm.whole_entries());
    if !samples.is_empty() {
        println!("稳态 {} 帧；快版均值 {:.6} ms，exec 均值 {:.6} ms", samples.len(),
            samples.iter().sum::<f64>() / samples.len() as f64,
            reference_samples.iter().sum::<f64>() / reference_samples.len() as f64);
    }
    Ok(())
}
