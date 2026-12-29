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
        if self.unavailable.contains_key(&entry.region) {
            return false;
        }
        if let Some(previous) = selected.get(entry) {
            return previous == symbol;
        }
        let Some(version) = self.versions.get(symbol).filter(|version| {
            &version.entry == entry
                && version.symbol == symbol
                && self
                    .entries
                    .get(entry)
                    .is_some_and(|list| list.iter().any(|candidate| candidate == symbol))
        }) else {
            return false;
        };
        if version.requires.iter().any(|premise| {
            !matches!(premise.key, Fact::Direct(_))
                && self.facts.get(&premise.key) != Some(&premise.expected)
        }) {
            return false;
        }
        selected.insert(entry.clone(), symbol.to_owned());
        dependencies(version).all(|(target, required)| self.reserve(target, required, selected))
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
    publish_available(loaded, candidates, versions, shapes, handlers, baseline, &Names::new())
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
    let mut semantic: BTreeMap<Fact, String> = baseline
        .iter()
        .filter(|(key, _)| !faux_pipeline::backend_fact(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    for change in &loaded.changes {
        if !faux_pipeline::backend_fact(&change.key) {
            semantic.insert(change.key.clone(), change.after.clone());
        }
    }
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
            let mut trial = selected.clone();
            if catalog.reserve(entry, symbol, &mut trial) {
                selected = trial;
            }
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
