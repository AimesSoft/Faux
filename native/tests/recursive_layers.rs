//! 外层任务与末端函数保持原生。中间的递归每层经 next 进入原函数体。
use faux::SourceFile;
use faux_exec::model::Fault;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use faux_vm::count;
use serde_json::json;

const BASE: &str = r#"
module layers : sim
var stage:i32 = 0
var result:i32 = 0
var divisor:i32 = 0
fn allow() { divisor = 1 }
fn finish(seed:i32)->i32 { stage += 100; seed / divisor }
fn dive(n:i32, seed:i32)->i32 {
    if n == 0 {
        stage = seed
        yield
        stage += 1
        yield
        return finish(seed)
    }
    let value = dive(n - 1, seed)
    value + n
}
task launch(n:i32, seed:i32) {
    let saved = seed * 3
    let value = dive(n, seed)
    result = saved + value
}
"#;

const WRAP: &str = r#"
module augment : sim
patch track on layers.dive {
    around(n, seed) {
        let saved = n + seed * 2
        let value = next(n, seed + 1)
        value + saved
    }
}
"#;

fn activations(live: &Instance, levels: usize) -> Vec<u64> {
    // 每次普通调用新建激活；其中的包裹层和 next 共享同一个激活号。
    let blockers = live.blockers();
    assert_eq!(blockers.len(), 1);
    let mut path = blockers[0]
        .split(" → ")
        .filter_map(|part| part.strip_prefix("layers::"));
    let caller = path.next().unwrap().strip_prefix("launch#").unwrap();
    let mut ids = vec![caller.parse().unwrap()];
    for _ in 0..levels {
        let outer = path.next().unwrap().strip_prefix("dive#").unwrap();
        let inner = path.next().unwrap().strip_prefix("dive#layer1#").unwrap();
        assert_eq!(outer, inner);
        ids.push(outer.parse().unwrap());
    }
    assert!(path.next().is_none());
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        ids.len()
    );
    ids
}

fn check_counts(delta: Option<Profile>, levels: u64, stats: count::Stats) {
    if !count::ENABLED {
        return;
    }
    let machine = (stats.aot_to_jit, stats.jit_to_aot);
    let interpreted = (stats.native_to_vm, stats.vm_to_native);
    // 首次跨入包裹层一次，末端原生调用因失败重试共两次。跨段恢复不计为新调用。
    match delta {
        None => {
            assert_eq!((machine, interpreted), ((0, 0), (0, 0)));
            assert!(stats.bridges.is_empty() && stats.jit_regions.is_empty());
            assert_eq!(stats.ops, 0);
        }
        Some(Profile::Interpreter) => {
            assert_eq!((machine, interpreted), ((0, 0), (1, 2)));
            assert!(stats.jit_regions.is_empty());
            assert_eq!(stats.regions.len(), 2);
            assert!(stats.regions["layers::dive"] > 0 && stats.regions["layers::dive#layer1"] > 0);
        }
        Some(Profile::Jit) => {
            assert_eq!((machine, interpreted), ((1, 2), (0, 0)));
            assert_eq!(stats.ops, 0);
            let outer = &stats.jit_regions["layers::dive"];
            let inner = &stats.jit_regions["layers::dive#layer1"];
            assert_eq!((outer.calls, outer.resumes), (levels, 0));
            assert_eq!((inner.calls, inner.resumes), (levels, 3));
        }
    }
}

#[test]
fn recursive_next_suspends_twice_retries_and_returns_to_aot() {
    let base = Release::compile(&[SourceFile {
        path: "layers.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let wrapped = base.edit(&json!([{"add":WRAP}])).unwrap();
    let (depth, seed) = (512, 7);
    let levels = depth as usize + 1;
    let args = [json!(depth), json!(seed)];
    let deepest = seed + depth + 1;
    let expected = seed * 3
        + deepest
        + (0..=depth)
            .map(|i| {
                let n = depth - i;
                n + (n + (seed + i) * 2)
            })
            .sum::<i32>();

    let mut reference = wrapped.instantiate().unwrap();
    assert_eq!(reference.work("layers::launch", &args), Ok(None));
    assert_eq!(reference.value("layers::stage"), Some(json!(deepest)));
    reference.drain_once().unwrap();
    let err = reference.drain_once().unwrap_err();
    assert!(matches!(&err, Error::Fault(f) if f.kind == Fault::DivideZero));
    assert_eq!(reference.value("layers::stage"), Some(json!(deepest + 1)));
    reference.invoke("layers::allow", &[]).unwrap();
    reference.drain_once().unwrap();
    assert_eq!(reference.value("layers::stage"), Some(json!(deepest + 101)));
    assert_eq!(reference.value("layers::result"), Some(json!(expected)));

    let dir = std::env::temp_dir().join(format!("faux-recursive-layers-{}", std::process::id()));
    for delta in [None, Some(Profile::Interpreter), Some(Profile::Jit)] {
        let initial = if delta.is_some() { &base } else { &wrapped };
        let executable = Executable::build_program(
            initial.clone(),
            Default::default(),
            &dir,
            delta.unwrap_or(Profile::Jit),
        )
        .unwrap();
        let mut live = Instance::new(executable).unwrap();
        if delta.is_some() {
            let plan = live.prepare(wrapped.clone(), Default::default()).unwrap();
            live.adopt(plan).unwrap();
        }
        let report = live.executable().report();
        assert!(report.aot.contains("layers::launch"), "{:?}", report.aot);
        assert!(report.aot.contains("layers::finish"));
        if delta != Some(Profile::Interpreter) {
            assert!(report.bytecode.is_empty());
        }
        if delta.is_none() {
            assert!(report.compiled.is_empty() && report.reused_jit.is_empty());
        }
        count::start();
        assert_eq!(live.work("layers::launch", &args), Ok(None));
        assert_eq!(live.snapshot().resources["layers::stage"], deepest);
        let stack = activations(&live, levels);
        let undo = delta.map(|_| live.prepare(base.clone(), Default::default()).unwrap());
        if let Some(plan) = &undo {
            assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
        }
        assert_eq!(live.advance(), Ok(1));
        assert_eq!(live.snapshot().resources["layers::stage"], deepest + 1);
        assert_eq!(activations(&live, levels), stack);
        assert_eq!(live.advance().unwrap_err(), err);
        assert_eq!(live.snapshot().resources["layers::stage"], deepest + 1);
        assert_eq!(live.snapshot().resources["layers::result"], 0);
        assert_eq!(activations(&live, levels), stack);
        if let Some(plan) = &undo {
            assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
        }
        live.invoke("layers::allow", &[]).unwrap();
        assert_eq!(live.advance(), Ok(1));
        assert_eq!(live.snapshot().resources["layers::stage"], deepest + 101);
        assert_eq!(live.snapshot().resources["layers::result"], expected);
        assert!(live.blockers().is_empty());
        check_counts(delta, levels as u64, count::take());
        if let Some(plan) = undo {
            live.adopt(plan).unwrap();
            assert_eq!(live.snapshot().resources["layers::result"], expected);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
