//! 参考执行的工作边界和串行发布。实例采用已检查的程序版本，不迁移活动执行栈。

use crate::{Loaded, Script, load_modules};
use faux::{
    SourceFile,
    core::{Artifact, Kind},
};
use faux_exec::reference::{ExecutionFault, FrameMeter, Session};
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
            && self.modules.len() > base.modules.len()
            && self.modules.starts_with(&base.modules)
    }
}

/// 保存预期的完整前缀和一组同时检查的扩展。
pub struct Change {
    base_len: usize,
    definition: Definition,
}

impl Change {
    /// 输入顺序为完整基础源码、已采用的扩展、新扩展。编译器检查整个组合。
    pub fn compile(sources: &[SourceFile]) -> Result<Self, Error> {
        let definition = Definition::compile(sources)?;
        if definition.modules.len() == definition.hosts {
            return Err(Error::Conflict("缺少待应用的扩展".into()));
        }
        Ok(Self {
            base_len: definition.modules.len() - 1,
            definition,
        })
    }

    /// 将最后 count 个模块作为一次变更，所有互相依赖的编辑一起检查。
    pub fn compose(sources: &[SourceFile], count: usize) -> Result<Self, Error> {
        let mut change = Self::compile(sources)?;
        if count == 0 || count > change.definition.modules.len() - change.definition.hosts {
            return Err(Error::Conflict("变更模块数不符".into()));
        }
        change.base_len = change.definition.modules.len() - count;
        Ok(change)
    }
}

/// 版本同时保留组合前的定义与检查后的执行程序，不含实例状态。
pub struct Revision {
    definition: Definition,
    parent_len: usize,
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
        if definition.hosts == 0 || definition.hosts > definition.modules.len() {
            return Err(Error::Conflict("基础模块数量不合法".into()));
        }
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
        loaded.program.check().map_err(Error::Conflict)?;
        // start 可以排队一个会挂起的任务，发起它的同步函数本身仍可正常返回。
        // 按织入后的实际同步调用和 next 边检查，不能用声明的保守效果代替。
        for id in faux_exec::live::suspending(&loaded.program) {
            if loaded
                .linked
                .decls
                .get(&id)
                .is_some_and(|decl| matches!(decl.kind, Kind::Function | Kind::Action))
            {
                let path = faux_exec::live::suspension_path(&loaded.program, &id).join(" → ");
                return Err(Error::Conflict(format!("同步函数可能挂起：{path}")));
            }
        }
        Ok(Self {
            parent_len: definition.modules.len() - 1,
            definition,
            loaded,
        })
    }

    /// 从已发布的类型化定义装入版本，也可包含已应用的扩展。
    pub fn from_modules(modules: Vec<Artifact>, hosts: usize) -> Result<Self, Error> {
        Self::load(Definition { hosts, modules })
    }

    pub fn loaded(&self) -> &Loaded {
        &self.loaded
    }

    pub fn derive(&self, change: &Change) -> Result<Self, Error> {
        if change.base_len != self.definition.modules.len()
            || !change.definition.extends(&self.definition)
        {
            return Err(Error::Conflict("变更预期的基础版本不符".into()));
        }
        let mut next = Self::load(Definition {
            hosts: self.definition.hosts,
            modules: change.definition.modules.clone(),
        })?;
        next.parent_len = change.base_len;
        Ok(next)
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
        if next.parent_len != self.revision.modules().len()
            || !next.definition.extends(&self.revision.definition)
        {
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
        self.invoke(entry, &[]).map(drop)
    }

    /// 普通根工作只允许按值传入参数。执行入口和结果均使用执行布局。
    pub fn invoke(&mut self, entry: &str, args: &[Value]) -> Result<Value, Error> {
        if !self
            .revision
            .loaded
            .linked
            .decls
            .get(entry)
            .is_some_and(|decl| decl.kind == Kind::Function && decl.api.captures.is_empty())
        {
            return Err(Error::Failed(format!("无效的根入口 {entry}")));
        }
        self.session
            .root_values(entry, args, 0, false, self.meter())
            .map_err(Error::Failed)?
            .map_err(Error::Fault)?
            .ok_or_else(|| Error::Failed("同步根工作挂起".into()))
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
        self.session.world.resource_snapshot().remove(name)
    }
}
