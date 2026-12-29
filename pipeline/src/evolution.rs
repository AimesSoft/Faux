//! 参考执行中的串行换版实验。版本值只由前端构造，运行阶段不再访问源文件。
//! 一次派生追加一个已检查的模块，持久状态限于标量，不迁移活动计算。

use crate::{Loaded, Script, link::key, load_modules};
use faux::{
    SourceFile,
    core::{Artifact, Domain, Kind, Ty},
};
use faux_exec::{
    model::{Body, Root},
    reference::{ExecutionFault, FrameMeter, Session},
};
use serde_json::Value;
use std::rc::Rc;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Conflict(String),
    Invalid,
    Stale,
    Blocked(Vec<String>),
    Fault(ExecutionFault),
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(why) => write!(f, "变更冲突：{why}"),
            Self::Invalid => f.write_str("采用计划属于另一个实例"),
            Self::Stale => f.write_str("采用计划已过期"),
            Self::Blocked(reasons) => write!(f, "无法换版：{}", reasons.join("、")),
            Self::Fault(fault) => write!(f, "{:?} at {}", fault.kind, fault.site),
            Self::Failed(why) => f.write_str(why),
        }
    }
}
impl std::error::Error for Error {}

// 暂用完整有序制品表示版本身份。包含来源位置，允许保守拒绝。
// 不依赖执行形摘要、符号名或指针判定两个程序是否相同。
#[derive(PartialEq, Eq)]
struct Definition {
    hosts: usize,
    modules: Vec<Artifact>,
}

impl Definition {
    fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let hosts = sources.iter().take_while(|s| !s.is_mod).count();
        if hosts == 0 || sources[hosts..].iter().any(|s| !s.is_mod) {
            return Err(Error::Conflict("应先给出基础模块，再依次给出扩展".into()));
        }
        let modules =
            faux::emit_artifacts(sources).map_err(|errors| Error::Conflict(errors.join("\n")))?;
        if modules.len() != sources.len() {
            return Err(Error::Conflict("源模块与制品数不一致".into()));
        }
        Ok(Self { hosts, modules })
    }

    fn extends(&self, base: &Self) -> bool {
        self.hosts == base.hosts
            && self.modules.len() == base.modules.len() + 1
            && self.modules.starts_with(&base.modules)
    }

    // 扩展只能引入普通函数或修改函数入口。这里不接受具有独立生命周期的
    // 资源、宿主回调、注册表和持久函数值，避免仅凭相同内存布局判断兼容。
    fn check_scope(&self) -> Result<(), Error> {
        for (index, module) in self.modules.iter().enumerate() {
            let base = index < self.hosts;
            if module.domain != Domain::Sim || !module.extensions.is_empty() {
                return Err(Error::Conflict(format!(
                    "{} 不在代码换版实验范围内",
                    module.pkg
                )));
            }
            for decl in &module.decls {
                let supported = match decl.kind {
                    Kind::Resource if base => matches!(&decl.api.result, Ty::Prim { name }
                        if matches!(name.as_str(), "i32" | "i64" | "bool" | "text")),
                    Kind::Function => decl.body.is_some(),
                    Kind::Task | Kind::Action if base => decl.body.is_some(),
                    _ => false,
                };
                if !supported || !decl.generics.is_empty() || decl.id.derivation().is_some() {
                    return Err(Error::Conflict(format!(
                        "不支持换版的声明 {}",
                        key(&decl.id)
                    )));
                }
            }
            for patch in &module.patches {
                if patch.target.key != "$entry"
                    || !self
                        .modules
                        .iter()
                        .flat_map(|m| &m.decls)
                        .any(|d| d.id == patch.target.decl && d.kind == Kind::Function)
                {
                    return Err(Error::Conflict(format!(
                        "仅支持函数入口补丁 {}",
                        key(&patch.id)
                    )));
                }
            }
        }
        Ok(())
    }
}

/// 末项是新扩展，其余制品完整记录编译时看到的基础版本。
pub struct Change(Definition);

impl Change {
    /// 输入顺序为完整基础源码、已采用的扩展、新扩展。编译器检查整个组合。
    pub fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let definition = Definition::compile(sources)?;
        if definition.modules.len() == definition.hosts {
            return Err(Error::Conflict("缺少待应用的扩展".into()));
        }
        Ok(Self(definition))
    }
}

/// 版本同时保留组合前的定义与检查后的执行程序，不含实例状态。
pub struct Revision {
    definition: Definition,
    loaded: Loaded,
}

impl Revision {
    pub fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let definition = Definition::compile(sources)?;
        if definition.modules.len() != definition.hosts {
            return Err(Error::Conflict("请通过 derive 添加扩展".into()));
        }
        Self::load(definition)
    }

    fn load(definition: Definition) -> Result<Self, Error> {
        definition.check_scope()?;
        let script = Script {
            frames: 0,
            call: None,
            inputs: Vec::new(),
            budget: crate::budget(),
            fuel: crate::fuel(),
            depth: crate::depth(),
        };
        let loaded = load_modules(definition.modules.clone(), definition.hosts, &script)
            .map_err(Error::Conflict)?;
        if !loaded.linked.closures.is_empty() {
            return Err(Error::Conflict("本实验不迁移闭包".into()));
        }
        // start 可以排队一个会挂起的任务，发起它的同步函数本身仍可正常返回。
        // 按织入后的实际同步调用和 next 边检查，不能用声明的保守效果代替。
        for id in faux_exec::live::suspending(&loaded.program) {
            if loaded
                .linked
                .decls
                .get(&id)
                .is_some_and(|decl| matches!(decl.kind, Kind::Function | Kind::Action))
            {
                return Err(Error::Conflict(format!("同步函数 {id} 可能挂起")));
            }
        }
        Ok(Self { definition, loaded })
    }

    pub fn derive(&self, change: &Change) -> Result<Self, Error> {
        if !change.0.extends(&self.definition) {
            return Err(Error::Conflict("变更预期的基础版本不符".into()));
        }
        Self::load(Definition {
            hosts: self.definition.hosts,
            modules: change.0.modules.clone(),
        })
    }

    pub fn same_program(&self, other: &Self) -> bool {
        self.definition == other.definition
    }

    pub fn modules(&self) -> &[Artifact] {
        &self.definition.modules
    }
}

/// 计划只记住实例、发布代次和目标版本。普通调用不会使它失效。
pub struct Plan<'p> {
    owner: Rc<()>,
    generation: u64,
    next: &'p Revision,
    blockers: Vec<String>,
}

impl Plan<'_> {
    /// 准备时的观察值。采用时再次检查。
    pub fn blockers(&self) -> &[String] {
        &self.blockers
    }
}

/// 持有同一个参考会话。调用方负责让使用中的版本比实例活得更久。
pub struct Instance<'p> {
    owner: Rc<()>,
    generation: u64,
    revision: &'p Revision,
    session: Session<'p>,
}

impl<'p> Instance<'p> {
    pub fn new(revision: &'p Revision) -> Result<Self, Error> {
        Ok(Self {
            owner: Rc::new(()),
            generation: 0,
            revision,
            session: Session::new(&revision.loaded.program).map_err(Error::Failed)?,
        })
    }

    pub fn revision(&self) -> &'p Revision {
        self.revision
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 只接受当前版本的直接后继。计划不冻结实例状态，可以在准备后继续处理调用。
    pub fn prepare(&self, next: &'p Revision) -> Result<Plan<'p>, Error> {
        if !next.definition.extends(&self.revision.definition) {
            return Err(Error::Conflict("目标必须从当前版本直接派生".into()));
        }
        Ok(Plan {
            owner: self.owner.clone(),
            generation: self.generation,
            next,
            blockers: self.session.rebind_blockers(),
        })
    }

    /// 一次尝试。阻塞可在排空旧工作后重试，过期计划必须重新准备。
    pub fn adopt(&mut self, plan: &Plan<'p>) -> Result<(), Error> {
        if !Rc::ptr_eq(&self.owner, &plan.owner) {
            return Err(Error::Invalid);
        }
        if self.generation != plan.generation {
            return Err(Error::Stale);
        }
        let blockers = self.session.rebind_blockers();
        if !blockers.is_empty() {
            return Err(Error::Blocked(blockers));
        }
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::Failed("发布代次耗尽".into()))?;
        self.session
            .rebind_quiescent(&plan.next.loaded.program)
            .map_err(Error::Failed)?;
        self.revision = plan.next;
        self.generation = next_generation;
        Ok(())
    }

    fn meter(&self) -> FrameMeter {
        let config = &self.revision.loaded.program.config;
        FrameMeter {
            budget: config.budget,
            fuel: config.fuel,
        }
    }

    /// 调用无参数的普通函数。名字为 module::name，不允许直接进入内部补丁层。
    pub fn call(&mut self, entry: &str) -> Result<(), Error> {
        if !self
            .revision
            .loaded
            .linked
            .decls
            .get(entry)
            .is_some_and(|decl| decl.kind == Kind::Function && decl.api.params.is_empty())
        {
            return Err(Error::Failed(format!("无效的根入口 {entry}")));
        }
        self.session
            .root(entry, 0, false, self.meter())
            .map_err(Error::Failed)?
            .map_err(Error::Fault)
    }

    /// 仅推进当前版本的延迟工作，不启动框架系统。
    pub fn drain_once(&mut self) -> Result<(), Error> {
        self.session
            .step(&[], Vec::new(), self.meter())
            .map_err(Error::Failed)?
            .map_err(Error::Fault)?;
        Ok(())
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        self.session
            .world
            .roots()
            .find_map(|(root, cell)| match (root, cell.body()) {
                (Root::Resource(id), Body::Scalar(value)) if id == name => Some(value.clone()),
                _ => None,
            })
    }
}
