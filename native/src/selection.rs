use faux_exec::abi::{
    AbiShape, BackendFacts, Binding, Change, EntryKey, Fact, Names, SessionPlan, Version,
};
use faux_pipeline::Loaded;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Rejection {
    pub entry: EntryKey,
    pub symbol: String,
    pub fact: Fact,
    pub expected: String,
    pub observed: Option<String>,
    pub changes: Vec<Change>,
    /// 完整交付报告的 revision_paths 键，缺少静态对应时不猜测。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_source: Option<String>,
}

fn dependencies(version: &Version) -> impl Iterator<Item = (&EntryKey, &String)> {
    version
        .direct_edges
        .iter()
        .map(|(entry, symbol)| (entry, symbol))
        .chain(
            version
                .requires
                .iter()
                .filter_map(|premise| match &premise.key {
                    Fact::Direct(entry) => Some((entry, &premise.expected)),
                    _ => None,
                }),
        )
}

struct Catalog<'a> {
    facts: &'a BTreeMap<Fact, String>,
    entries: &'a BTreeMap<EntryKey, Vec<String>>,
    versions: &'a Names<Version>,
    unavailable: &'a Names<String>,
}

impl Catalog<'_> {
    fn reserve(
        &self,
        entry: &EntryKey,
        symbol: &str,
        selected: &mut BTreeMap<EntryKey, String>,
    ) -> bool {
        // 直接边必须同时成立。暂存本次新增项，同符号回边闭合递归环。
        // 失败只撤回本次占用，不复制或覆盖此前已经冻结的入口。
        let mut pending = vec![(entry, symbol)];
        let mut reserved = Vec::new();
        loop {
            let Some((entry, symbol)) = pending.pop() else {
                return true;
            };
            if let Some(previous) = selected.get(entry) {
                if previous == symbol {
                    continue;
                }
                break;
            }
            let Some(version) = self.versions.get(symbol) else {
                break;
            };
            if self.unavailable.contains_key(&entry.region)
                || &version.entry != entry
                || version.symbol != symbol
                || !self
                    .entries
                    .get(entry)
                    .is_some_and(|list| list.iter().any(|item| item == symbol))
                || version.requires.iter().any(|premise| {
                    !matches!(premise.key, Fact::Direct(_))
                        && self.facts.get(&premise.key) != Some(&premise.expected)
                })
            {
                break;
            }
            selected.insert(entry.clone(), symbol.to_owned());
            reserved.push(entry);
            pending.extend(dependencies(version).map(|(key, value)| (key, value.as_str())));
        }
        for key in reserved {
            selected.remove(key);
        }
        false
    }
}

pub fn publish(
    loaded: &mut Loaded,
    candidates: &BTreeMap<EntryKey, Vec<String>>,
    versions: &Names<Version>,
    shapes: &Names<AbiShape>,
    handlers: &Names<String>,
    baseline: &BTreeMap<Fact, String>,
) -> Result<Vec<Rejection>, String> {
    publish_available(
        loaded,
        candidates,
        versions,
        shapes,
        handlers,
        baseline,
        &Names::new(),
    )
}

/// 在保留候选及其补丁归因的同时，禁止选入无法链接的入口和依赖它的直接调用版。
pub(crate) fn publish_available(
    loaded: &mut Loaded,
    candidates: &BTreeMap<EntryKey, Vec<String>>,
    versions: &Names<Version>,
    shapes: &Names<AbiShape>,
    handlers: &Names<String>,
    baseline: &BTreeMap<Fact, String>,
    unavailable: &Names<String>,
) -> Result<Vec<Rejection>, String> {
    let mut plan = SessionPlan {
        session: loaded.program.config.session.clone(),
        entries: vec![],
    };
    let semantic = faux_pipeline::premises::semantic_values(loaded, versions);
    let mut facts = semantic.clone();
    let mut backend = BackendFacts::freeze(shapes, handlers, &plan)?;
    backend.extend(loaded.derived_backend_facts(versions));
    facts.extend(backend.values().clone());
    let catalog = Catalog {
        facts: &facts,
        entries: candidates,
        versions,
        unavailable,
    };
    let mut selected = BTreeMap::new();
    for rank in 0..candidates.values().map(Vec::len).max().unwrap_or(0) {
        for (entry, symbols) in candidates {
            let Some(symbol) = symbols.get(rank).filter(|_| !selected.contains_key(entry)) else {
                continue;
            };
            catalog.reserve(entry, symbol, &mut selected);
        }
    }
    let mut rejected = vec![];
    for (entry, symbols) in candidates {
        let binding = selected.get(entry).map_or_else(
            || Binding::CheckedCode(entry.region.clone()),
            |symbol| Binding::Signed(symbol.clone()),
        );
        for symbol in symbols {
            if selected.get(entry) == Some(symbol) {
                break;
            }
            let version = versions
                .get(symbol)
                .filter(|version| version.entry == *entry && version.symbol == *symbol)
                .ok_or_else(|| format!("候选入口和签版不符：{symbol}"))?;
            let premises = version
                .requires
                .iter()
                .filter(|premise| !matches!(premise.key, Fact::Direct(_)))
                .map(|premise| {
                    (
                        premise.key.clone(),
                        &premise.expected,
                        facts.get(&premise.key),
                        premise.because.as_slice(),
                    )
                })
                .chain(dependencies(version).map(|(target, required)| {
                    (
                        Fact::Direct(target.clone()),
                        required,
                        selected.get(target),
                        &[] as &[Fact],
                    )
                }));
            for (fact, expected, observed, because) in
                premises.filter(|(_, expected, observed, _)| *observed != Some(*expected))
            {
                let mut changes = vec![];
                let mut seen = BTreeSet::new();
                for (index, key) in std::iter::once(&fact)
                    .chain(because)
                    .filter(|key| seen.insert((**key).clone()))
                    .enumerate()
                {
                    let history: Vec<_> = loaded
                        .changes
                        .iter()
                        .filter(|change| change.key == *key && change.before != change.after)
                        .collect();
                    // 本体会话里已有的那段历史不是这次装载带来的：主事实从期望值之后算，
                    // 伴随事实从它的本体值之后算。
                    let since = if index == 0 {
                        Some(expected)
                    } else {
                        baseline.get(key)
                    };
                    let first = since
                        .and_then(|value| history.iter().rposition(|change| &change.after == value))
                        .map_or(0, |index| index + 1);
                    for change in &history[first..] {
                        if !changes.iter().any(|existing: &Change| {
                            existing.key == change.key
                                && existing.patch == change.patch
                                && existing.before == change.before
                                && existing.after == change.after
                        }) {
                            changes.push((*change).clone());
                        }
                    }
                }
                rejected.push(Rejection {
                    entry: entry.clone(),
                    symbol: symbol.clone(),
                    fact,
                    expected: expected.clone(),
                    observed: observed.cloned(),
                    changes,
                    revision_source: None,
                });
            }
        }
        plan.entries.push((entry.clone(), binding));
    }
    loaded.publish_backend(
        plan,
        shapes,
        handlers,
        &semantic,
        versions,
        "装载时冻结入口",
    )?;
    let direct = rejected
        .iter()
        .fold(BTreeMap::<_, Vec<_>>::new(), |mut map, item| {
            map.entry(item.symbol.clone()).or_default().push((
                item.fact.clone(),
                item.expected.clone(),
                item.changes.clone(),
            ));
            map
        });
    for item in &mut rejected {
        if !matches!(item.fact, Fact::Direct(_)) {
            continue;
        }
        let mut pending = vec![item.expected.clone()];
        let mut seen = BTreeSet::new();
        while let Some(symbol) = pending.pop() {
            if !seen.insert(symbol.clone()) {
                continue;
            }
            for (fact, expected, changes) in direct.get(&symbol).into_iter().flatten() {
                if matches!(fact, Fact::Direct(_)) {
                    pending.push(expected.clone());
                }
                for change in changes {
                    if !item.changes.iter().any(|existing| {
                        existing.key == change.key
                            && existing.patch == change.patch
                            && existing.before == change.before
                            && existing.after == change.after
                    }) {
                        item.changes.push(change.clone());
                    }
                }
            }
        }
    }
    Ok(rejected)
}

pub fn summarize<'a>(rejections: impl IntoIterator<Item = &'a Rejection>) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for rejection in rejections {
        let mut seen = BTreeSet::new();
        let causes = rejection
            .changes
            .iter()
            .map(|change| change.patch.as_str())
            .filter(|patch| !patch.is_empty() && seen.insert(*patch))
            .collect::<Vec<_>>()
            .join("、");
        let cause = if causes.is_empty() {
            "无直接补丁记录，检查依赖项或实现欠账"
        } else {
            &causes
        };
        writeln!(
            text,
            "{}：未选 {}，事实 {:?} 不成立；{}",
            rejection.entry.region, rejection.symbol, rejection.fact, cause
        )
        .unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux_exec::abi::{Domain, EntryKind, Meter, Premise};

    fn key(index: usize) -> EntryKey {
        EntryKey {
            region: format!("m::item{index}"),
            instance: vec![],
            domain: Domain::Sim,
            meter: Meter::Base,
            kind: EntryKind::Root,
        }
    }

    #[test]
    fn large_cycles_reserve_all_or_revert_only_the_attempted_dependencies() {
        let n = 8_192;
        let mut entries = BTreeMap::new();
        let mut versions = Names::new();
        for i in 0..n {
            let symbol = i.to_string();
            entries.insert(key(i), vec![symbol.clone()]);
            let next = (i + 1) % n;
            versions.insert(
                symbol.clone(),
                Version {
                    entry: key(i),
                    symbol,
                    requires: vec![],
                    direct_edges: vec![(key(next), next.to_string())],
                },
            );
        }
        let final_key = key(n - 1);
        let mut selected = BTreeMap::from([(key(n), "independent".to_owned())]);
        let unavailable = Names::from([(final_key.region.clone(), "unsupported".to_owned())]);
        let mut catalog = Catalog {
            facts: &BTreeMap::new(),
            entries: &entries,
            versions: &versions,
            unavailable: &unavailable,
        };
        assert!(!catalog.reserve(&key(0), "0", &mut selected));
        assert_eq!(selected.len(), 1);
        let available = Names::new();
        catalog.unavailable = &available;
        assert!(catalog.reserve(&key(0), "0", &mut selected));
        assert_eq!(selected.len(), n + 1);
        assert_eq!(selected[&key(n)], "independent");
        let mut conflict = versions["0"].clone();
        conflict.symbol = "another".to_owned();
        conflict
            .requires
            .push(Premise::new(Fact::Direct(key(1)), "1".into()));
        entries
            .get_mut(&key(0))
            .unwrap()
            .push(conflict.symbol.clone());
        versions.insert(conflict.symbol.clone(), conflict);
        let catalog = Catalog {
            facts: &BTreeMap::new(),
            entries: &entries,
            versions: &versions,
            unavailable: &Names::new(),
        };
        let mut selected = BTreeMap::from([(key(n), "independent".to_owned())]);
        assert!(!catalog.reserve(&key(0), "another", &mut selected));
        assert_eq!(
            selected,
            BTreeMap::from([(key(n), "independent".to_owned())])
        );
    }
}
