use super::{Image, Program, Region, successors};
use crate::selection::{Rejection, publish, summarize};
use faux_exec::{
    abi::{
        Binding, Domain, EntryKey, EntryKind, Fact, Layout, Meter, Names, Premise, SessionPlan, Ty,
        Version,
    },
    ir::Op,
};
use faux_pipeline::{Loaded, resume::region_schema};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct Audit {
    pub plan: SessionPlan,
    pub versions: Names<Version>,
    pub signed: usize,
    pub table: Vec<EntryKey>,
    pub table_due_to_data: Vec<EntryKey>,
    pub interpreted_due_to_code: Vec<EntryKey>,
    pub interpreted_due_to_data: Vec<EntryKey>,
    pub checked: usize,
    pub without_candidate: Vec<EntryKey>,
    pub rejections: Vec<Rejection>,
}

impl Audit {
    pub fn summary(&self) -> String {
        let mut text = format!(
            "调用入口审计（未执行）：全速 {}，读表 {}，解释 {}，其中无候选 {}\n",
            self.signed - self.table.len(),
            self.table.len(),
            self.checked,
            self.without_candidate.len()
        );
        for (label, entries) in [
            ("数据或常量变化：换读表版", Some(&self.table_due_to_data)),
            ("代码补丁：进解释器", Some(&self.interpreted_due_to_code)),
            (
                "数据或布局变化：读表候选不可用（后端欠账）",
                Some(&self.interpreted_due_to_data),
            ),
            ("其余原因：换读表版或进解释器", None),
        ] {
            text.push_str(label);
            text.push('\n');
            text.push_str(&summarize(self.rejections.iter().filter(|r| {
                if let Some(entries) = entries {
                    entries.contains(&r.entry)
                } else {
                    !self.table_due_to_data.contains(&r.entry)
                        && !self.interpreted_due_to_code.contains(&r.entry)
                        && !self.interpreted_due_to_data.contains(&r.entry)
                }
            })));
        }
        for entry in &self.without_candidate {
            text.push_str(&format!("{}：本体镜像没有此候选\n", entry.region));
        }
        text
    }
}

fn definition(region: &Region, name: &str) -> String {
    region
        .steps
        .first()
        .and_then(|step| serde_json::from_str::<(String, String, Vec<Value>)>(&step.site.node).ok())
        .map_or_else(|| name.to_owned(), |(decl, _, _)| decl)
}

fn premises(program: &Program, region: &Region) -> BTreeMap<String, Layout> {
    let signature = &region.header.signature;
    let mut pending = vec![signature.result.clone()];
    for ty in region
        .header
        .slots
        .values()
        .chain(signature.params.iter().map(|(_, ty)| ty))
    {
        match ty {
            Ty::Value(id)
            | Ty::Maybe(id)
            | Ty::Inout(id)
            | Ty::ReadOnly(id)
            | Ty::Cursor(id)
            | Ty::InputCursor(id)
            | Ty::FrozenCursor(id)
            | Ty::ArrayCursor(id, _) => pending.push(id.clone()),
            Ty::EntityCursor(ids) => pending.extend(ids.iter().cloned()),
            Ty::QueryCursor(ids, _) => pending.extend(ids.iter().map(|(id, _)| id.clone())),
        }
    }
    for step in &region.steps {
        match &step.op {
            Op::Resource(_, id)
            | Op::Component(_, _, id)
            | Op::ProbeComponent(_, _, id)
            | Op::ProbeComponentPlace(_, _, id, ..)
            | Op::Attach(_, id, _)
            | Op::DetachEntity(_, id)
            | Op::EntityComponent(_, _, id, _)
            | Op::Install(_, id, _)
            | Op::Detach(_, id)
            | Op::Open(_, id)
            | Op::Events(_, id)
            | Op::OpenInputs(_, id)
            | Op::OpenFrozen(_, id, _)
            | Op::Emit(id, _) => pending.push(id.clone()),
            Op::OpenEntities(_, ids) => pending.extend(ids.iter().cloned()),
            Op::OpenQuery(_, ids, _) => pending.extend(ids.iter().map(|(id, _)| id.clone())),
            _ => (),
        }
    }
    let mut used = BTreeMap::new();
    let mut seen = BTreeSet::new();
    while let Some(key) = pending.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some((layout, _)) = program.config.resources.get(&key) {
            if layout != &key {
                pending.push(layout.clone());
            }
        }
        if let Some(layout) = program.config.components.get(&key) {
            if layout != &key {
                pending.push(layout.clone());
            }
        }
        if let Some(layout) = program.config.layouts.get(&key) {
            match layout {
                Layout::Record(fields) | Layout::Sum(fields) => {
                    pending.extend(fields.values().cloned())
                }
                Layout::Array(item) | Layout::FixedArray(item, _) | Layout::Map(item) => {
                    pending.push(item.clone())
                }
                Layout::RegistryMap(id, item) => pending.extend([id.clone(), item.clone()]),
                _ => (),
            }
            used.insert(key, layout.clone());
        }
    }
    used
}

fn handler(program: &Program, name: &str) -> String {
    let region = &program.regions[name];
    let signatures: Vec<_> = region
        .steps
        .iter()
        .filter_map(|step| match &step.op {
            Op::Start(target, _) | Op::Schedule(target, ..) => {
                Some((target, &program.regions[target].header.signature))
            }
            _ => None,
        })
        .collect();
    faux_pipeline::resume::digest(
        &serde_json::to_vec(&(
            "native.dynamic.1",
            region_schema(region),
            signatures,
            premises(program, region),
        ))
        .unwrap(),
    )
}

fn calls(region: &Region) -> BTreeSet<String> {
    let sites = region
        .steps
        .iter()
        .enumerate()
        .map(|(pc, step)| (step.site.clone(), pc))
        .collect();
    let mut targets = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![0];
    while let Some(pc) = pending.pop() {
        if !seen.insert(pc) {
            continue;
        }
        let op = &region.steps[pc].op;
        match op {
            Op::Call(_, target, _) => {
                targets.insert(target.clone());
            }
            Op::Next(..) => targets.extend(region.header.lower.clone()),
            _ => (),
        }
        pending.extend(successors(op, pc, &sites));
    }
    targets
}

pub fn audit(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    domains: &Names<Domain>,
    folded_constants: &BTreeMap<(String, String), (String, String)>,
) -> Result<Audit, String> {
    audit_versions(baseline, current, image, None, domains, folded_constants)
}

/// 读表版的常量占位：值本身走字表，摘要只保留布局所决定的那一部分。
/// 与 `Op::Int` 的归零同义——文本换成空串、注册表条目换成首个条目、数值与布尔归零。
fn placeholder(layouts: &faux_exec::abi::Names<Layout>, layout: &str, value: &Value) -> Value {
    fn walk(layouts: &faux_exec::abi::Names<Layout>, layout: &str, value: &Value) -> Value {
        match &layouts[layout] {
            Layout::Record(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, ty)| (key.clone(), walk(layouts, ty, &value[key])))
                    .collect(),
            ),
            Layout::Sum(arms) => {
                let (tag, payload) = value
                    .as_object()
                    .and_then(|fields| fields.into_iter().next())
                    .map_or((String::new(), &Value::Null), |(tag, payload)| (tag.clone(), payload));
                match arms.get(&tag) {
                    Some(ty) => serde_json::json!({tag: walk(layouts, ty, payload)}),
                    None => Value::Null,
                }
            }
            Layout::Array(item) | Layout::FixedArray(item, _) => Value::Array(
                value
                    .as_array()
                    .map(|items| items.iter().map(|item_value| walk(layouts, item, item_value)).collect())
                    .unwrap_or_default(),
            ),
            Layout::Map(item) | Layout::RegistryMap(_, item) => Value::Object(
                value
                    .as_object()
                    .map(|map| map.iter().map(|(key, item_value)| (key.clone(), walk(layouts, item, item_value))).collect())
                    .unwrap_or_default(),
            ),
            Layout::RegistryId(entries) => Value::String(entries.first().cloned().unwrap_or_default()),
            Layout::Text | Layout::SaveTicket => Value::String(String::new()),
            Layout::Bool => Value::Bool(false),
            Layout::Snapshot => Value::Null,
            _ => Value::from(0u64),
        }
    }
    walk(layouts, layout, value)
}

fn table_shape(program: &Program, name: &str, sleeps: &BTreeSet<String>) -> String {
    let mut region = program.regions[name].clone();
    let types: BTreeMap<&str, &Ty> = region
        .header
        .slots
        .iter()
        .map(|(key, ty)| (key.as_str(), ty))
        .chain(region.header.signature.params.iter().map(|(key, ty)| (key.as_str(), ty)))
        .collect();
    for step in &mut region.steps {
        match &mut step.op {
            Op::Int(_, value) => *value = 0,
            // 读表版把常量值取成占位，形状与具体值无关；值本身由字表承担。
            Op::Const(dst, value) => {
                if let Some(Ty::Value(layout)) = types.get(dst.as_str()) {
                    let replacement = placeholder(&program.config.layouts, layout, value);
                    *value = replacement;
                }
            }
            Op::OpenFrozen(_, _, items) => items.clear(),
            Op::RegistryLookup(_, _, rows) => rows.clear(),
            _ => (),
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
            super::scalar(layout).then(|| {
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
            Op::Call(_, target, _) | Op::Start(target, _) | Op::Schedule(target, ..) => {
                Some(target)
            }
            Op::Next(..) => region.header.lower.as_ref(),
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
    faux_pipeline::resume::digest(
        &serde_json::to_vec(&(
            "native.table.2",
            region_schema(&region),
            representations,
            targets,
            sleeps.contains(name),
        ))
        .unwrap(),
    )
}

fn body_facts(region: &Region, name: &str) -> [Fact; 3] {
    let decl = definition(region, name);
    [
        Fact::Body(decl.clone()),
        Fact::Layers(decl.clone()),
        Fact::Effects(decl),
    ]
}

pub struct TableCandidates {
    pub image: Image,
}

/// 读表版只从本体程序 AOT 降级，和全速版同属一份镜像；装载时不按会话程序重新降级。
/// 记录被模组扩展、读表形状因而变了的函数，读表版的形状事实不成立，由快速 VM 执行。
pub fn lower_session_tables(baseline: &Loaded, roots: &[String], sealed: &Image) -> Result<TableCandidates, String> {
    Ok(TableCandidates { image: super::lower_table(&baseline.program, roots, sealed)? })
}

pub fn audit_session_tables(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table: &TableCandidates,
    domains: &Names<Domain>,
    folded_constants: &BTreeMap<(String, String), (String, String)>,
) -> Result<Audit, String> {
    audit_session_tables_with_regions(baseline, current, image, table, domains, folded_constants, false)
}

pub fn audit_session_tables_with_regions(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table: &TableCandidates,
    domains: &Names<Domain>,
    folded_constants: &BTreeMap<(String, String), (String, String)>,
    shared_regions: bool,
) -> Result<Audit, String> {
    audit_candidates(
        baseline,
        current,
        image,
        Some(&table.image),
        domains,
        folded_constants,
        shared_regions,
    )
}

pub fn audit_versions(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table_image: Option<&Image>,
    domains: &Names<Domain>,
    folded_constants: &BTreeMap<(String, String), (String, String)>,
) -> Result<Audit, String> {
    audit_candidates(
        baseline,
        current,
        image,
        table_image,
        domains,
        folded_constants,
        false,
    )
}

fn audit_candidates(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table_image: Option<&Image>,
    domains: &Names<Domain>,
    folded_constants: &BTreeMap<(String, String), (String, String)>,
    shared_regions: bool,
) -> Result<Audit, String> {
    let entry = |name: &str| EntryKey {
        region: name.into(),
        instance: vec![],
        domain: name
            .split_once("::")
            .and_then(|(pkg, _)| domains.get(pkg))
            .cloned()
            .unwrap_or(Domain::Sim),
        kind: EntryKind::Call,
        meter: Meter::Base,
    };
    let mut candidates: BTreeMap<_, Vec<_>> = current
        .program
        .regions
        .keys()
        .map(|name| (entry(name), vec![]))
        .collect();
    let mut versions = Names::new();
    let mut facts: BTreeMap<_, _> = baseline
        .changes
        .iter()
        .map(|change| (change.key.clone(), change.after.clone()))
        .collect();
    let mut handlers: Names<String> = current
        .program
        .regions
        .keys()
        .map(|name| {
            (
                format!("{name}/执行形与布局"),
                handler(&current.program, name),
            )
        })
        .collect();
    for (name, index) in &image.symbols {
        let key = entry(name);
        let Some(list) = candidates.get_mut(&key) else {
            continue;
        };
        let region = &baseline.program.regions[name];
        let symbol = format!("region{index}");
        let used = premises(&baseline.program, region);
        let mut semantic = body_facts(region, name).to_vec();
        // 折叠常量的位点映射挂在 `Const` 的位点上（字面量不是伪资源）。
        for step in &region.steps {
            if !matches!(step.op, Op::Const(..)) {
                continue;
            }
            if let Ok((decl, node, _)) =
                serde_json::from_str::<(String, String, Vec<Value>)>(&step.site.node)
                && let Some((constant, value)) = folded_constants.get(&(decl, node))
            {
                let fact = Fact::Constant(constant.clone());
                facts.insert(fact.clone(), value.clone());
                semantic.push(fact);
            }
        }
        for layout in used.keys() {
            semantic.push(Fact::Layout(layout.clone()));
            semantic.push(Fact::Variants(layout.clone()));
            if let Some(registry) = layout
                .strip_prefix("Id<")
                .and_then(|name| name.strip_suffix('>'))
            {
                semantic.push(Fact::Registry(registry.into()));
            }
        }
        semantic.sort();
        semantic.dedup();
        let mut requires = vec![Premise {
            key: Fact::Handler(format!("{name}/执行形与布局")),
            expected: handler(&baseline.program, name),
        }];
        requires.extend(semantic.into_iter().map(|key| {
            let expected = facts
                .entry(key.clone())
                .or_insert_with(|| {
                    current
                        .changes
                        .iter()
                        .find(|change| change.key == key)
                        .map_or_else(|| "未织入".into(), |change| change.before.clone())
                })
                .clone();
            Premise { key, expected }
        }));
        let direct_edges = calls(region)
            .into_iter()
            .map(|target| {
                let target_index = image.symbols[&target];
                (entry(&target), format!("region{target_index}"))
            })
            .collect();
        list.push(symbol.clone());
        versions.insert(
            symbol.clone(),
            Version {
                symbol,
                entry: key,
                requires,
                direct_edges,
            },
        );
    }
    if let Some(table) = table_image {
        let baseline_sleep = super::sleepers(&baseline.program);
        let current_sleep = super::sleepers(&current.program);
        let mut expected = BTreeMap::new();
        for name in table
            .symbols
            .keys()
            .filter(|name| current.program.regions.contains_key(*name))
        {
            let key = format!("{name}/读表执行形与字表示");
            let after = table_shape(&current.program, name, &current_sleep);
            let before = table_shape(&baseline.program, name, &baseline_sleep);
            expected.insert(name.clone(), before);
            handlers.insert(key, after);
        }
        for (name, before) in expected {
            let key = entry(&name);
            let symbol = format!("region{}", table.symbols[&name]);
            let list = candidates.get_mut(&key).unwrap();
            // 该宿主的区域借用只在读表入口可用；独立封闭镜像不换入口。
            if shared_regions && name == super::SHARE {
                list.insert(0, symbol.clone());
            } else {
                list.push(symbol.clone());
            }
            let mut requires = vec![Premise {
                key: Fact::Handler(format!("{name}/读表执行形与字表示")),
                expected: before,
            }];
            requires.extend(
                body_facts(&baseline.program.regions[&name], &name)
                    .into_iter()
                    .map(|key| {
                        let expected = facts
                            .entry(key.clone())
                            .or_insert_with(|| {
                                current
                                    .changes
                                    .iter()
                                    .find(|change| change.key == key)
                                    .map_or_else(|| "未织入".into(), |change| change.before.clone())
                            })
                            .clone();
                        Premise { key, expected }
                    }),
            );
            versions.insert(
                symbol.clone(),
                Version {
                    symbol,
                    entry: key,
                    requires,
                    direct_edges: vec![],
                },
            );
        }
    }
    let rejections = publish(
        current,
        &candidates,
        &versions,
        &Names::new(),
        &handlers,
        &facts,
    )?;
    let plan = current.backend_plan().unwrap().clone();
    let signed = plan
        .entries
        .iter()
        .filter(|(_, binding)| matches!(binding, Binding::Signed(_)))
        .count();
    let table: Vec<_> = plan
        .entries
        .iter()
        .filter_map(|(entry, binding)| {
            let index = table_image?.symbols.get(&entry.region)?;
            matches!(binding, Binding::Signed(symbol) if symbol == &format!("region{index}"))
                .then(|| entry.clone())
        })
        .collect();
    let causes = |entry: &EntryKey, predicate: fn(&Fact) -> bool| {
        rejections
            .iter()
            .filter(|rejection| rejection.entry == *entry)
            .any(|rejection| {
                rejection
                    .changes
                    .iter()
                    .any(|change| predicate(&change.key))
            })
    };
    let data_cause = |fact: &Fact| {
        matches!(
            fact,
            Fact::Constant(_) | Fact::Registry(_) | Fact::Layout(_) | Fact::Variants(_)
        )
    };
    let code_cause =
        |fact: &Fact| matches!(fact, Fact::Body(_) | Fact::Layers(_) | Fact::Effects(_));
    Ok(Audit {
        checked: plan.entries.len() - signed,
        signed,
        table_due_to_data: table
            .iter()
            .filter(|entry| causes(entry, data_cause))
            .cloned()
            .collect(),
        interpreted_due_to_code: plan
            .entries
            .iter()
            .filter_map(|(entry, binding)| {
                (matches!(binding, Binding::CheckedCode(_)) && causes(entry, code_cause))
                    .then(|| entry.clone())
            })
            .collect(),
        interpreted_due_to_data: plan
            .entries
            .iter()
            .filter_map(|(entry, binding)| {
                (matches!(binding, Binding::CheckedCode(_))
                    && table_image.is_some_and(|image| image.symbols.contains_key(&entry.region))
                    && causes(entry, data_cause)
                    && !causes(entry, code_cause))
                .then(|| entry.clone())
            })
            .collect(),
        table,
        plan,
        versions,
        rejections,
        without_candidate: candidates
            .into_iter()
            .filter_map(|(entry, versions)| versions.is_empty().then_some(entry))
            .collect(),
    })
}
