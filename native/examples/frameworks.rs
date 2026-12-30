//! 同一组普通函数分别由预编译程序和参考实例执行。宿主决定何时接收消息和重建界面。
#[path = "../../examples/evolving/host.rs"]
mod host;

use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Hold, Instance as Reference, Migration},
    release::Release,
};
use host::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};

struct Pair {
    reference: Reference<'static>,
    native: Instance,
}

impl Pair {
    fn open(base: Release, profile: Profile, label: &str) -> Result<Self> {
        assert!(base.modules().iter().all(|m| m.pkg != "std.game"));
        let reference = base.instantiate()?;
        let cache =
            std::env::temp_dir().join(format!("faux-{label}-{profile:?}-{}", std::process::id()));
        let exe = Executable::build_program(base, Default::default(), &cache, profile)?;
        let report = exe.report();
        assert!(report.compiled.is_empty() && report.bytecode.is_empty());
        assert_eq!(report.aot.len(), exe.loaded().program.regions.len());
        assert!(exe.loaded().systems().is_empty() && exe.loaded().views().is_empty());
        assert!(!exe.loaded().program.config.layouts.contains_key("entity"));
        let native = Instance::new(exe)?;
        // 后续修改只使用装载的发布物和作者的新模块。
        #[cfg(unix)]
        std::fs::remove_dir_all(cache)?;
        let pair = Self { reference, native };
        pair.compare();
        Ok(pair)
    }

    fn compare(&self) {
        let live = &self.native;
        assert_eq!(live.generation(), self.reference.generation());
        assert_eq!(
            live.current_release().modules(),
            self.reference.revision().modules()
        );
        let snapshot = live.snapshot();
        let roots = &self.reference.revision().loaded().program.config.resources;
        assert!(roots.keys().eq(snapshot.resources.keys()));
        for name in roots.keys() {
            assert_eq!(
                self.reference.value(name).as_ref(),
                snapshot.resources.get(name),
                "{name}"
            );
        }
        assert!(snapshot.entities.is_empty());
    }

    fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value> {
        let expected = self.reference.invoke(entry, args)?;
        faux_vm::count::start();
        let result = self.native.invoke(entry, args);
        let counters = faux_vm::count::take();
        let result = result?;
        if self.native.executable().report().bytecode.is_empty() {
            assert_eq!(counters.ops, 0, "{entry}");
        }
        assert_eq!(result, expected, "{entry}");
        self.compare();
        Ok(result)
    }

    // 一次请求已接纳时先验证阻塞，处理该请求后复用相同的计划。
    fn publish(
        &mut self,
        edit: faux::SourceFile,
        pending: Option<(&str, &[Value])>,
    ) -> Result<Option<Value>> {
        let held = pending.map(|(name, _)| {
            (
                self.reference.hold(Hold::Callback, name),
                self.native.hold(Hold::Callback, name),
            )
        });
        let next = host::extend(self.native.current_release(), edit)?;
        let revision = self.reference.revision().derive_release(&next)?;
        let reference = self.reference.prepare(&revision)?;
        let plan = self.native.prepare(next, Migration::default())?;
        let report = plan.report();
        assert_ne!(report.version, self.native.executable().report().version);
        // 多个面板可同时使用同一镜像。每个增量区域要么新编译，要么
        // 已由仍在运行的面板编译并通过本次选版检查。
        let delta = revision.loaded().program.regions.keys()
            .filter(|name| !report.aot.contains(*name))
            .collect::<BTreeSet<_>>();
        assert!(!delta.is_empty());
        match report.profile {
            Profile::Interpreter => {
                assert!(report.compiled.is_empty() && report.reused_jit.is_empty());
                assert_eq!(delta, report.bytecode.keys().collect());
            }
            Profile::Jit => {
                assert!(report.bytecode.is_empty());
                assert!(report.compiled.is_disjoint(&report.reused_jit));
                assert!(report.reused_jit.iter().eq(report.reused_from.keys()));
                assert_eq!(delta, report.compiled.union(&report.reused_jit).collect());
            }
        }
        let response = if let Some((name, args)) = pending {
            let refused = self.native.adopt(&plan);
            assert!(matches!(refused, Err(Error::Blocked(_))));
            assert_eq!(self.reference.adopt(&reference), refused);
            self.compare();
            Some(self.invoke(name, args)?)
        } else {
            None
        };
        drop(held);
        self.reference.adopt(&reference)?;
        self.native.adopt(plan)?;
        self.compare();
        Ok(response)
    }
}

pub fn service(profile: Profile) -> Result<()> {
    let (base, a, b) = host::service()?;
    let mut worker = Pair::open(base, profile, "service")?;
    let (mut sender, receiver) = host::connection()?;
    let mut lines = BufReader::new(receiver).lines();
    sender.write_all(b"one\ntwo\ntwo\n")?;
    let mut read = || lines.next().expect("连接意外结束").map(Value::String);
    let entry = "service::receive";
    let first = worker.publish(a, Some((entry, &[read()?])))?.unwrap();
    let second = worker.invoke(entry, &[read()?])?;
    worker.publish(b, None)?;
    let third = worker.invoke(entry, &[read()?])?;
    assert_eq!(json!([first, second, third]), json!([1, 3, 8]));
    assert_eq!(worker.invoke("rule::weight", &[json!(1)])?, 2);
    println!("{profile:?} 同一连接累计值 {first} → {second} → {third}");
    Ok(())
}

pub fn panel(profile: Profile) -> Result<()> {
    let (base, a, b) = host::panel()?;
    let mut ui = Pair::open(base, profile, "panel")?;
    let state = |ui: &Pair| ui.native.snapshot().resources["panel::panel"].clone();
    let rebuild = |ui: &mut Pair| ui.invoke("panel::rebuild", &[json!(ui.native.generation())]);
    rebuild(&mut ui)?;
    assert_eq!(ui.invoke("panel::click", &[json!(0), json!(10)])?, true);
    ui.invoke("panel::edit", &[json!("still here")])?;
    ui.publish(a, None)?;
    let pending = state(&ui);
    assert_eq!(pending["width"], 240);
    assert_eq!(pending["children"].as_array().unwrap().len(), 2);
    rebuild(&mut ui)?;
    let before = state(&ui);
    let old = before["children"][1]["id"].clone();
    assert_eq!(before["children"][2]["id"], 30);
    ui.invoke("panel::drag", std::slice::from_ref(&old))?;
    ui.publish(b, None)?;
    rebuild(&mut ui)?;
    let after = state(&ui);
    assert_eq!(after["dragging"], 0);
    assert_eq!(after["input"], "still here");
    assert_eq!(after["children"][1]["id"], 30);
    for (generation, target) in [(1, old.clone()), (1, json!(30)), (2, old)] {
        assert_eq!(
            ui.invoke("panel::click", &[json!(generation), target])?,
            false
        );
    }
    assert_eq!(state(&ui)["selected"], 10);
    assert_eq!(ui.invoke("panel::click", &[json!(2), json!(30)])?, true);
    println!(
        "{profile:?} 组件 {}，选中 {}，旧拖拽已取消",
        after["children"],
        state(&ui)["selected"]
    );
    Ok(())
}

impl host::Panel for Pair {
    fn generation(&self) -> u64 {
        self.native.generation()
    }

    fn state(&self) -> Value {
        self.native.snapshot().resources["panel::panel"].clone()
    }

    fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value> {
        Pair::invoke(self, entry, args)
    }

    fn install(&mut self, edit: faux::SourceFile) -> Result<()> {
        self.publish(edit, None)?;
        Ok(())
    }
}

pub fn delayed_panel(profile: Profile) -> Result<()> {
    let (base, inspector, compact) = host::panel()?;
    let mut ui = Pair::open(base, profile, "delayed-panel")?;
    host::delayed_panel(&mut ui, inspector, compact)
}

fn main() -> Result<()> {
    for profile in [Profile::Interpreter, Profile::Jit] {
        service(profile)?;
        panel(profile)?;
        delayed_panel(profile)?;
    }
    Ok(())
}

#[test]
fn publishing_a_panel_while_another_host_holds_the_same_jit_batch() -> Result<()> {
    let (base, inspector, compact) = host::panel()?;
    let mut first = Pair::open(base.clone(), Profile::Jit, "first-host")?;
    let mut second = Pair::open(base, Profile::Jit, "second-host")?;
    for edit in [inspector, compact] {
        first.publish(edit.clone(), None)?;
        second.publish(edit, None)?;
        let report = second.native.executable().report();
        assert!(report.compiled.is_empty());
        assert!(!report.reused_jit.is_empty());
        assert_eq!(report.compile_ns, 0);
    }
    Ok(())
}
