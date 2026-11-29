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
}

impl Catalog<'_> {
    fn reserve(
        &self,
        entry: &EntryKey,
        symbol: &str,
        selected: &mut BTreeMap<EntryKey, String>,
    ) -> bool {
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
    let mut plan = SessionPlan {
        session: loaded.program.config.session.clone(),
        entries: vec![],
    };
    let mut semantic = baseline.clone();
    for change in &loaded.changes {
        if !matches!(
            change.key,
            Fact::Abi(_) | Fact::Handler(_) | Fact::Direct(_)
        ) {
            semantic.insert(change.key.clone(), change.after.clone());
        }
    }
    let mut facts = semantic.clone();
    facts.extend(
        BackendFacts::freeze(shapes, handlers, &plan)?
            .values()
            .clone(),
    );
    let catalog = Catalog {
        facts: &facts,
        entries: candidates,
        versions,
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
                    )
                })
                .chain(dependencies(version).map(|(target, required)| {
                    (Fact::Direct(target.clone()), required, selected.get(target))
                }));
            for (fact, expected, observed) in
                premises.filter(|(_, expected, observed)| *observed != Some(*expected))
            {
                let history: Vec<_> = loaded
                    .changes
                    .iter()
                    .filter(|change| change.key == fact && change.before != change.after)
                    .collect();
                let first = history
                    .iter()
                    .rposition(|change| &change.after == expected)
                    .map_or(0, |index| index + 1);
                let changes = history[first..].iter().map(|change| (*change).clone()).collect();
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
            .filter(|patch| seen.insert(*patch))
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
