//! 尚未被接纳的消息只携带注册项和值。注册项持有声明身份与值契约，
//! 不持有执行版本、工作、闭包或机器码。已发出的操作仍用 Continuation。
use super::{Error, Instance, Loaded, Release};
use faux::core::{Domain, Kind};
use faux_exec::abi::{Layout, Names, Signature, Ty};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone)]
pub struct Registration(Arc<Entry>);

struct Entry {
    owner: Arc<()>,
    name: String,
    contract: Contract,
    checked: AtomicU64,
}

#[derive(PartialEq, Eq)]
struct Contract {
    origin: Value,
    domain: Domain,
    signature: Signature,
    layouts: Names<Layout>,
    order: Names<Vec<String>>,
    members: Names<Value>,
    registrations: crate::link::EntrySources,
}

impl Loaded {
    /// 离线观察和子任务只接收可以脱离原实例单独传送的值。
    pub(crate) fn message_entry(&self, name: &str) -> Result<&faux_exec::ir::Region, String> {
        let region = self
            .value_entry(name, true)
            .ok_or_else(|| format!("无效的根入口 {name}"))?;
        message_layouts(self, name, &region.header.signature, |_, _| {})
            .map_err(|error| error.to_string())?;
        Ok(region)
    }
}

/// 注册消息、离线观察和序列化子任务的共同值边界。闭包、帧快照和存档票不能
/// 在没有原实例、代次与寿命信息的情况下从普通 JSON 值恢复。
/// own 和普通值用相同的执行布局。复制 JSON 无法转移唯一所有权，须查声明。
pub(super) fn message_layouts(
    loaded: &Loaded,
    name: &str,
    signature: &Signature,
    mut visit: impl FnMut(&str, &Layout),
) -> Result<(), Error> {
    let config = &loaded.program.config;
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![&signature.result];
    for (_, arg) in &signature.params {
        let Ty::Value(ty) = arg else {
            return Err(Error::Failed(format!("入口 {name} 必须按值传参")));
        };
        pending.push(ty);
    }

    // 即使样本恰为空数组，也必须检查元素、映射键、和型的所有分支及其声明身份。
    while let Some(ty) = pending.pop() {
        if !seen.insert(ty) {
            continue;
        }
        let layout = &config.layouts[ty];
        if ty.starts_with("$fn:")
            || matches!(layout, Layout::Snapshot | Layout::SaveTicket)
            || loaded
                .linked
                .decls
                .get(ty)
                .is_some_and(|d| d.kind == Kind::UniqueRecord)
        {
            return Err(Error::Failed(format!(
                "入口 {name} 的 {ty} 不能按值复制到消息中"
            )));
        }
        visit(ty, layout);
        match layout {
            Layout::Array(item) | Layout::FixedArray(item, _) => pending.push(item),
            Layout::Map(key, item) => pending.extend([key, item]),
            _ => pending.extend(layout.member_types()),
        }
    }
    Ok(())
}

impl Contract {
    fn read(loaded: &Loaded, release: Option<&Release>, name: &str) -> Result<Self, Error> {
        let region = loaded
            .value_entry(name, false)
            .ok_or_else(|| Error::Failed(format!("不能注册非独立值函数 {name}")))?;
        let decl = &loaded.linked.decls[name];
        loaded.check_synchronous(name).map_err(Error::Failed)?;
        let signature = &region.header.signature;
        let origin = match release {
            Some(release) => release
                .definition_origin(name)
                .cloned()
                .ok_or_else(|| Error::Failed(format!("没有入口 {name} 的声明身份")))?,
            // 早期参考接口只允许追加。没有引入记录时保守比较组合前的声明。
            None => Value::String(crate::resume::digest(
                &serde_json::to_vec(decl).map_err(|e| Error::Failed(e.to_string()))?,
            )),
        };
        let mut result = Contract {
            origin,
            domain: loaded.linked.domains[&decl.id.pkg].clone(),
            signature: signature.clone(),
            layouts: Names::new(),
            order: Names::new(),
            members: Names::new(),
            registrations: Names::new(),
        };
        let config = &loaded.program.config;
        message_layouts(loaded, name, signature, |ty, layout| {
            if let Some(order) = config.order.get(ty) {
                result.order.insert(ty.to_owned(), order.clone());
            }
            if let Some(release) = release {
                let mut record = |id: &str| {
                    if let Some(origin) = release.definition_origin(id) {
                        result.members.insert(id.to_owned(), origin.clone());
                    }
                };
                record(ty);
                // 同名登记替换后，旧消息中的编号不能再交给另一个声明。
                if let Some(bindings) = loaded.linked.entry_sources.get(ty) {
                    for names in bindings.values() {
                        for id in names {
                            record(id);
                        }
                    }
                    result.registrations.insert(ty.to_owned(), bindings.clone());
                }
                // 记录和变体均可由独立包扩展。相同的负载布局不能代替扩展的引入身份。
                if let Some(decl) = loaded.linked.decls.get(ty) {
                    for member in &decl.members {
                        record(&format!("{ty}.{}", member.name));
                    }
                }
            }
            result.layouts.insert(ty.to_owned(), layout.clone());
        })?;
        Ok(result)
    }
}

impl Registration {
    pub fn new(
        owner: Arc<()>,
        generation: u64,
        loaded: &Loaded,
        release: Option<&Release>,
        name: &str,
    ) -> Result<Self, Error> {
        Ok(Self(Arc::new(Entry {
            owner,
            name: name.into(),
            contract: Contract::read(loaded, release, name)?,
            checked: AtomicU64::new(generation),
        })))
    }

    pub fn signature(&self) -> &Signature {
        &self.0.contract.signature
    }

    /// 每个新代次首次进入时复核。由实例在串行接纳区内检查并执行。
    pub fn resolve(
        &self,
        owner: &Arc<()>,
        generation: u64,
        loaded: &Loaded,
        release: Option<&Release>,
    ) -> Result<&str, Error> {
        let entry = &self.0;
        if !Arc::ptr_eq(&entry.owner, owner) {
            return Err(Error::Invalid);
        }
        if entry.checked.load(Ordering::Relaxed) != generation {
            let current = Contract::read(loaded, release, &entry.name).map_err(|_| Error::Stale)?;
            if current != entry.contract {
                return Err(Error::Stale);
            }
            entry.checked.store(generation, Ordering::Relaxed);
        }
        Ok(&entry.name)
    }
}

impl Instance<'_> {
    pub fn register_entry(&self, name: &str) -> Result<Registration, Error> {
        Registration::new(
            self.owner.clone(),
            self.generation,
            self.revision().loaded(),
            self.current_release(),
            name,
        )
    }

    pub fn deliver(&mut self, entry: &Registration, args: &[Value]) -> Result<Value, Error> {
        self.admit()?;
        let name = entry.resolve(
            &self.owner,
            self.generation,
            self.revision().loaded(),
            self.current_release(),
        )?;
        self.execute(name, args, None)
    }
}
