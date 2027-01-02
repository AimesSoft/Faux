//! 尚未被接纳的消息只携带注册项和值。注册项持有声明身份与值契约，
//! 不持有执行版本、工作、闭包或机器码。已发出的操作仍用 Continuation。
use super::{Error, Instance, Loaded, Release};
use faux::core::{Domain, Kind};
use faux_exec::abi::{Layout, Names, Signature, Ty};
use serde_json::Value;
use std::{
    borrow::Cow,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct Registration(Arc<Entry>);

struct Entry {
    owner: Arc<()>,
    name: String,
    contract: Contract,
    // 最近核对过的代次，以及那一版在末尾新增、需要替旧消息补齐的实参。
    checked: Mutex<(u64, Arc<[Value]>)>,
}

#[derive(PartialEq, Eq)]
struct Contract {
    origin: Value,
    domain: Domain,
    signature: Signature,
    // 执行布局不区分按值传入和转移所有权，另记声明中的传递方式。
    modes: Vec<faux::core::Mode>,
    graph: LayoutGraph,
}

/// 逻辑消息与外调重放共用。只记录签名可达的布局、声明和编号来源。
#[derive(Default, PartialEq, Eq, serde::Serialize)]
struct LayoutGraph {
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
    let mut pending = vec![&signature.result];
    for (_, arg) in &signature.params {
        let Ty::Value(ty) = arg else {
            return Err(Error::Failed(format!("入口 {name} 必须按值传参")));
        };
        pending.push(ty);
    }

    // 即使样本恰为空数组，也必须检查元素、映射键、和型的所有分支及其声明身份。
    for (ty, layout) in reachable(loaded, pending) {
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
    }
    Ok(())
}

fn reachable<'a>(
    loaded: &'a Loaded,
    mut pending: Vec<&'a String>,
) -> impl Iterator<Item = (&'a str, &'a Layout)> {
    let mut seen = std::collections::BTreeSet::new();
    std::iter::from_fn(move || {
        loop {
            let ty = pending.pop()?;
            if !seen.insert(ty) {
                continue;
            }
            let layout = &loaded.program.config.layouts[ty];
            match layout {
                Layout::Array(item) | Layout::FixedArray(item, _) => pending.push(item),
                Layout::Map(key, item) => pending.extend([key, item]),
                _ => pending.extend(layout.member_types()),
            }
            return Some((ty.as_str(), layout));
        }
    })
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
            modes: decl
                .api
                .params
                .iter()
                .map(|slot| slot.mode.clone())
                .collect(),
            graph: LayoutGraph::default(),
        };
        message_layouts(loaded, name, signature, |ty, layout| {
            result.graph.insert(loaded, release, ty, layout);
        })?;
        Ok(result)
    }
}

impl Contract {
    /// 注册以后只在末尾新增了可省略的形参时，给出旧消息缺少的实参。注册时可见的布局和
    /// 来源须逐项不变。默认值要在当前版本中求值，这里只接受字面常量，其余由宿主
    /// 按新签名重新注册。
    fn added(&self, current: &Contract, loaded: &Loaded, name: &str) -> Option<Vec<Value>> {
        let count = self.signature.params.len();
        let (kept, added) = current.signature.params.split_at_checked(count)?;
        if self.origin != current.origin
            || self.domain != current.domain
            || self.signature.result != current.signature.result
            || self.signature.params != kept
            || !current.modes.starts_with(&self.modes)
            || !self.graph.within(&current.graph)
        {
            return None;
        }
        let decl = &loaded.linked.decls[name];
        // 补丁可以改写默认表达式中的字面量。
        let patched = |key: &str| {
            let mut patches = loaded.linked.patches.iter();
            patches.any(|p| p.target.decl == decl.id && p.target.key == key)
        };
        let values = added.iter().map(|(param, _)| {
            let (ty, value) = crate::release::literal_default(decl, param)?;
            let slot = decl.api.params.iter().find(|slot| slot.key == *param)?;
            if slot.default_root.as_deref().is_some_and(patched) {
                return None;
            }
            crate::lower::transform(&loaded.linked, &loaded.tables, ty, value, None).ok()
        });
        values.collect()
    }
}

impl LayoutGraph {
    fn within(&self, current: &LayoutGraph) -> bool {
        self.layouts
            .iter()
            .all(|(id, item)| current.layouts.get(id) == Some(item))
            && self
                .order
                .iter()
                .all(|(id, item)| current.order.get(id) == Some(item))
            && self
                .members
                .iter()
                .all(|(id, item)| current.members.get(id) == Some(item))
            && self
                .registrations
                .iter()
                .all(|(id, item)| current.registrations.get(id) == Some(item))
    }

    fn insert(&mut self, loaded: &Loaded, release: Option<&Release>, ty: &str, layout: &Layout) {
        if let Some(order) = loaded.program.config.order.get(ty) {
            self.order.insert(ty.to_owned(), order.clone());
        }
        if let Some(release) = release {
            // 契约和重放摘要用成员引入时的地址，后来追加同名方法不改变它们。
            let mut record = |id: &str| {
                if let Some(origin) = release.definition_origin(id) {
                    let name = release.introduced_address(id.to_owned());
                    self.members.insert(name, origin.clone());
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
                self.registrations.insert(ty.to_owned(), bindings.clone());
            }
            // 记录和变体均可由独立包扩展。相同的负载布局不能代替扩展的引入身份。
            if let Some(decl) = loaded.linked.decls.get(ty) {
                for member in &decl.members {
                    record(&release.member_key(ty, &member.name));
                }
            }
        }
        self.layouts.insert(ty.to_owned(), layout.clone());
    }
}

pub(super) fn external_schema(
    loaded: &Loaded,
    release: &Release,
    name: &str,
    signature: &faux_exec::external::Signature,
) -> Option<String> {
    let mut graph = LayoutGraph::default();
    let mut pending = vec![&signature.result];
    pending.extend(&signature.params);
    for (ty, layout) in reachable(loaded, pending) {
        graph.insert(loaded, Some(release), ty, layout);
    }
    // 内建标量、unit 和仅含这类值的集合已由布局名唯一确定。
    if graph.members.is_empty()
        && graph.registrations.is_empty()
        && !graph
            .layouts
            .values()
            .any(|layout| matches!(layout, Layout::RegistryId(_)))
    {
        return None;
    }
    let record = (
        "faux.replay.1",
        name,
        release.definition_origin(name),
        signature,
        graph,
    );
    Some(crate::resume::digest(
        &serde_json::to_vec(&record).expect("已验证外调的布局及来源可序列化"),
    ))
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
            checked: Mutex::new((generation, Arc::default())),
        })))
    }

    pub fn signature(&self) -> &Signature {
        &self.0.contract.signature
    }

    /// 每个新代次首次进入时复核。由实例在串行接纳区内检查并执行。返回的实参已补上
    /// 注册以后新增的默认值，个数和内容仍由执行器按当前签名检查。
    pub fn resolve<'a>(
        &self,
        owner: &Arc<()>,
        generation: u64,
        loaded: &Loaded,
        release: Option<&Release>,
        args: &'a [Value],
    ) -> Result<(&str, Cow<'a, [Value]>), Error> {
        let entry = &self.0;
        if !Arc::ptr_eq(&entry.owner, owner) {
            return Err(Error::Invalid);
        }
        let mut checked = entry.checked.lock().unwrap();
        if checked.0 != generation {
            let current = Contract::read(loaded, release, &entry.name).map_err(|_| Error::Stale)?;
            let added = match current == entry.contract {
                true => vec![],
                false => {
                    (entry.contract.added(&current, loaded, &entry.name)).ok_or(Error::Stale)?
                }
            };
            *checked = (generation, added.into());
        }
        let args = match &checked.1[..] {
            [] => Cow::Borrowed(args),
            added => Cow::Owned([args, added].concat()),
        };
        Ok((&entry.name, args))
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
        let (name, args) = entry.resolve(
            &self.owner,
            self.generation,
            self.revision().loaded(),
            self.current_release(),
            args,
        )?;
        self.execute(name, &args, None)
    }
}
