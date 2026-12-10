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
            Fact::Callee(_)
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
            if !matches!(step.op, ExecOp::Const(..) | ExecOp::RegistryLookup(..)) {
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

fn scan_nodes(owner: &str, nodes: &[faux::core::Node], out: &mut BTreeMap<(String, String), Fact>) {
    for node in nodes {
        let fact = match &node.op {
            faux::core::Op::Constant { id } => Some(Fact::Constant(key(id))),
            faux::core::Op::RegistryGet { id } | faux::core::Op::EntryId { registry: id, .. } => {
                Some(Fact::Registry(key(id)))
            }
            _ => None,
        };
        if let Some(fact) = fact {
            out.insert((owner.to_owned(), node.key.clone()), fact);
        }
    }
}

/// 设计事实表中由执行形直接决定的值。
pub fn fact_value(program: &Program, key: &Fact) -> Option<Id> {
    match key {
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
    use serde_json::json;
    Some(match program.config.layouts.get(layout)? {
        Layout::Record(fields) => json!({
            "Record": fields
                .iter()
                .map(|(name, ty)| (name.clone(), expanded_layout(program, ty)))
                .collect::<BTreeMap<_, _>>()
        }),
        Layout::Sum(arms) => json!({
            "Sum": arms
                .iter()
                .map(|(name, ty)| (name.clone(), expanded_layout(program, ty)))
                .collect::<BTreeMap<_, _>>()
        }),
        Layout::Array(item) => json!({"Array": expanded_layout(program, item)}),
        Layout::Map(item) => json!({"Map": expanded_layout(program, item)}),
        Layout::FixedArray(item, len) => {
            json!({"FixedArray": [expanded_layout(program, item), len]})
        }
        Layout::RegistryMap(key, item) => {
            json!({"RegistryMap": [expanded_layout(program, key), expanded_layout(program, item)]})
        }
        other => serde_json::to_value(other).ok()?,
    })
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
        Layout::Record(fields) | Layout::Sum(fields) => {
            for ty in fields.values() {
                reach(program, ty, out);
            }
        }
        Layout::Array(item) | Layout::FixedArray(item, _) | Layout::Map(item) => {
            reach(program, item, out)
        }
        Layout::RegistryMap(key, item) => {
            reach(program, key, out);
            reach(program, item, out);
        }
        _ => {}
    }
}

fn layout_facts(program: &Program, layout: &Id) -> Vec<Fact> {
    if matches!(program.config.layouts.get(layout), Some(Layout::Sum(_))) {
        return vec![Fact::Variants(layout.clone())];
    }
    let mut out = vec![Fact::Layout(layout.clone())];
    if matches!(
        program.config.layouts.get(layout),
        Some(Layout::RegistryId(_))
    ) && let Some(registry) = layout
        .strip_prefix("Id<")
        .and_then(|name| name.strip_suffix('>'))
    {
        out.push(Fact::Registry(registry.to_owned()));
    }
    out
}

/// `Whole` 的伴随事实，记录取 `Layout`，和型取 `Variants`，注册表标识另带 `Registry`。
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
        for ty in fields.range(..field.clone()).map(|(_, ty)| ty) {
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

fn definition(program: &Program, region: &Id) -> Id {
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

pub fn identity_because(decl: &Id, folded: &[Fact]) -> Vec<Fact> {
    let mut out = vec![
        Fact::Body(decl.clone()),
        Fact::Layers(decl.clone()),
        Fact::Effects(decl.clone()),
    ];
    out.extend_from_slice(folded);
    out
}

/// 展开一个区域的记录；没有值的事实不产出前提。
pub fn expand(
    program: &Program,
    region: &Id,
    record: &faux_mid::facts::Record,
    value: impl Fn(&Fact) -> Option<Id>,
) -> Vec<Premise> {
    let mut out = vec![];
    let folded = record
        .sites()
        .iter()
        .map(|(_, fact)| fact.clone())
        .collect::<Vec<_>>();
    if let Some(key) = record.identity_key() {
        let mut causes = identity_because(&definition(program, region), &folded);
        for used in record.used() {
            match used {
                Fact::Whole(layout) => causes.extend(whole_because(program, layout)),
                Fact::Offset(layout, field) => {
                    causes.extend(offset_because(program, layout, field))
                }
                Fact::Field(layout, field) => causes.extend(field_because(layout, field)),
                Fact::Closed(sum) => causes.extend(closed_because(sum)),
                _ => {}
            }
        }
        let unique = causes
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if let Some(expected) = value(key) {
            out.push(Premise::with_causes(key.clone(), expected, unique));
        }
    }
    for key in record.used() {
        if matches!(key, Fact::Region(_) | Fact::Shape(_)) {
            continue;
        }
        let Some(expected) = value(key) else {
            continue;
        };
        let because = match key {
            Fact::Whole(layout) => whole_because(program, layout),
            Fact::Offset(layout, field) => offset_because(program, layout, field),
            Fact::Field(layout, field) => field_because(layout, field),
            Fact::Closed(sum) => closed_because(sum),
            Fact::Callee(entry) => callee_because(program, entry),
            _ => vec![],
        };
        out.push(Premise::with_causes(key.clone(), expected, because));
    }
    out
}

pub(crate) fn backend_values(
    loaded: &super::Loaded,
    versions: &Names<Version>,
) -> BTreeMap<Fact, Id> {
    let mut shapes = None;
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
                key => fact_value(&loaded.program, key),
            };
            if let Some(value) = value {
                out.insert(premise.key.clone(), value);
            }
        }
    }
    out
}

pub(crate) fn for_loaded(
    loaded: &super::Loaded,
    shapes: Option<&Names<String>>,
) -> Result<Names<Vec<Premise>>, String> {
    let shapes = shapes.cloned().unwrap_or_else(|| shape_values(loaded));
    let session = Session {
        program: &loaded.program,
        changes: &loaded.changes,
        sites: folded_sites(loaded),
        shapes,
        decls: &loaded.linked.decls,
        domains: &loaded.linked.domains,
        tables: &loaded.tables,
    };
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
            Layout::Map(item) | Layout::RegistryMap(_, item) => serde_json::Value::Object(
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
