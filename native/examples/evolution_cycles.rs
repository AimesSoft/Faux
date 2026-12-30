//! 在独立进程重复采用、取消和回退。统计活动引用，不在进程内保留归档。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{evolution::Error, release::Release};
use serde_json::json;
use std::{env, fs, path::Path};

fn memory() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

fn exercise(cache: &Path, profile: Profile, cycles: u64) -> Result<(), String> {
    let base = Release::compile(&[SourceFile {
        path: "base.fox".into(),
        is_mod: false,
        text: "module stats : sim
var total:i32 = 0
fn stride()->i32 { 1 }
fn record()->i32 { total += stride(); total }"
            .into(),
    }])?;
    let exe = Executable::build_program(base.clone(), Default::default(), cache, profile)?;
    let mut online = Instance::new(exe).unwrap();
    let total = online.handle("stats::total", &[]).unwrap();
    let mut value = 0;
    let mut archive_bytes = 0;
    let mut high = memory();
    for cycle in 1..=cycles {
        let step = cycle % 7 + 1;
        let edit = format!(
            "module edit{cycle} : sim\npatch stride on stats.stride {{ replace() {{ {step} }} }}"
        );
        let next = base.edit(&json!([{"add": edit}]))?;
        archive_bytes += next.encode()?.len();
        online
            .adopt(online.prepare(next, Default::default()).unwrap())
            .unwrap();
        let watch = online.watch();
        let pin = online.pin(format!("inspector {cycle}"));
        assert_eq!(watch.live_batches(), usize::from(profile == Profile::Jit));
        let pending = online.prepare(base.clone(), Default::default()).unwrap();
        let op = online
            .begin("input")
            .unwrap()
            .child("decode")
            .unwrap()
            .submit("stats::record")
            .unwrap();
        assert!(matches!(online.adopt(&pending), Err(Error::Blocked(_))));
        assert!(op.cancel(op.id()).is_some());
        assert!(op.complete(op.id()).is_none());
        assert!(online.blockers().is_empty());
        value += step;
        assert_eq!(online.invoke("stats::record", &[])?, value);
        let transient = online.handle("stats::total", &[]).unwrap();
        online.adopt(pending).unwrap();
        assert_eq!(online.generation(), cycle * 2);
        assert_eq!(online.resolve(&total).unwrap(), value);
        assert_eq!(online.resolve(&transient), online.resolve(&total));
        assert!(watch.alive());
        assert_eq!(online.pins().len(), 1);
        high = high.max(memory());
        drop(transient);
        drop(pin);
        assert!(!watch.alive());
        assert_eq!(watch.live_batches(), 0);
        assert!(online.pins().is_empty());
        assert_eq!(online.current_release().version(), base.version());
        if cycle.is_power_of_two() || cycle == cycles {
            println!(
                "{}",
                json!({"profile":profile,"cycles":cycle,"generation":online.generation(),
                "result":value,"version":base.version(),"pinned":online.pins().len(),
                "retired_batches":watch.live_batches(),"old_program":watch.alive(),
                "callbacks":online.blockers().len(),"rss_kib":memory(),
                "peak_sample_kib":high,"cumulative_archive_bytes":archive_bytes})
            );
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let profile = match env::args().nth(1).as_deref() {
        Some("interpreter") => Profile::Interpreter,
        Some("jit") => Profile::Jit,
        _ => return Err("evolution_cycles interpreter|jit [cycles]".into()),
    };
    let cycles = env::args()
        .nth(2)
        .map_or(Ok(128), |v| v.parse::<u64>())
        .map_err(|e| e.to_string())?;
    let cache = env::temp_dir().join(format!("faux-cycles-{}", std::process::id()));
    fs::create_dir(&cache).map_err(|e| e.to_string())?;
    let result = exercise(&cache, profile, cycles);
    fs::remove_dir_all(&cache).map_err(|e| e.to_string())?;
    result
}
