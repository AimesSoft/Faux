use super::{Fallback, Image, Region, successors};
use crate::selection::{Rejection, publish_available, summarize};
use faux_exec::{
    abi::{Binding, Domain, EntryKey, EntryKind, Fact, Meter, Names, SessionPlan, Version},
    ir::{Op, Program},
};
use faux_pipeline::{
    Loaded,
    premises::{Flavor, Sourced},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 落选归因的三类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// 真依赖：变化属于函数自己，或它自己折进来的常量、注册表与用到的布局。
    Own,
    /// 内联依赖：变化属于被内联者或直接调用的被调者；缺一个不依赖它们的版本。
    Inlined,
    /// 没有候选：函数自己的代码被补丁改了，本体版本都不能用，进解释器。
    NoCandidate,
}

/// 一个候选版本落选的归因。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub function: String,
    /// `full` 全速版，`table` 读表版。
    pub version: String,
    pub cause: Cause,
    /// 不成立的前提。
    pub facts: Vec<Fact>,
    /// 内联依赖经过的函数。
    pub through: Vec<String>,
    /// 造成变化的补丁、扩展或生成器。
    pub patches: Vec<String>,
}

/// 归因报告：本体函数最终用哪种版本，以及每个落选候选的归因。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// 函数 → `full`、`table` 或 `interpreter`。
    pub placement: BTreeMap<String, String>,
    pub attributions: Vec<Attribution>,
    /// 镜像里没有用上优化形的区域版本及原因。
    #[serde(default)]
    pub fallbacks: Vec<Fallback>,
}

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
    /// 有本体候选，但本会话的混合桥无法承接的入口。
    pub unavailable: Names<String>,
    pub rejections: Vec<Rejection>,
    /// 各版本前提的来历，与 `requires` 逐项对应：空是函数自己用到的，否则是带进它的被内联者。
    pub sources: Names<Vec<Option<String>>>,
    pub report: Report,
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
        let version = |name: &str| if name == "table" { "读表版" } else { "全速版" };
        let patches = |list: &[String]| {
            if list.is_empty() {
                "无直接补丁记录，检查依赖项或实现欠账".to_owned()
            } else {
                list.join("、")
            }
        };
        for (cause, label) in [
            (Cause::Own, "真依赖"),
            (Cause::Inlined, "内联依赖"),
            (Cause::NoCandidate, "没有候选：函数代码被补丁改了"),
        ] {
            text.push_str(label);
            text.push('\n');
            for item in self.report.attributions.iter().filter(|item| item.cause == cause) {
                let through = if item.through.is_empty() {
                    String::new()
                } else {
                    format!("，缺不依赖 {} 的版本", item.through.join("、"))
                };
                let facts = item.facts.iter().map(|fact| format!("{fact:?}")).collect::<Vec<_>>().join("、");
                text.push_str(&format!(
                    "{}：{}落选{through}；不成立 {facts}；{}\n",
                    item.function,
                    version(&item.version),
                    patches(&item.patches)
                ));
            }
        }
        text.push_str("退回执行形发射器\n");
        for item in &self.report.fallbacks {
            text.push_str(&format!("{}：{}没有用上优化形；{}\n", item.function, version(&item.version), item.reason));
        }
        text.push_str("逐条前提\n");
        text.push_str(&summarize(&self.rejections));
        for entry in &self.without_candidate {
            text.push_str(&format!("{}：本体镜像没有此候选\n", entry.region));
        }
        for (name, reason) in &self.unavailable {
            text.push_str(&format!("{name}：使用 VM，{reason}\n"));
        }
        text
    }
}

/// 按前提的来历把每个落选候选归到三类之一。
fn attribute(
    program: &faux_exec::ir::Program,
    rejections: &[Rejection],
    versions: &Names<Version>,
    sources: &Names<Vec<Option<String>>>,
    tables: &BTreeSet<String>,
) -> Vec<Attribution> {
    let mut grouped = BTreeMap::<(&str, &str), Vec<&Rejection>>::new();
    for item in rejections {
        grouped
            .entry((item.entry.region.as_str(), item.symbol.as_str()))
            .or_default()
            .push(item);
    }
    let owner = |id: &str| id.split_once('/').map_or(id, |(decl, _)| decl).to_owned();
    grouped
        .into_iter()
        .map(|((region, symbol), items)| {
            let decl = faux_pipeline::premises::definition(program, &region.to_owned());
            let requires = &versions[symbol].requires;
            let origin = |fact: &Fact| {
                requires
                    .iter()
                    .position(|premise| premise.key == *fact)
                    .and_then(|index| sources[symbol][index].clone())
            };
            let (mut code, mut own) = (false, false);
            let mut through = BTreeSet::new();
            let mut facts = BTreeSet::new();
            let mut patches = BTreeSet::new();
            for item in &items {
                facts.insert(item.fact.clone());
                for change in &item.changes {
                    patches.extend(
                        change.patch.split(',').filter(|name| !name.is_empty()).map(str::to_owned),
                    );
                }
                if let Fact::Direct(entry) = &item.fact {
                    through.insert(entry.region.clone());
                    continue;
                }
                if let Some(callee) = origin(&item.fact) {
                    through.insert(callee);
                    continue;
                }
                own |= item.changes.is_empty();
                for change in &item.changes {
                    match &change.key {
                        Fact::Body(id) | Fact::Layers(id) if owner(id) == decl => code = true,
                        Fact::Body(id) | Fact::Layers(id) | Fact::Effects(id) if owner(id) != decl => {
                            through.insert(owner(id));
                        }
                        _ => own = true,
                    }
                }
            }
            let cause = if code {
                Cause::NoCandidate
            } else if own {
                Cause::Own
            } else {
                Cause::Inlined
            };
            Attribution {
                function: region.to_owned(),
                version: if tables.contains(symbol) { "table" } else { "full" }.to_owned(),
                cause,
                facts: facts.into_iter().collect(),
                through: through.into_iter().collect(),
                patches: patches.into_iter().collect(),
            }
        })
        .collect()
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

/// 优先从宿主根寻找调用链。另行导出的函数也可单独进入，故不要求从某个系统可达。
/// 普通调用、下层、排队目标都使用本版绑定。由访问集截断递归。
pub(crate) fn coverage_error(program: &Program, roots: &[String], failures: &Names<String>) -> String {
    let mut pending = std::collections::VecDeque::new();
    let mut parent = Names::new();
    let entry = &program.config.entry;
    for root in roots.iter().chain([entry]).chain(program.config.before_resume.iter()) {
        if program.regions.contains_key(root) && !parent.contains_key(root) {
            parent.insert(root.clone(), None);
            pending.push_back(root.clone());
        }
    }
    while let Some(name) = pending.pop_front() {
        let region = &program.regions[&name];
        let mut targets = calls(region);
        for step in &region.steps {
            if let Op::Start(target, _) | Op::Schedule(target, ..) = &step.op {
                targets.insert(target.clone());
            }
        }
        for target in targets {
            if !parent.contains_key(&target) {
                parent.insert(target.clone(), Some(name.clone()));
                pending.push_back(target);
            }
        }
    }
    failures.iter().map(|(name, reason)| {
        let mut path = vec![name.as_str()];
        let mut origin = name;
        while let Some(Some(caller)) = parent.get(origin) {
            path.push(caller);
            origin = caller;
        }
        path.reverse();
        format!("{}（{}）", path.join(" → "), reason)
    }).collect::<Vec<_>>().join("、")
}

/// 未修改的制品必须有全部入口。检查调用表之前先找出所有缺失目标，避免按空索引链接。
pub(crate) fn verify_full_aot(program: &Program, roots: &[String], image: &Image) -> Result<(), String> {
    let mut missing = super::run::bridge_failures(program, image.symbols.keys());
    for name in program.regions.keys().filter(|name| !image.symbols.contains_key(*name)) {
        missing.insert(name.clone(), "无预编译符号".into());
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("AOT 缺少入口 {}", coverage_error(program, roots, &missing)))
    }
}

#[test]
fn missing_entries_show_call_and_layer_paths() {
    let mut program: Program = include_str!("../../../exec/samples/default.exec").parse().unwrap();
    let failures = Names::from([("echo".into(), "ABI".into())]);
    assert_eq!(coverage_error(&program, &[], &failures), "main → old → body → echo（ABI）");
    program.regions.get_mut("main").unwrap().steps[1].op = Op::Start("echo".into(), Names::new());
    assert_eq!(coverage_error(&program, &[], &failures), "main → echo（ABI）");
}

/// 动态和静态共享镜像都在当前程序上检查桥能力，再由发布器验证版本前提和直接边。
pub(crate) fn publish_candidates(
    current: &mut Loaded,
    image: &Image,
    candidates: &BTreeMap<EntryKey, Vec<String>>,
    versions: &Names<Version>,
    facts: &BTreeMap<Fact, String>,
) -> Result<(Vec<Rejection>, Names<String>), String> {
    let unavailable = if image.base_ids().is_some() {
        let names = candidates.iter().filter(|(_, list)| !list.is_empty()).map(|(key, _)| &key.region);
        super::run::bridge_failures(&current.program, names)
    } else {
        Names::new()
    };
    let rejections = publish_available(
        current, candidates, versions, &Names::new(), &Names::new(), facts, &unavailable,
    )?;
    Ok((rejections, unavailable))
}

pub fn audit(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    domains: &Names<Domain>,
) -> Result<Audit, String> {
    audit_versions(baseline, current, image, None, domains)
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
) -> Result<Audit, String> {
    audit_session_tables_with_regions(baseline, current, image, table, domains, false)
}

pub fn audit_session_tables_with_regions(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table: &TableCandidates,
    domains: &Names<Domain>,
    shared_regions: bool,
) -> Result<Audit, String> {
    audit_candidates(baseline, current, image, Some(&table.image), domains, shared_regions)
}

pub fn audit_versions(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table_image: Option<&Image>,
    domains: &Names<Domain>,
) -> Result<Audit, String> {
    audit_candidates(baseline, current, image, table_image, domains, false)
}

/// 候选版本的 `requires` 取自构建这份代码时优化器记下的前提：全速版是内联后的记录
/// （含被内联者的身份与折叠的常量），读表版是开口版的记录（只有形状与布局）。
/// 期望值是本体会话的事实；语义事实的本体值一并登记，发布时与本会话的值比较。
pub(crate) struct Candidates {
    pub entries: BTreeMap<EntryKey, Vec<String>>,
    pub versions: Names<Version>,
    pub facts: BTreeMap<Fact, String>,
    sources: Names<Vec<Option<String>>>,
    tables: BTreeSet<String>,
}

pub(crate) fn call_entry(name: &str, domains: &Names<Domain>) -> EntryKey {
    EntryKey {
        region: name.into(),
        instance: vec![],
        domain: name
            .split_once("::")
            .and_then(|(pkg, _)| domains.get(pkg))
            .cloned()
            .unwrap_or(Domain::Sim),
        kind: EntryKind::Call,
        meter: Meter::Base,
    }
}

pub(crate) fn collect_candidates(
    baseline: &Loaded,
    current: &Loaded,
    image: &Image,
    table_image: Option<&Image>,
    domains: &Names<Domain>,
    shared_regions: bool,
) -> Result<Candidates, String> {
    let entry = |name: &str| call_entry(name, domains);
    let mut candidates: BTreeMap<_, Vec<_>> = current
        .program
        .regions
        .keys()
        .map(|name| (entry(name), vec![]))
        .collect();
    let mut versions = Names::new();
    let mut sources = Names::new();
    let mut facts: BTreeMap<_, _> = baseline
        .changes
        .iter()
        .map(|change| (change.key.clone(), change.after.clone()))
        .collect();
    let mut add = |symbol: String,
                   key: EntryKey,
                   premises: &[Sourced],
                   direct_edges: Vec<(EntryKey, String)>,
                   facts: &mut BTreeMap<Fact, String>| {
        for sourced in premises {
            if !faux_pipeline::backend_fact(&sourced.premise.key) {
                facts
                    .entry(sourced.premise.key.clone())
                    .or_insert_with(|| sourced.premise.expected.clone());
            }
        }
        let mut through: Vec<_> = premises.iter().map(|item| item.through.clone()).collect();
        let mut requires: Vec<_> = premises.iter().map(|item| item.premise.clone()).collect();
        // 一个原本无环的函数也可能因被调者的修订而进入调用环。
        // 只有没有逻辑调用帧的实现依赖此负前提；环消失时原有续体仍然有效。
        if image.shared.is_some() && !image.heap_calls.contains(&key.region)
            && !calls(&baseline.program.regions[&key.region]).is_empty()
        {
            requires.push(faux_exec::abi::Premise::new(Fact::Recursive(key.region.clone()), "false".into()));
            through.push(None);
        }
        sources.insert(symbol.clone(), through);
        versions.insert(symbol.clone(), Version { symbol, entry: key, requires, direct_edges });
    };
    let mut full = baseline.version_premises(Flavor::Full)?;
    // 中端记录的形状会擦去字面量。全速入口和内联副本可能直接嵌入这些值，
    // 不能仅凭签名与形状复用。读表入口仍按形状复用，装载时重填本版数据。
    let baked: Names<_> = baseline.program.regions.iter()
        .filter(|(_, body)| body.steps.iter().any(|step| matches!(step.op,
            Op::Int(..) | Op::Const(..) | Op::RegistryLookup(..) | Op::OpenFrozen(..))))
        .map(|(name, body)| (name.clone(), faux_exec::resume::region_schema(body))).collect();
    for premises in full.values_mut() {
        let exact = premises.iter().filter_map(|source| {
            let Fact::Shape(name) = &source.premise.key else { return None; };
            let mut item = source.clone();
            item.premise.key = Fact::Region(name.clone());
            item.premise.expected = baked.get(name)?.clone();
            Some(item)
        }).collect::<Vec<_>>();
        premises.extend(exact);
    }
    for (name, index) in &image.symbols {
        let key = entry(name);
        let Some(list) = candidates.get_mut(&key) else {
            continue;
        };
        let symbol = format!("region{index}");
        let direct_edges = calls(&baseline.program.regions[name])
            .into_iter()
            .map(|target| {
                let target_index = image.symbols[&target];
                (entry(&target), format!("region{target_index}"))
            })
            .collect();
        list.push(symbol.clone());
        add(symbol, key, &full[name], direct_edges, &mut facts);
    }
    let mut tables = BTreeSet::new();
    if let Some(table) = table_image {
        let open = baseline.version_premises(Flavor::Open)?;
        for name in table
            .symbols
            .keys()
            .filter(|name| current.program.regions.contains_key(*name))
        {
            let key = entry(name);
            let symbol = format!("region{}", table.symbols[name]);
            let list = candidates.get_mut(&key).unwrap();
            // 该宿主的区域借用只在读表入口可用；独立封闭镜像不换入口。
            if shared_regions && super::distance::has_distance_pair(&baseline.program, &baseline.program.regions[name]) {
                list.insert(0, symbol.clone());
            } else {
                list.push(symbol.clone());
            }
            tables.insert(symbol.clone());
            add(symbol, key, &open[name], vec![], &mut facts);
        }
    }
    Ok(Candidates { entries: candidates, versions, facts, sources, tables })
}

fn audit_candidates(
    baseline: &Loaded,
    current: &mut Loaded,
    image: &Image,
    table_image: Option<&Image>,
    domains: &Names<Domain>,
    shared_regions: bool,
) -> Result<Audit, String> {
    let Candidates { entries: candidates, versions, facts, sources, tables } =
        collect_candidates(baseline, current, image, table_image, domains, shared_regions)?;
    let (rejections, unavailable) = publish_candidates(current, image, &candidates, &versions, &facts)?;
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
    let placement = plan
        .entries
        .iter()
        .filter(|(entry, _)| candidates.get(entry).is_some_and(|list| !list.is_empty()))
        .map(|(entry, binding)| {
            let place = match binding {
                Binding::CheckedCode(_) => "interpreter",
                Binding::Signed(symbol) if tables.contains(symbol) => "table",
                _ => "full",
            };
            (entry.region.clone(), place.to_owned())
        })
        .collect();
    let report = Report {
        placement,
        attributions: attribute(&baseline.program, &rejections, &versions, &sources, &tables),
        fallbacks: image.fallbacks.clone(),
    };
    Ok(Audit {
        checked: plan.entries.len() - signed,
        unavailable,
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
        sources,
        report,
        without_candidate: candidates
            .into_iter()
            .filter_map(|(entry, versions)| versions.is_empty().then_some(entry))
            .collect(),
    })
}
