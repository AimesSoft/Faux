//! 两种交付策略共用静态候选、事实校验与调用表。平台只决定缺口的实现。
mod live;
mod layouts;
pub use live::Preparation;
pub use live::{Checkpoint, Continuation, Handle, Instance, Pin, Plan, Trial, Watch, Work};
mod package;
pub use package::Publication;
mod revisions;
use crate::{
    aot::{AotSession, compile_image, infer_domains, interpreter_code},
    bundle::{SourceImage, StaticBundle},
    jit::{Generated, Machine},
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
    collections::{BTreeMap, BTreeSet},
    path::Path,
    rc::Rc,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

/// 静态交付不编入动态库装载器及 LLVM ORC。宿主可据此省略不可用的调用入口。
pub const DYNAMIC_LOADING: bool = !cfg!(faux_static_runtime);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Profile {
    Jit,
    Interpreter,
}

impl Default for Profile {
    fn default() -> Self {
        // 没有明确启用运行时代码生成的平台（含游戏主机）使用解释策略。
        if DYNAMIC_LOADING
            && crate::jit::llvm_target().is_some()
            && cfg!(any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows",
                target_os = "android"
            ))
        {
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
    #[serde(rename = "projectRevision", skip_serializing_if = "Option::is_none")]
    pub project_revision: Option<String>,
    /// 当前定义与执行配置的共同身份，两种策略相同。
    pub execution_id: String,
    pub profile: Profile,
    pub aot: BTreeSet<String>,
    /// 选中的区域实现，以及实际在其中展开的函数。这里没有运行次数。
    pub aot_inlines: Names<BTreeSet<String>>,
    #[serde(skip)]
    frames: Names<Vec<faux_mid::ir::InlineFrame>>,
    #[serde(skip)]
    hosted_layouts: Names<BTreeSet<String>>,
    pub compiled: BTreeSet<String>,
    pub reused_jit: BTreeSet<String>,
    /// 复用入口所在的机器码批次最初为哪一个程序生成。可能不是上一代。
    #[serde(skip_serializing_if = "Names::is_empty")]
    pub reused_from: Names<String>,
    pub bytecode: Names<usize>,
    pub rejected: Vec<Rejection>,
    pub baseline: String,
    /// 与初版相比发生变化的修订。路径只说明静态依赖，失效判据见 rejected。
    #[serde(skip_serializing_if = "Names::is_empty")]
    pub revisions: Names<serde_json::Value>,
    #[serde(skip_serializing_if = "Names::is_empty")]
    pub revision_paths: Names<Vec<Vec<String>>>,
    pub compile_ns: u128,
    pub prepare_ns: u128,
}

// 只共享已经物化的代码和入口前提。每个装载者独立校验本地镜像及目录，
// 在自己的线程上建立会话、调用表和宿主回调。执行普通调用时不查此表。
static JIT_POOLS: Mutex<BTreeMap<String, Weak<JitPool>>> = Mutex::new(BTreeMap::new());

#[derive(Default)]
struct JitPool {
    binding: Option<String>,
    live: Mutex<Vec<Weak<Machine>>>,
    next: Arc<AtomicUsize>,
}

impl JitPool {
    fn for_image(binding: String, profile: Profile) -> Arc<Self> {
        if profile != Profile::Jit {
            return Arc::default();
        }
        let mut pools = JIT_POOLS.lock().unwrap();
        if let Some(pool) = pools.get(&binding).and_then(Weak::upgrade) {
            return pool;
        }
        let pool = Arc::new(Self {
            binding: Some(binding.clone()),
            live: Mutex::default(),
            next: Arc::default()
        });
        pools.insert(binding, Arc::downgrade(&pool));
        pool
    }
}

impl Drop for JitPool {
    fn drop(&mut self) {
        if let Some(binding) = &self.binding {
            let mut pools = JIT_POOLS.lock().unwrap();
            // 最后一个强引用释放到取得锁之前，另一线程可能已为同一镜像建了新表。
            if pools.get(binding).is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self)) {
                pools.remove(binding);
            }
        }
    }
}

#[test]
fn releasing_the_last_image_removes_its_weak_index() {
    let indexed = |key: &str| JIT_POOLS.lock().unwrap().contains_key(key);
    let first = JitPool::for_image("one".into(), Profile::Jit);
    let second = JitPool::for_image("one".into(), Profile::Jit);
    assert!(Arc::ptr_eq(&first, &second));
    drop(first);
    for i in 0..128 {
        let key = format!("other{i}");
        let pool = JitPool::for_image(key.clone(), Profile::Jit);
        assert!(!Arc::ptr_eq(&pool, &second));
        assert!(indexed(&key));
        drop(pool);
        assert!(!indexed(&key));
    }
    let interpreter = JitPool::for_image("one".into(), Profile::Interpreter);
    assert!(!Arc::ptr_eq(&interpreter, &second));
    assert!(indexed("one"));
    drop(second);
    assert!(!indexed("one"));
}

type Retained = BTreeMap<usize, Arc<Machine>>;

struct Baseline {
    pool: Arc<JitPool>,
    catalog: StaticBundle,
    library: Rc<Library>,
    source: Option<SourceImage>,
    // 镜像核验和失效分析需要原始定义。工程快照只由当前发布版本持有。
    release: Release,
    limits: ExecutionLimits,
    depth: u64,
}

/// 可在多个独立实例上使用，既有实例不会因准备另一个版本而变更。
pub struct Executable {
    base: Rc<Baseline>,
    release: Release,
    loaded: std::sync::Arc<Loaded>,
    image: Image,
    library: Rc<Library>,
    code: Code,
    generated: Names<Arc<Machine>>,
    report: Arc<Report>,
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
            pool: JitPool::for_image(symbol, profile),
            catalog,
            library: artifact.library,
            source: Some(SourceImage::open(&artifact.path)?),
            release: release.without_project(),
            limits,
            depth,
        });
        Self::select(base, release, loaded, profile)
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
        Self::linked_with(release, (&script).into(), script.depth, catalog, library)
    }

    /// 直接装载静态链接的普通程序，不要求应用有调度脚本。
    ///
    /// # Safety
    /// 目录、库和基础版本必须是同一次可信构建的输出，地址在进程内持续有效。
    pub unsafe fn linked_program(
        release: Release,
        limits: ExecutionLimits,
        catalog: StaticBundle,
        library: Library,
    ) -> Result<Self, String> {
        Self::linked_with(release, limits, 1024, catalog, library)
    }

    fn linked_with(
        release: Release,
        limits: ExecutionLimits,
        depth: u64,
        catalog: StaticBundle,
        library: Library,
    ) -> Result<Self, String> {
        let loaded = release.load_program(limits)?;
        let base = Rc::new(Baseline {
            pool: Arc::default(),
            catalog,
            library: Rc::new(library),
            source: None,
            release: release.without_project(),
            limits,
            depth,
        });
        Self::select(base, release, loaded, Profile::Interpreter)
    }

    pub fn derive(&self, change: &Change) -> Result<Self, String> {
        self.prepare(self.release.derive(change)?)
    }

    pub fn prepare(&self, release: Release) -> Result<Self, String> {
        let loaded = release.load_program(self.base.limits)?;
        Self::select(self.base.clone(), release, loaded, self.report.profile)
    }

    fn select(
        base: Rc<Baseline>,
        release: Release,
        loaded: Loaded,
        profile: Profile,
    ) -> Result<Self, String> {
        let selected = Selection::new(&base, profile).compute(&release, loaded)?;
        Self::link(base, release, selected)
    }

    fn link(
        base: Rc<Baseline>,
        release: Release,
        selected: Selected<Code>,
    ) -> Result<Self, String> {
        let start = Instant::now();
        let Selected {
            loaded,
            image,
            batch,
            generated: entries,
            retained,
            mut report,
            code,
        } = selected;
        let batch = batch.map(|b| {
            let emitted = entries
                .iter()
                .filter(|(name, _)| report.compiled.contains(*name))
                .map(|(name, entry)| (name.clone(), entry.clone()))
                .collect();
            b.activate(report.version.clone(), emitted)
        });
        let mut generated = Names::new();
        for (name, Generated { index, version, .. }) in entries {
            let machine = if report.reused_jit.contains(&name) {
                let machine = retained.get(&index).ok_or("缺少复用的 JIT 批次")?;
                report.reused_from.insert(name, machine.version.clone());
                machine
            } else {
                batch.as_ref().ok_or("缺少新生成的 JIT 批次")?
            };
            if generated.insert(version.symbol, machine.clone()).is_some() {
                return Err("JIT 入口编号重复".into());
            }
        }
        let library = Library::overlay(base.library.clone(), generated.clone());
        let mut executable = Self {
            base,
            release,
            loaded: std::sync::Arc::new(loaded),
            image,
            library,
            code,
            generated,
            report: Arc::new(report),
        };
        // 验证动态符号、双向参数和位置窗口、调用槽以及恢复点，失败不能污染旧入口。
        drop(executable.session(None)?);
        if let Some(batch) = batch {
            let mut live = executable.base.pool.live.lock().unwrap();
            live.retain(|weak| weak.strong_count() > 0);
            live.push(Arc::downgrade(&batch));
        }
        Arc::get_mut(&mut executable.report).unwrap().prepare_ns += start.elapsed().as_nanos();
        Ok(executable)
    }

    pub fn release(&self) -> &Release {
        &self.release
    }
    pub fn report(&self) -> &Report {
        &self.report
    }
    /// 当前入口所选实现的展开树。只读选版元数据，不运行被查询函数。
    pub fn frames(&self, region: &str) -> Result<serde_json::Value, String> {
        self.report.frames(&self.base.release, &self.release, &self.loaded, region)
    }
    pub fn loaded(&self) -> &Loaded {
        &self.loaded
    }
    pub fn plan(&self) -> &SessionPlan {
        self.loaded.backend_plan().unwrap()
    }
    pub fn session(&self, handler: Option<ExternHandler>) -> Result<AotSession<'_>, String> {
        let mut session = self.mixed_session()?;
        session.set_extern_handler(handler);
        Ok(AotSession::from_mixed(session))
    }

    /// 让自行管理事务的调度器也使用已验证的交付计划。
    pub fn mixed_session(&self) -> Result<faux_vm::MixedSession<'_>, String> {
        let table = MixedTable {
            program: &self.loaded.program,
            image: &self.image,
            library: self.library.clone(),
            sites: self.image.sites.clone().into(),
        };
        unsafe { table.session(&self.code, self.plan()) }
    }
}

/// 工作线程只读候选批次。选版后只交还实际复用的代码，不延长其他实例的批次寿命。
struct Selection {
    catalog: StaticBundle,
    original: Release,
    limits: ExecutionLimits,
    depth: u64,
    profile: Profile,
    prior: Vec<Arc<Machine>>,
    next: Arc<AtomicUsize>,
}

struct Selected<C> {
    loaded: Loaded,
    image: Image,
    batch: Option<crate::jit::Batch>,
    generated: Names<Generated>,
    retained: Retained,
    report: Report,
    code: C,
}

impl<C> Selected<C> {
    // 只有跨线程准备需要转换单线程共享的寄存器布局和常量。
    fn map_code<D>(self, transfer: impl FnOnce(C) -> Result<D, String>) -> Result<Selected<D>, String> {
        let start = Instant::now();
        let code = transfer(self.code)?;
        let mut report = self.report;
        report.prepare_ns += start.elapsed().as_nanos();
        Ok(Selected {
            loaded: self.loaded,
            image: self.image,
            batch: self.batch,
            generated: self.generated,
            retained: self.retained,
            report,
            code,
        })
    }
}

impl Selection {
    fn new(base: &Baseline, profile: Profile) -> Self {
        let mut prior = Vec::new();
        if profile == Profile::Jit {
            // 锁内只捕获活动批次。遍历入口和校验前提不阻塞其他实例的准备。
            base.pool.live.lock().unwrap().retain(|weak| {
                let Some(machine) = weak.upgrade() else {
                    return false;
                };
                prior.push(machine);
                true
            });
        }
        Self {
            catalog: base.catalog.clone().declared_domains(base.release.modules()),
            original: base.release.clone(),
            limits: base.limits,
            depth: base.depth,
            profile,
            prior,
            next: base.pool.next.clone(),
        }
    }

    // 不同候选可能在并行准备时分别编译，随后同一计划会选用两个批次的入口。
    // 为每个实际编译的批次保留独立编号范围。编号只用作符号键，不按最大值分配表。
    fn reserve(&self, count: usize) -> Result<usize, String> {
        let base = self.catalog.indices().into_iter().max().unwrap_or(0);
        let first = base.checked_add(1).ok_or("基础符号编号溢出")?;
        self.next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |start| {
                start
                    .checked_add(count)
                    .filter(|&end| first.checked_add(end).is_some())
            })
            .map(|offset| first + offset)
            .map_err(|_| "JIT 符号编号溢出".into())
    }

    fn compute(mut self, release: &Release, mut loaded: Loaded) -> Result<Selected<Code>, String> {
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
            project_revision: release.project_revision().map(str::to_owned),
            baseline: self.original.version().into(),
            revisions: Names::new(),
            revision_paths: Names::new(),
            execution_id: package::execution_id(&release, self.limits, self.depth),
            profile,
            aot: image.symbols.keys().cloned().collect(),
            aot_inlines: Names::new(),
            frames: Names::new(),
            hosted_layouts: Names::new(),
            compiled: BTreeSet::new(),
            reused_jit: BTreeSet::new(),
            reused_from: Names::new(),
            bytecode: Names::new(),
            rejected,
            compile_ns: 0,
            prepare_ns: 0,
        };
        if release.version() == self.original.version() && !todo.is_empty() {
            let roots: Vec<_> = loaded
                .systems()
                .iter()
                .chain(loaded.views())
                .cloned()
                .collect();
            let gaps = todo
                .iter()
                .map(|name| {
                    let reason = if report.rejected.iter().any(|r| {
                        matches!(&r.fact, Fact::Recursive(id) if id == name)
                    }) {
                        "递归入口缺少逻辑调用帧，请重新构建基础发布物"
                    } else {
                        "无有效候选"
                    };
                    (name.clone(), reason.into())
                })
                .collect();
            let details =
                crate::program::publication::coverage_error(&loaded.program, &roots, &gaps);
            return Err(format!("基础发布物缺少 AOT 入口：{details}"));
        }
        let mut generated = Names::new();
        let mut retained = Retained::new();
        let mut batch = None;
        if profile == Profile::Jit && !todo.is_empty() {
            let failures = bridge_failures(&loaded.program, todo.iter());
            if !failures.is_empty() {
                return Err(format!("JIT 调用边界不匹配：{failures:?}"));
            }
            let premises = loaded.version_premises(Flavor::Open)?;
            let recursive = faux_exec::live::recursive(&loaded.program);
            let mut prior = BTreeMap::<&str, Vec<_>>::new();
            for machine in &self.prior {
                for (name, entry) in &machine.entries {
                    prior.entry(name).or_default().push((machine, entry));
                }
            }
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
                // 已编译的原生入口若没有可恢复的调用帧，就不能在新出现的环中复用。
                // 环已消失时，具备恢复点的旧实现仍然可以使用。
                if let Some(&(machine, old)) =
                    prior
                        .get(name.as_str())
                        .into_iter()
                        .flatten()
                        .find(|(_, old)| {
                            let version = &old.version;
                            (old.heap_calls || !recursive.contains(name))
                                && version.entry == entry
                                && version
                                    .requires
                                    .iter()
                                    .filter(|p| !matches!(p.key, Fact::Recursive(_)))
                                    .map(|p| (&p.key, &p.expected))
                                    .eq(requires.iter().map(|p| (&p.key, &p.expected)))
                        })
                {
                    report.reused_jit.insert(name.clone());
                    retained.insert(old.index, machine.clone());
                    generated.insert(name.clone(), old.clone());
                } else {
                    if !recursive.contains(name) {
                        requires.push(Premise::new(Fact::Recursive(name.clone()), "false".into()));
                    }
                    required.push((name.clone(), entry, requires));
                }
            }
            drop(prior);
            self.prior.clear();
            if !required.is_empty() {
                let offset = self.reserve(loaded.program.regions.len())?;
                let roots: Vec<_> = required.iter().map(|(name, ..)| name.clone()).collect();
                let begin = Instant::now();
                let delta = lower_delta(&loaded.program, &roots, offset)?;
                let symbols = delta.symbols.clone();
                let heap_calls = delta.heap_calls.clone();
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
                    let framed = heap_calls.contains(&name);
                    generated.insert(name, Generated { index, version, heap_calls: framed });
                }
            }
            let (selected, failures) =
                self.catalog
                    .publish_with(&mut loaded, &domains, &generated)?;
            image = selected;
            for name in &todo {
                if image.symbols.get(name) != Some(&generated[name].index) {
                    let symbol = &generated[name].version.symbol;
                    let facts = failures
                        .iter()
                        .filter(|r| &r.symbol == symbol)
                        .collect::<Vec<_>>();
                    return Err(format!("新机器码没有通过入口验证：{name} {facts:?}"));
                }
            }
        }
        report.trace_revisions(&self.original, release, &loaded)?;
        report.hosted_layouts = image.selected_layouts();
        report.frames = image.selected_frames(&mut report.aot_inlines)?;
        let (code, trace) = interpreter_code(&loaded.program, &image, loaded.backend_plan().unwrap())?;
        report.frames.extend(trace.frames);
        report.bytecode = code
            .bytecode_entries()
            .map(|(name, n)| (name.to_owned(), n))
            .collect();
        if report.profile == Profile::Jit && !report.bytecode.is_empty() {
            return Err("JIT 发布仍有未实现入口".into());
        }
        report.prepare_ns = start.elapsed().as_nanos();
        Ok(Selected {
            loaded,
            image,
            batch,
            generated,
            retained,
            report,
            code,
        })
    }
}
