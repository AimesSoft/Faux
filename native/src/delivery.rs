//! 两种交付策略共用静态候选、事实校验与调用表。平台只决定缺口的实现。
mod live;
pub use live::Preparation;
pub use live::{Checkpoint, Continuation, Handle, Instance, Pin, Plan, Trial, Watch, Work};
mod package;
use crate::{
    aot::{AotSession, compile_image, infer_domains, interpreter_code},
    bundle::StaticBundle,
    jit::Machine,
    program::{
        Image, lower_delta,
        publication::call_entry,
        run::{Library, MixedTable, bridge_failures},
    },
    selection::Rejection,
};
use faux_exec::abi::{Binding, Fact, Names, Premise, SessionPlan, Version};
use faux_pipeline::{
    ExecutionLimits, Loaded, Script,
    premises::Flavor,
    release::{Change, Release},
};
use faux_vm::{Code, ExternHandler};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Profile {
    Jit,
    Interpreter,
}

impl Default for Profile {
    fn default() -> Self {
        // 没有明确启用运行时代码生成的平台（含游戏主机）使用解释策略。
        if cfg!(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows",
            target_os = "android"
        )) {
            Self::Jit
        } else {
            Self::Interpreter
        }
    }
}

/// 报告记录本次准备的实际增量。执行量由运行计数器另测。
#[derive(Serialize)]
pub struct Report {
    pub version: String,
    /// 当前定义与执行配置的共同身份，两种策略相同。
    pub execution_id: String,
    pub profile: Profile,
    pub aot: BTreeSet<String>,
    pub compiled: BTreeSet<String>,
    pub reused_jit: BTreeSet<String>,
    pub bytecode: Names<usize>,
    pub rejected: Vec<Rejection>,
    pub compile_ns: u128,
    pub prepare_ns: u128,
}

struct Baseline {
    catalog: StaticBundle,
    library: Rc<Library>,
    path: Option<PathBuf>,
    release: Release,
    limits: ExecutionLimits,
    depth: u64,
}

struct Compiled {
    index: usize,
    version: Version,
    machine: Rc<Machine>,
}

/// 可在多个独立实例上使用，既有实例不会因准备另一个版本而变更。
pub struct Executable {
    base: Rc<Baseline>,
    release: Release,
    loaded: std::sync::Arc<Loaded>,
    image: Image,
    library: Rc<Library>,
    code: Code,
    generated: Names<Compiled>,
    report: Report,
}

impl Executable {
    /// 构建机入口。直接装载预编译镜像时不需要 clang 或 LLVM。
    pub fn build(
        release: Release,
        script: Script,
        cache: &Path,
        profile: Profile,
    ) -> Result<Self, String> {
        Self::build_with(release, (&script).into(), script.depth, cache, profile)
    }

    /// 普通应用不依赖事件循环或帧脚本。所有普通函数均可成为外部工作入口。
    pub fn build_program(
        release: Release,
        limits: ExecutionLimits,
        cache: &Path,
        profile: Profile,
    ) -> Result<Self, String> {
        Self::build_with(release, limits, 1024, cache, profile)
    }

    fn build_with(
        release: Release,
        limits: ExecutionLimits,
        depth: u64,
        cache: &Path,
        profile: Profile,
    ) -> Result<Self, String> {
        let loaded = release.load_program(limits)?;
        let domains = infer_domains(&loaded);
        let (catalog, mut image) = StaticBundle::build(&loaded, None, &domains)?;
        let symbol = package::binding(&release, limits, depth, &catalog)?;
        let linkage = if cfg!(windows) { "dllexport " } else { "" };
        image.ll.push_str(&format!(
            "\ndefine {linkage}void @{symbol}() {{ ret void }}\n"
        ));
        let artifact = compile_image(&image, cache, &catalog.indices(), true)?;
        package::verify(&artifact.library, &symbol)?;
        let base = Rc::new(Baseline {
            catalog,
            library: artifact.library,
            path: Some(artifact.path),
            release: release.clone(),
            limits,
            depth,
        });
        Self::select(base, release, loaded, profile, None)
    }

    /// 静态链接入口。调用方提供与目录同源、进程生命周期内有效的宿主函数表。
    ///
    /// # Safety
    /// 目录、库和基础版本必须是同一次可信构建的输出。
    pub unsafe fn linked(
        release: Release,
        script: Script,
        catalog: StaticBundle,
        library: Library,
    ) -> Result<Self, String> {
        let limits = (&script).into();
        let depth = script.depth;
        let loaded = release.load_program(limits)?;
        let base = Rc::new(Baseline {
            catalog,
            library: Rc::new(library),
            path: None,
            release: release.clone(),
            limits,
            depth,
        });
        Self::select(base, release, loaded, Profile::Interpreter, None)
    }

    pub fn derive(&self, change: &Change) -> Result<Self, String> {
        self.prepare(self.release.derive(change)?)
    }

    pub fn prepare(&self, release: Release) -> Result<Self, String> {
        let loaded = release.load_program(self.base.limits)?;
        Self::select(
            self.base.clone(),
            release,
            loaded,
            self.report.profile,
            Some(self),
        )
    }

    fn select(
        base: Rc<Baseline>,
        release: Release,
        loaded: Loaded,
        profile: Profile,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        let selection = Selection::new(&base, profile, previous);
        let selected = selection.compute(&release, loaded)?;
        Self::link(base, release, previous, selected)
    }

    fn link(
        base: Rc<Baseline>,
        release: Release,
        previous: Option<&Self>,
        selected: Selected,
    ) -> Result<Self, String> {
        let start = Instant::now();
        let Selected {
            loaded,
            image,
            batch,
            generated: entries,
            mut report,
        } = selected;
        let batch = batch.map(|b| b.activate());
        let mut generated = Names::new();
        for (name, (index, version)) in entries {
            let machine = if report.reused_jit.contains(&name) {
                &previous
                    .and_then(|p| p.generated.get(&name))
                    .ok_or("缺少复用的 JIT 批次")?
                    .machine
            } else {
                batch.as_ref().ok_or("缺少新生成的 JIT 批次")?
            };
            generated.insert(
                name,
                Compiled {
                    index,
                    version,
                    machine: machine.clone(),
                },
            );
        }
        let library = Library::overlay(
            base.library.clone(),
            generated
                .values()
                .map(|v| (v.version.symbol.clone(), v.machine.clone()))
                .collect(),
        );
        let code = interpreter_code(&loaded.program, &image, loaded.backend_plan().unwrap())?;
        report.bytecode = code
            .bytecode_entries()
            .map(|(name, n)| (name.to_owned(), n))
            .collect();
        if report.profile == Profile::Jit && !report.bytecode.is_empty() {
            return Err("JIT 发布仍有未实现入口".into());
        }
        let mut executable = Self {
            base,
            release,
            loaded: std::sync::Arc::new(loaded),
            image,
            library,
            code,
            generated,
            report,
        };
        // 验证动态符号、双向参数和位置窗口、调用槽以及恢复点，失败不能污染旧入口。
        drop(executable.session(None)?);
        executable.report.prepare_ns += start.elapsed().as_nanos();
        Ok(executable)
    }

    pub fn release(&self) -> &Release {
        &self.release
    }
    pub fn report(&self) -> &Report {
        &self.report
    }
    pub fn loaded(&self) -> &Loaded {
        &self.loaded
    }
    pub fn plan(&self) -> &SessionPlan {
        self.loaded.backend_plan().unwrap()
    }
    pub fn session(&self, handler: Option<ExternHandler>) -> Result<AotSession<'_>, String> {
        let table = MixedTable {
            program: &self.loaded.program,
            image: &self.image,
            library: self.library.clone(),
            sites: self.image.sites.clone().into(),
        };
        let mut session = unsafe { table.session(&self.code, self.plan()) }?;
        session.set_extern_handler(handler);
        Ok(AotSession::from_mixed(session))
    }
}

/// 工作线程只取得定义、候选清单与前提。机器码所有权和实例相关对象留在发布线程。
struct Selection {
    catalog: StaticBundle,
    original: String,
    limits: ExecutionLimits,
    depth: u64,
    profile: Profile,
    prior: Names<(usize, Version)>,
}

struct Selected {
    loaded: Loaded,
    image: Image,
    batch: Option<crate::jit::Batch>,
    generated: Names<(usize, Version)>,
    report: Report,
}

impl Selection {
    fn new(base: &Baseline, profile: Profile, previous: Option<&Executable>) -> Self {
        Self {
            catalog: base.catalog.clone(),
            original: base.release.version().into(),
            limits: base.limits,
            depth: base.depth,
            profile,
            prior: previous
                .into_iter()
                .flat_map(|p| p.generated.iter())
                .map(|(name, v)| (name.clone(), (v.index, v.version.clone())))
                .collect(),
        }
    }

    fn compute(self, release: &Release, mut loaded: Loaded) -> Result<Selected, String> {
        let start = Instant::now();
        let profile = self.profile;
        let domains = infer_domains(&loaded);
        let (mut image, rejected) =
            self.catalog
                .clone()
                .publish_with(&mut loaded, &domains, &Names::new())?;
        let todo: Vec<_> = loaded
            .backend_plan()
            .unwrap()
            .entries
            .iter()
            .filter_map(|(key, binding)| {
                matches!(binding, Binding::CheckedCode(_)).then(|| key.region.clone())
            })
            .collect();
        let mut report = Report {
            version: release.version().into(),
            execution_id: package::execution_id(&release, self.limits, self.depth),
            profile,
            aot: image.symbols.keys().cloned().collect(),
            compiled: BTreeSet::new(),
            reused_jit: BTreeSet::new(),
            bytecode: Names::new(),
            rejected,
            compile_ns: 0,
            prepare_ns: 0,
        };
        if release.version() == self.original && !todo.is_empty() {
            let roots: Vec<_> = loaded
                .systems()
                .iter()
                .chain(loaded.views())
                .cloned()
                .collect();
            let gaps = todo
                .iter()
                .map(|name| (name.clone(), "无有效候选".into()))
                .collect();
            let details =
                crate::program::publication::coverage_error(&loaded.program, &roots, &gaps);
            return Err(format!("基础发布物缺少 AOT 入口：{details}"));
        }
        let mut generated = Names::new();
        let mut batch = None;
        if profile == Profile::Jit && !todo.is_empty() {
            let failures = bridge_failures(&loaded.program, todo.iter());
            if !failures.is_empty() {
                return Err(format!("JIT 调用边界不匹配：{failures:?}"));
            }
            let premises = loaded.version_premises(Flavor::Open)?;
            let mut required = Vec::new();
            for name in &todo {
                let entry = call_entry(name, &domains);
                let mut requires: Vec<_> = premises[name]
                    .iter()
                    .map(|item| item.premise.clone())
                    .collect();
                // 增量代码把整数字面量嵌入指令。形状相同而常量不同的版本不能共享该入口。
                requires.push(Premise::new(
                    Fact::Region(name.clone()),
                    faux_exec::resume::region_schema(&loaded.program.regions[name]),
                ));
                if let Some(old) = self.prior.get(name).filter(|(_, version)| {
                    version.entry == entry
                        && version
                            .requires
                            .iter()
                            .map(|p| (&p.key, &p.expected))
                            .eq(requires.iter().map(|p| (&p.key, &p.expected)))
                }) {
                    report.reused_jit.insert(name.clone());
                    generated.insert(name.clone(), old.clone());
                } else {
                    required.push((name.clone(), entry, requires));
                }
            }
            if !required.is_empty() {
                let offset = self
                    .catalog
                    .indices()
                    .into_iter()
                    .chain(generated.values().map(|v| v.0))
                    .max()
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or("符号编号溢出")?;
                let roots: Vec<_> = required.iter().map(|(name, ..)| name.clone()).collect();
                let begin = Instant::now();
                let delta = lower_delta(&loaded.program, &roots, offset)?;
                let symbols = delta.symbols.clone();
                batch = Some(Machine::compile(delta)?);
                report.compile_ns = begin.elapsed().as_nanos();
                for (name, entry, requires) in required {
                    let index = symbols[&name];
                    let version = Version {
                        symbol: format!("region{index}"),
                        entry,
                        requires,
                        direct_edges: vec![],
                    };
                    report.compiled.insert(name.clone());
                    generated.insert(name, (index, version));
                }
            }
            let (selected, failures) =
                self.catalog
                    .publish_with(&mut loaded, &domains, &generated)?;
            image = selected;
            for name in &todo {
                if image.symbols.get(name) != Some(&generated[name].0) {
                    let symbol = &generated[name].1.symbol;
                    let facts = failures
                        .iter()
                        .filter(|r| &r.symbol == symbol)
                        .collect::<Vec<_>>();
                    return Err(format!("新机器码没有通过入口验证：{name} {facts:?}"));
                }
            }
        }
        report.prepare_ns = start.elapsed().as_nanos();
        Ok(Selected {
            loaded,
            image,
            batch,
            generated,
            report,
        })
    }
}
