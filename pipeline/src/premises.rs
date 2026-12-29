//! 把优化形的事实记录展开成会话前提，并提供会话侧的事实值。

use faux::core::Decl;
use faux_exec::{
    abi::{
        Change, Domain, EntryKey, EntryKind, Fact, Id, Layout, Meter, Names, Premise, Ty, Version,
    },
    ir::{Op as ExecOp, Program, Site},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

use crate::{link::key, resume};
use faux_mid::facts::Facts;

pub(crate) struct Session<'a> {
    program: &'a Program,
    changes: &'a [Change],
    sites: BTreeMap<Site, Fact>,
    shapes: Names<String>,
    decls: &'a Names<Decl>,
    domains: &'a Names<faux::core::Domain>,
    tables: &'a crate::stage::Tables,
}

impl faux_mid::facts::Facts for Session<'_> {
    fn get(&self, key: &Fact) -> Option<Id> {
        match key {
            Fact::Region(region) => self
                .program
                .regions
                .get(region)
                .map(|region| resume::region_schema(region)),
            Fact::Shape(region) => self.shapes.get(region).cloned(),
            Fact::Constant(id) => self.latest(key).or_else(|| {
                self.decls
                    .get(id)
                    .and_then(|decl| decl.initial.as_ref())
                    .map(|initial| initial.value.to_string())
            }),
            Fact::Registry(id) => self.latest(key).or_else(|| {
                self.tables
                    .get(id)
                    .map(|rows| serde_json::to_string(rows).ok())?
            }),
            Fact::Body(_) | Fact::Layers(_) | Fact::Effects(_) => self.latest(key),
            Fact::Recursive(_)
            | Fact::Callee(_)
            | Fact::Variants(_)
            | Fact::Field(_, _)
            | Fact::Offset(_, _)
            | Fact::Whole(_)
            | Fact::Closed(_) => fact_value(self.program, key),
            Fact::Layout(layout) => self
                .program
                .config
                .layouts
                .get(layout)
                .and_then(|layout| serde_json::to_string(layout).ok()),
            Fact::Abi(_) | Fact::Handler(_) | Fact::Direct(_) => None,
        }
    }

    fn site_fact(&self, site: &Site) -> Option<Fact> {
        self.sites.get(site).cloned()
    }

    fn callee(&self, region: &Id) -> Option<Fact> {
        let domain = region
            .split_once("::")
            .and_then(|(pkg, _)| self.domains.get(pkg))
            .map(|domain| match domain {
                faux::core::Domain::Sim => Domain::Sim,
                faux::core::Domain::View => Domain::View,
                faux::core::Domain::Gpu => Domain::Gpu,
                faux::core::Domain::Any => Domain::Sim,
            })
            .unwrap_or(Domain::Sim);
        Some(Fact::Callee(EntryKey {
            region: region.clone(),
            instance: vec![],
            domain,
            meter: Meter::Base,
            kind: EntryKind::Call,
        }))
    }
}

impl Session<'_> {
    fn latest(&self, key: &Fact) -> Option<Id> {
        self.changes
            .iter()
            .rev()
            .find(|change| &change.key == key)
            .map(|change| change.after.clone())
    }
}

/// 扫描已链接的源树，把常量引用和注册表查找映射到降级后的位点。
pub(crate) fn folded_sites(loaded: &super::Loaded) -> BTreeMap<Site, Fact> {
    let mut sources = BTreeMap::<(String, String), Fact>::new();
    for (owner, decl) in &loaded.linked.decls {
        scan_nodes(owner, &decl.default_nodes, &mut sources);
        if let Some(body) = &decl.body {
            scan_nodes(owner, &body.nodes, &mut sources);
        }
    }
    for patch in &loaded.linked.patches {
        if let Some(body) = &patch.body {
            scan_nodes(&key(&patch.id), &body.nodes, &mut sources);
        }
    }
    for decl in loaded.linked.decls.values() {
        for member in &decl.members {
            if let Some(tree) = &member.fallback_tree {
                scan_nodes(&key(&tree.decl), &tree.body.nodes, &mut sources);
            }
        }
    }
    let mut out = BTreeMap::new();
    for region in loaded.program.regions.values() {
        for step in &region.steps {
            // i32 常量降成 `Int`，其余常量与注册表条目降成 `Const`；冻结遍历的行烘在 `OpenFrozen` 里。
            if !matches!(
                step.op,
                ExecOp::Const(..)
                    | ExecOp::Int(..)
                    | ExecOp::RegistryLookup(..)
                    | ExecOp::OpenFrozen(..)
            ) {
                continue;
            }
            let Ok((owner, node, _)) =
                serde_json::from_str::<(String, String, serde_json::Value)>(&step.site.node)
            else {
                continue;
            };
            if let Some(fact) = sources.get(&(owner, node)) {
                out.insert(step.site.clone(), fact.clone());
            }
        }
    }
    out
}

/// 降成内建操作或外部调用的调用点所调的声明：被调声明一旦加了补丁层，调用点就改降成
/// 普通调用，区域因此改变，所以这些声明的代码与层是调用者区域身份的伴随事实。
pub(crate) fn intrinsic_callees(loaded: &super::Loaded) -> Names<BTreeSet<Id>> {
    let mut targets = BTreeMap::<(String, String), Id>::new();
    let mut scan = |owner: &str, nodes: &[faux::core::Node]| {
        for node in nodes {
            if let faux::core::Op::Apply { plan } = &node.op
                && let Ok((decl, _)) = loaded.linked.call_target(plan)
            {
                targets.insert((owner.to_owned(), node.key.clone()), key(&decl.id));
            }
        }
    };
    for (owner, decl) in &loaded.linked.decls {
        scan(owner, &decl.default_nodes);
        if let Some(body) = &decl.body {
            scan(owner, &body.nodes);
        }
    }
    for patch in &loaded.linked.patches {
        if let Some(body) = &patch.body {
            scan(&key(&patch.id), &body.nodes);
        }
    }
    for tree in loaded.linked.decls.values().flat_map(|d| &d.members).filter_map(|m| m.fallback_tree.as_ref()) {
        scan(&key(&tree.decl), &tree.body.nodes);
    }
    let mut out = Names::<BTreeSet<Id>>::new();
    for (name, region) in &loaded.program.regions {
        for step in &region.steps {
            if !matches!(step.op, ExecOp::Builtin(..) | ExecOp::ExternCall(..)) {
                continue;
            }
            let Ok((owner, node, _)) =
                serde_json::from_str::<(String, String, serde_json::Value)>(&step.site.node)
            else {
                continue;
            };
            if let Some(decl) = targets.get(&(owner, node)) {
                out.entry(name.clone()).or_default().insert(decl.clone());
            }
        }
    }
    out
}

fn scan_nodes(owner: &str, nodes: &[faux::core::Node], out: &mut BTreeMap<(String, String), Fact>) {
    for node in nodes {
        let fact = match &node.op {
            faux::core::Op::Constant { id } => Some(Fact::Constant(key(id))),
            faux::core::Op::RegistryGet { id }
            | faux::core::Op::EntryId { registry: id, .. }
            | faux::core::Op::OpenCursor {
                source: faux::core::CursorSource::Registry { id },
            } => Some(Fact::Registry(key(id))),
            _ => None,
        };
        if let Some(fact) = fact {
            out.insert((owner.to_owned(), node.key.clone()), fact);
        }
    }
}

// 已删除的区域没有事实值，不能作为“仍在环外”的证据复用旧机器码。
fn recursive_value(program: &Program, region: &Id, cycles: &mut Option<BTreeSet<Id>>) -> Option<Id> {
    program.regions.get(region)?;
    let cycles = cycles.get_or_insert_with(|| faux_exec::live::recursive(program));
    Some(cycles.contains(region).to_string())
}

/// 设计事实表中由执行形直接决定的值。
pub fn fact_value(program: &Program, key: &Fact) -> Option<Id> {
    match key {
        Fact::Recursive(region) => recursive_value(program, region, &mut None),
        Fact::Whole(layout) => serde_json::to_string(&expanded_layout(program, layout)?).ok(),
        Fact::Offset(layout, field) => {
            let (offset, ty) = offset_of(program, layout, field)?;
            serde_json::to_string(&(offset, ty)).ok()
        }
        Fact::Closed(sum) => match program.config.layouts.get(sum)? {
            Layout::Sum(arms) => serde_json::to_string(&arms.keys().collect::<Vec<_>>()).ok(),
            _ => None,
        },
        Fact::Callee(entry) => {
            let region = program.regions.get(&entry.region)?;
            serde_json::to_string(&json!({
                "signature": region.header.signature,
                "suspend": suspends(program, &entry.region),
            }))
            .ok()
        }
        Fact::Variants(sum) => match program.config.layouts.get(sum)? {
            Layout::Sum(arms) => serde_json::to_string(&arms.keys().collect::<Vec<_>>()).ok(),
            Layout::Record(fields) => serde_json::to_string(fields.variants()?).ok(),
            _ => None,
        },
        Fact::Field(layout, field) => match program.config.layouts.get(layout)? {
            Layout::Record(fields) => fields.get(field).cloned(),
            _ => None,
        },
        _ => None,
    }
}

fn expanded_layout(program: &Program, layout: &Id) -> Option<serde_json::Value> {
    expand_layout(program, layout, &mut BTreeSet::new())
}

fn expand_layout<'a>(
    program: &'a Program,
    layout: &'a Id,
    path: &mut BTreeSet<&'a Id>,
) -> Option<serde_json::Value> {
    use serde_json::json;
    // 同签名的闭包可能捕获另一个闭包。只在本条路径上回指已有布局，
    // 首次出现的全部字段和所有兄弟分支仍参与机器码失效判定。
    if !path.insert(layout) {
        return Some(json!({"Ref": layout}));
    }
    let value = match program.config.layouts.get(layout)? {
        // 记录按声明序平铺，成员表按声明序写成有序对，顺序变了值也变。
        Layout::Record(fields) => json!({
            "Record": fields
                .iter()
                .map(|(name, ty)| json!([name, expand_layout(program, ty, path)]))
                .collect::<Vec<_>>()
        }),
        Layout::Sum(arms) => json!({
            "Sum": arms
                .iter()
                .map(|(name, ty)| (name.clone(), expand_layout(program, ty, path)))
                .collect::<BTreeMap<_, _>>()
        }),
        Layout::Array(item) => json!({"Array": expand_layout(program, item, path)}),
        Layout::Map(key, item) => json!({"Map": [expand_layout(program, key, path), expand_layout(program, item, path)]}),
        Layout::FixedArray(item, len) => {
            json!({"FixedArray": [expand_layout(program, item, path), len]})
        }
        // 注册表编号占一字，本体条目的编号在会话里不变；条目清单的变化由折叠位点的
        // `Registry` 前提承担，不算布局变化。
        Layout::RegistryId(_) => json!("RegistryId"),
        other => serde_json::to_value(other).ok()?,
    };
    path.remove(layout);
    Some(value)
}

/// 值字段的字偏移，顺序与当前记录平铺一致。
pub fn offset_of(program: &Program, layout: &Id, field: &Id) -> Option<(u64, Id)> {
    width(program, layout)?;
    let Layout::Record(fields) = program.config.layouts.get(layout)? else {
        return None;
    };
    let ty = fields.get(field)?;
    let mut offset = 0;
    for (name, member) in fields {
        if name == field {
            return Some((offset, ty.clone()));
        }
        offset += width(program, member)?;
    }
    None
}

fn width(program: &Program, layout: &Id) -> Option<u64> {
    match program.config.layouts.get(layout) {
        Some(Layout::Record(fields)) => fields
            .values()
            .try_fold(0, |sum, ty| Some(sum + width(program, ty)?)),
        Some(Layout::Sum(arms)) => arms.values().try_fold(1, |size, ty| {
            let payload = width(program, ty)?;
            Some(size.max(1 + payload))
        }),
        Some(
            Layout::I32
            | Layout::I64
            | Layout::Entity
            | Layout::Bool
            | Layout::Number(_)
            | Layout::Text
            | Layout::RegistryId(_),
        ) => Some(1),
        _ => None,
    }
}

fn suspends(program: &Program, name: &Id) -> bool {
    let mut found = BTreeSet::new();
    loop {
        let before = found.len();
        for (id, region) in &program.regions {
            let yes = region.steps.iter().any(|step| match &step.op {
                ExecOp::Yield => true,
                ExecOp::Call(_, callee, _) => found.contains(callee),
                ExecOp::Next(..) => region
                    .header
                    .lower
                    .as_ref()
                    .is_some_and(|lower| found.contains(lower)),
                _ => false,
            });
            if yes {
                found.insert(id.clone());
            }
        }
        if found.len() == before {
            return found.contains(name);
        }
    }
}

/// 布局递归可达的全部成员，含自己。
pub fn members(program: &Program, layout: &Id) -> BTreeSet<Id> {
    let mut out = BTreeSet::new();
    reach(program, layout, &mut out);
    out
}

fn reach(program: &Program, layout: &Id, out: &mut BTreeSet<Id>) {
    if !out.insert(layout.clone()) {
        return;
    }
    let Some(layout) = program.config.layouts.get(layout) else {
        return;
    };
    match layout {
        Layout::Record(_) | Layout::Sum(_) => {
            for ty in layout.member_types() {
                reach(program, ty, out);
            }
        }
        Layout::Array(item) | Layout::FixedArray(item, _) => {
            reach(program, item, out)
        }
        Layout::Map(key, item) => {
            reach(program, key, out);
            reach(program, item, out);
        }
        _ => {}
    }
}

/// 布局的语义来源：和型由枚举声明而来，记 `Variants`；只有单位分支的枚举降成只含
/// `$tag` 的记录，同样记 `Variants`；其余记 `Layout`。
fn layout_facts(program: &Program, layout: &Id) -> Vec<Fact> {
    match program.config.layouts.get(layout) {
        Some(Layout::Sum(_)) => vec![Fact::Variants(layout.clone())],
        Some(Layout::Record(fields)) if fields.contains_key("$tag") => {
            vec![Fact::Variants(layout.clone())]
        }
        _ => vec![Fact::Layout(layout.clone())],
    }
}

/// `Whole` 的伴随事实，记录取 `Layout`，和型取 `Variants`。
pub fn whole_because(program: &Program, layout: &Id) -> Vec<Fact> {
    members(program, layout)
        .into_iter()
        .flat_map(|member| layout_facts(program, &member))
        .collect()
}

/// `Offset` 的伴随事实：布局本身与排在字段之前的成员。
pub fn offset_because(program: &Program, layout: &Id, field: &Id) -> Vec<Fact> {
    let mut out = BTreeSet::new();
    out.extend(layout_facts(program, layout));
    if let Some(Layout::Record(fields)) = program.config.layouts.get(layout) {
        for (_, ty) in fields.before(field) {
            for member in members(program, ty) {
                out.extend(layout_facts(program, &member));
            }
        }
    }
    out.into_iter().collect()
}

pub fn field_because(layout: &Id, field: &Id) -> Vec<Fact> {
    vec![
        Fact::Field(layout.clone(), field.clone()),
        Fact::Layout(layout.clone()),
    ]
}

pub fn closed_because(sum: &Id) -> Vec<Fact> {
    vec![Fact::Variants(sum.clone())]
}

/// 区域所属的声明：泛型实例与层区域归到源声明。
pub fn definition(program: &Program, region: &Id) -> Id {
    program
        .regions
        .get(region)
        .and_then(|body| body.steps.first())
        .and_then(|step| {
            serde_json::from_str::<(String, String, serde_json::Value)>(&step.site.node).ok()
        })
        .map(|(decl, _, _)| decl)
        .unwrap_or_else(|| region.clone())
}

/// 未内联调用的依赖沿调用闭包传递。
pub fn callee_because(program: &Program, entry: &EntryKey) -> Vec<Fact> {
    let mut pending = vec![entry.region.clone()];
    let mut seen = BTreeSet::new();
    let mut out = BTreeSet::new();
    while let Some(region) = pending.pop() {
        if !seen.insert(region.clone()) {
            continue;
        }
        let decl = definition(program, &region);
        out.insert(Fact::Body(decl.clone()));
        out.insert(Fact::Layers(decl.clone()));
        out.insert(Fact::Effects(decl));
        let Some(body) = program.regions.get(&region) else {
            continue;
        };
        for step in &body.steps {
            match &step.op {
                ExecOp::Call(_, callee, _) => pending.push(callee.clone()),
                ExecOp::Next(..) => {
                    if let Some(lower) = &body.header.lower {
                        pending.push(lower.clone());
                    }
                }
                _ => {}
            }
        }
    }
    out.into_iter().collect()
}

/// 读表形状还摘了本区域与它直接调用、启动、排队的目标是否可能挂起，这些是沿调用闭包
/// 传递的性质：每个目标调用闭包里函数的代码变化都可能改它。
pub fn shape_because(program: &Program, region: &Id) -> Vec<Fact> {
    let mut targets = vec![region.clone()];
    if let Some(body) = program.regions.get(region) {
        for step in &body.steps {
            match &step.op {
                ExecOp::Call(_, target, _)
                | ExecOp::Start(target, _)
                | ExecOp::Schedule(target, ..) => targets.push(target.clone()),
                _ => {}
            }
        }
    }
    let mut out = BTreeSet::new();
    for target in targets {
        let entry = EntryKey {
            region: target,
            instance: vec![],
            domain: Domain::Sim,
            meter: Meter::Base,
            kind: EntryKind::Call,
        };
        out.extend(callee_because(program, &entry));
    }
    out.into_iter().collect()
}

pub fn identity_because(decl: &Id, folded: &[Fact]) -> Vec<Fact> {
    let mut out = vec![
        Fact::Body(decl.clone()),
        Fact::Layers(decl.clone()),
        Fact::Effects(decl.clone()),
    ];
    out.extend_from_slice(folded);
    out
}

/// 区域身份的伴随事实：声明的代码、折叠进来的常量与注册表，以及以平铺字承载的值布局。
/// 世界位置上按名投影的字段不影响降级结果，不列入。
fn identity_causes(program: &Program, region: &Id, record: &faux_mid::facts::Record) -> Vec<Fact> {
    let folded = record
        .sites()
        .iter()
        .map(|(_, fact)| fact.clone())
        .collect::<Vec<_>>();
    let mut causes = identity_because(&definition(program, region), &folded);
    for used in record.used() {
        match used {
            Fact::Whole(layout) => causes.extend(whole_because(program, layout)),
            Fact::Offset(layout, field) => causes.extend(offset_because(program, layout, field)),
            Fact::Closed(sum) => causes.extend(closed_because(sum)),
            _ => {}
        }
    }
    causes.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// 一条用到的事实（身份以外）的伴随事实。
fn used_causes(program: &Program, key: &Fact) -> Vec<Fact> {
    match key {
        Fact::Whole(layout) => whole_because(program, layout),
        Fact::Offset(layout, field) => offset_because(program, layout, field),
        Fact::Field(layout, field) => field_because(layout, field),
        Fact::Closed(sum) => closed_because(sum),
        Fact::Callee(entry) => callee_because(program, entry),
        _ => vec![],
    }
}

/// 展开一个区域的记录；没有值的事实不产出前提。折叠位点用到的常量与注册表
/// 也各记一条前提：全速版把它们的精确值烘进了代码。
pub fn expand(
    program: &Program,
    region: &Id,
    record: &faux_mid::facts::Record,
    value: impl Fn(&Fact) -> Option<Id>,
) -> Vec<Premise> {
    expand_with(program, region, record, &[], value)
}

/// 同 [`expand`]，`extra` 是区域身份另外的伴随事实。
fn expand_with(
    program: &Program,
    region: &Id,
    record: &faux_mid::facts::Record,
    extra: &[Fact],
    value: impl Fn(&Fact) -> Option<Id>,
) -> Vec<Premise> {
    let mut out = vec![];
    if let Some(key) = record.identity_key()
        && let Some(expected) = value(key)
    {
        let mut causes = identity_causes(program, region, record);
        causes.extend_from_slice(extra);
        if matches!(key, Fact::Shape(_)) {
            causes.extend(shape_because(program, region));
        }
        causes.sort();
        causes.dedup();
        out.push(Premise::with_causes(key.clone(), expected, causes));
    }
    for key in record.used() {
        if matches!(key, Fact::Region(_) | Fact::Shape(_)) {
            continue;
        }
        if let Some(expected) = value(key) {
            out.push(Premise::with_causes(
                key.clone(),
                expected,
                used_causes(program, key),
            ));
        }
    }
    let mut seen = out.iter().map(|premise| premise.key.clone()).collect::<BTreeSet<_>>();
    for (_, fact) in record.sites() {
        if seen.insert(fact.clone())
            && let Some(expected) = value(fact)
        {
            out.push(Premise::new(fact.clone(), expected));
        }
    }
    out
}

/// 开口版的前提：身份只取形状，常量、注册表行与冻结表在装载时从会话程序填表，不记它们的值。
pub fn expand_open(
    program: &Program,
    region: &Id,
    record: &faux_mid::facts::Record,
    extra: &[Fact],
    value: impl Fn(&Fact) -> Option<Id>,
) -> Vec<Premise> {
    let mut out = vec![];
    let shape = Fact::Shape(region.clone());
    if let Some(expected) = value(&shape) {
        let mut causes = identity_causes(program, region, record);
        causes.retain(|fact| !matches!(fact, Fact::Constant(_) | Fact::Registry(_)));
        causes.extend_from_slice(extra);
        causes.extend(shape_because(program, region));
        causes.sort();
        causes.dedup();
        out.push(Premise::with_causes(shape, expected, causes));
    }
    for key in record.used() {
        if matches!(key, Fact::Region(_) | Fact::Shape(_)) {
            continue;
        }
        if let Some(expected) = value(key) {
            out.push(Premise::with_causes(
                key.clone(),
                expected,
                used_causes(program, key),
            ));
        }
    }
    out
}

/// 版本的种类：全速版把会话常量、注册表行与被内联者烘进代码；开口版只依赖形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Full,
    Open,
}

/// 一条版本前提及其来历：`through` 为空是函数自己用到的，否则随这个被内联者带进来。
#[derive(Clone, Debug)]
pub struct Sourced {
    pub premise: Premise,
    pub through: Option<Id>,
}

/// 按版本种类展开各区域的前提。全速版按内联后的记录取被内联者，每个被内联者的
/// 身份、折叠位点与用到的事实各记一份，并标明来历；被内联的调用不再记 `Callee`。
pub fn version_premises(
    program: &Program,
    own: &Names<faux_mid::facts::Record>,
    merged: &Names<faux_mid::facts::Record>,
    intrinsics: &Names<BTreeSet<Id>>,
    flavor: Flavor,
    value: impl Fn(&Fact) -> Option<Id>,
) -> Names<Vec<Sourced>> {
    let extra = |region: &Id| {
        intrinsics
            .get(region)
            .into_iter()
            .flatten()
            .flat_map(|decl| [Fact::Body(decl.clone()), Fact::Layers(decl.clone())])
            .collect::<Vec<_>>()
    };
    own.iter()
        .map(|(region, record)| {
            if flavor == Flavor::Open {
                let list = expand_open(program, region, record, &extra(region), &value)
                    .into_iter()
                    .map(|premise| Sourced { premise, through: None })
                    .collect();
                return (region.clone(), list);
            }
            let combined = &merged[region];
            let inlined = combined
                .used()
                .iter()
                .filter_map(|fact| match fact {
                    Fact::Region(callee) | Fact::Shape(callee)
                        if callee != region && own.contains_key(callee) =>
                    {
                        Some(callee.clone())
                    }
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            let kept = |premise: &Premise| match &premise.key {
                Fact::Callee(_) => combined.used().contains(&premise.key),
                _ => true,
            };
            let mut seen = BTreeSet::new();
            let mut list = vec![];
            for (through, source) in std::iter::once((None, region))
                .chain(inlined.iter().map(|callee| (Some(callee.clone()), callee)))
            {
                for premise in expand_with(program, source, &own[source], &extra(source), &value) {
                    if kept(&premise) && seen.insert(premise.key.clone()) {
                        list.push(Sourced {
                            premise,
                            through: through.clone(),
                        });
                    }
                }
            }
            (region.clone(), list)
        })
        .collect()
}

/// 当前版本的语义前提可能来自新增声明，也可能因撤销而消失。
/// 不能用旧版本事实覆盖空缺，或仅回放本次发布物里的织入差异。
pub fn semantic_values(
    loaded: &super::Loaded,
    versions: &Names<Version>,
) -> BTreeMap<Fact, Id> {
    let current = session(loaded, Some(&Names::new()));
    let keys = versions.values().flat_map(|v| &v.requires)
        .map(|p| &p.key).filter(|k| !crate::backend_fact(k)).collect::<BTreeSet<_>>();
    keys.into_iter().filter_map(|k| current.get(k).map(|v| (k.clone(), v))).collect()
}

pub(crate) fn backend_values(
    loaded: &super::Loaded,
    versions: &Names<Version>,
) -> BTreeMap<Fact, Id> {
    let mut shapes = None;
    let mut recursive = None;
    let mut out = BTreeMap::new();
    for version in versions.values() {
        for premise in &version.requires {
            if !crate::backend_fact(&premise.key)
                || matches!(
                    &premise.key,
                    Fact::Abi(_) | Fact::Handler(_) | Fact::Direct(_)
                )
            {
                continue;
            }
            let value = match &premise.key {
                Fact::Region(region) => loaded
                    .program
                    .regions
                    .get(region)
                    .map(|body| resume::region_schema(body)),
                Fact::Shape(region) => {
                    let shapes = shapes.get_or_insert_with(|| shape_values(loaded));
                    shapes.get(region).cloned()
                }
                Fact::Recursive(region) => recursive_value(&loaded.program, region, &mut recursive),
                key => fact_value(&loaded.program, key),
            };
            if let Some(value) = value {
                out.insert(premise.key.clone(), value);
            }
        }
    }
    out
}

fn session<'a>(loaded: &'a super::Loaded, shapes: Option<&Names<String>>) -> Session<'a> {
    Session {
        program: &loaded.program,
        changes: &loaded.changes,
        sites: folded_sites(loaded),
        shapes: shapes.cloned().unwrap_or_else(|| shape_values(loaded)),
        decls: &loaded.linked.decls,
        domains: &loaded.linked.domains,
        tables: &loaded.tables,
    }
}

pub(crate) fn versions_for_loaded(
    loaded: &super::Loaded,
    flavor: Flavor,
) -> Result<Names<Vec<Sourced>>, String> {
    let session = session(loaded, None);
    let (module, own) = faux_mid::build::module_with(&loaded.program, &session)?;
    let merged = match flavor {
        Flavor::Full => faux_mid::inline::full_records(&module, own.clone())?,
        Flavor::Open => own.clone(),
    };
    Ok(version_premises(
        &loaded.program,
        &own,
        &merged,
        &intrinsic_callees(loaded),
        flavor,
        |key| session.get(key),
    ))
}

pub(crate) fn for_loaded(
    loaded: &super::Loaded,
    shapes: Option<&Names<String>>,
) -> Result<Names<Vec<Premise>>, String> {
    let session = session(loaded, shapes);
    let (_, records) = faux_mid::build::module_with(&loaded.program, &session)?;
    Ok(records
        .into_iter()
        .map(|(region, record)| {
            let premises = expand(&loaded.program, &region, &record, |key| session.get(key));
            (region, premises)
        })
        .collect())
}

fn shape_values(loaded: &super::Loaded) -> Names<String> {
    let sleeps = sleepers(&loaded.program);
    loaded
        .program
        .regions
        .keys()
        .map(|name| (name.clone(), table_shape(&loaded.program, name, &sleeps)))
        .collect()
}

fn sleepers(program: &Program) -> BTreeSet<Id> {
    let mut set = BTreeSet::new();
    loop {
        let size = set.len();
        for (name, region) in &program.regions {
            if region
                .steps
                .iter()
                .any(|step| matches!(step.op, ExecOp::Yield))
                || region.steps.iter().any(|step| match &step.op {
                    ExecOp::Call(_, target, _) => set.contains(target),
                    ExecOp::Next(..) => region
                        .header
                        .lower
                        .as_ref()
                        .is_some_and(|target| set.contains(target)),
                    _ => false,
                })
            {
                set.insert(name.clone());
            }
        }
        if size == set.len() {
            return set;
        }
    }
}

/// 与原生读表版相同的形状摘要；常量值在这里只保留布局决定的部分。
fn table_shape(program: &Program, name: &str, sleeps: &BTreeSet<Id>) -> String {
    let mut region = program.regions[name].clone();
    let types: BTreeMap<&str, &Ty> = region
        .header
        .slots
        .iter()
        .map(|(key, ty)| (key.as_str(), ty))
        .chain(
            region
                .header
                .signature
                .params
                .iter()
                .map(|(key, ty)| (key.as_str(), ty)),
        )
        .collect();
    for step in &mut region.steps {
        match &mut step.op {
            ExecOp::Int(_, value) => *value = 0,
            ExecOp::Const(dst, value) => {
                if let Some(Ty::Value(layout)) = types.get(dst.as_str()) {
                    *value = placeholder(&program.config.layouts, layout, value);
                }
            }
            ExecOp::OpenFrozen(_, _, items) => items.clear(),
            ExecOp::RegistryLookup(_, _, rows) => rows.clear(),
            _ => {}
        }
    }
    let representations: BTreeMap<_, _> = region
        .header
        .slots
        .values()
        .chain(region.header.signature.params.iter().map(|(_, ty)| ty))
        .filter_map(|ty| match ty {
            Ty::Value(id) | Ty::Maybe(id) | Ty::Inout(id) | Ty::ReadOnly(id) => Some(id),
            _ => None,
        })
        .filter_map(|id| {
            let layout = &program.config.layouts[id];
            scalar(layout).then(|| {
                let representation = match layout {
                    Layout::RegistryId(_) => Layout::RegistryId(Default::default()),
                    layout => layout.clone(),
                };
                (id, representation)
            })
        })
        .collect();
    let targets: Vec<_> = region
        .steps
        .iter()
        .filter_map(|step| match &step.op {
            ExecOp::Call(_, target, _)
            | ExecOp::Start(target, _)
            | ExecOp::Schedule(target, ..) => Some(target),
            ExecOp::Next(..) => region.header.lower.as_ref(),
            _ => None,
        })
        .map(|target| {
            (
                target,
                &program.regions[target].header.signature,
                sleeps.contains(target),
            )
        })
        .collect();
    resume::digest(
        &serde_json::to_vec(&(
            "native.table.2",
            resume::region_schema(&region),
            representations,
            targets,
            sleeps.contains(name),
        ))
        .unwrap(),
    )
}

fn scalar(layout: &Layout) -> bool {
    matches!(
        layout,
        Layout::Bool
            | Layout::Entity
            | Layout::I32
            | Layout::I64
            | Layout::Number(_)
            | Layout::RegistryId(_)
            | Layout::Snapshot
    )
}

fn placeholder(
    layouts: &Names<Layout>,
    layout: &str,
    value: &serde_json::Value,
) -> serde_json::Value {
    fn walk(layouts: &Names<Layout>, layout: &str, value: &serde_json::Value) -> serde_json::Value {
        match &layouts[layout] {
            Layout::Record(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(key, ty)| (key.clone(), walk(layouts, ty, &value[key])))
                    .collect(),
            ),
            Layout::Sum(arms) => {
                let (tag, payload) = value
                    .as_object()
                    .and_then(|fields| fields.into_iter().next())
                    .map_or(
                        (String::new(), &serde_json::Value::Null),
                        |(tag, payload)| (tag.clone(), payload),
                    );
                match arms.get(&tag) {
                    Some(ty) => serde_json::json!({tag: walk(layouts, ty, payload)}),
                    None => serde_json::Value::Null,
                }
            }
            Layout::Array(item) | Layout::FixedArray(item, _) => serde_json::Value::Array(
                value
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|value| walk(layouts, item, value))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            Layout::Map(_, item) => serde_json::Value::Object(
                value
                    .as_object()
                    .map(|map| {
                        map.iter()
                            .map(|(key, value)| (key.clone(), walk(layouts, item, value)))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            Layout::RegistryId(entries) => {
                serde_json::Value::String(entries.first().cloned().unwrap_or_default())
            }
            Layout::Text | Layout::SaveTicket => serde_json::Value::String(String::new()),
            Layout::Bool => serde_json::Value::Bool(false),
            Layout::Snapshot => serde_json::Value::Null,
            _ => serde_json::Value::from(0u64),
        }
    }
    walk(layouts, layout, value)
}
