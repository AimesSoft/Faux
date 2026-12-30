//! 迁移时只保留实际存在的信息。两条不同历史给出相同旧状态。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::Release,
};
use serde_json::{Value, json};
use std::rc::Rc;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const OLD: &str = "stream::total";
const NEW: &str = "stream::history";
const INGEST: &str = "stream::ingest";
const QUERY: &str = "stream::twice_median";

pub fn verify() -> Result<()> {
    let files = faux::library::complete(vec![SourceFile {
        path: "totals.fox".into(),
        text: include_str!("../../examples/evolving/totals.fox").into(),
        is_mod: false,
    }]);
    let original = Release::compile(&files)?;
    let base = Release::decode(&original.encode()?)?;
    let change = base.change(&json!([
        {"remove":"stream"},
        {"add":include_str!("../../examples/evolving/history.fox"),"path":"history.fox"}
    ]))?;
    let next = base.derive(&change)?;
    assert_eq!(base.hosts(), base.modules().len());
    assert_eq!(next.hosts(), base.hosts());
    assert_eq!(next.modules().last().unwrap().pkg, "stream");
    let revision = Revision::from_release(&next)?;
    let cache = std::env::temp_dir().join(format!("faux-history-{}", std::process::id()));
    let compile = |release: Release, mode| {
        Executable::build_program(release, Default::default(), &cache, mode)
    };
    let full = Rc::new(compile(next.clone(), Profile::Interpreter)?);
    assert!(full.report().bytecode.is_empty() && full.report().compiled.is_empty());
    for profile in [Profile::Interpreter, Profile::Jit] {
        let initial = Rc::new(compile(base.clone(), profile)?);
        assert!(initial.report().bytecode.is_empty() && initial.report().compiled.is_empty());
        for input in [[1, 3, 3], [0, 2, 5]] {
            let mut live = Instance::shared(initial.clone())?;
            let mut reference = base.instantiate()?;
            for n in input {
                assert_eq!(
                    live.invoke(INGEST, &[json!(n)])?,
                    reference.invoke(INGEST, &[json!(n)])?
                );
            }
            assert_eq!(live.snapshot().resources[OLD], 7);
            // 旧累计值没有样本序列。自动迁移和直接改名都必须被拒绝。
            for migration in [
                Migration::default(),
                Migration::default().relocate(OLD, NEW),
            ] {
                let plan = live.prepare(next.clone(), migration.clone())?;
                let oracle = reference.prepare_change(&base, &change, &revision, migration)?;
                assert!(matches!(live.adopt(plan), Err(Error::Blocked(_))));
                assert!(matches!(reference.adopt(&oracle), Err(Error::Blocked(_))));
                assert_eq!(live.generation(), 0);
                assert_eq!(live.snapshot().resources[OLD], 7);
            }
            let migration = Migration::default().convert(OLD, NEW, "stream::start_window");
            let plan = live.prepare(next.clone(), migration.clone())?;
            let oracle = reference.prepare_change(&base, &change, &revision, migration)?;
            let report = plan.report();
            for entry in [INGEST, QUERY, "stream::start_window"] {
                match profile {
                    Profile::Interpreter => {
                        assert!(report.bytecode.contains_key(entry) && report.compiled.is_empty());
                    }
                    Profile::Jit => {
                        assert!(report.bytecode.is_empty());
                        assert!(
                            report.compiled.contains(entry) || report.reused_jit.contains(entry)
                        );
                    }
                }
            }
            live.adopt(plan)?;
            reference.adopt(&oracle)?;
            assert_eq!(
                live.snapshot().resources[NEW],
                json!({"total":7,"samples":[]})
            );
            assert_eq!(live.generation(), 1);
            // 全量原生对照从同一份换版后的检查点继续，不重演旧输入。
            let mut rebuilt = Instance::restore(full.clone(), live.checkpoint()?)?;
            let mut invoke = |name: &str, args: &[Value]| -> Result<Value> {
                let expected = reference.invoke(name, args)?;
                let observed = live.invoke(name, args)?;
                assert_eq!(observed, expected);
                assert_eq!(rebuilt.invoke(name, args)?, expected);
                assert_eq!(live.snapshot().resources, rebuilt.snapshot().resources);
                assert_eq!(
                    reference.value(NEW).as_ref(),
                    Some(&live.snapshot().resources[NEW])
                );
                Ok(observed)
            };
            assert_eq!(invoke(QUERY, &[])?, json!({"none":{}}));
            for (value, sum, twice) in [(11, 18, 22), (-5, 13, 6), (1, 14, 2), (4, 18, 5)] {
                assert_eq!(invoke(INGEST, &[json!(value)])?, sum);
                assert_eq!(invoke(QUERY, &[])?, json!({"some":twice}));
            }
            assert_eq!(
                live.snapshot().resources[NEW],
                json!({"total":18,"samples":[11,-5,1,4]})
            );
            println!(
                "{profile:?}  旧输入 {input:?}  累计值 7 → 18  新窗口中位数 无 → 11 → 3 → 1 → 2.5"
            );
        }
    }
    drop(full);
    std::fs::remove_dir_all(cache)?;
    Ok(())
}

fn main() -> Result<()> {
    verify()
}
