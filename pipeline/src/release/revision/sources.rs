//! 互相引用的初始模块按发布顺序形成一组。组内引用用局部下标，组外用
//! 已绑定包的来源摘要。首次修订时只保留本组的摘要表，不需要保存被撤销包的体。
use super::*;

#[derive(Clone, Serialize, Deserialize)]
enum Binding {
    Local(usize),
    External(String),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    module: String,
    source: String,
    imports: BTreeMap<String, Binding>,
    // 同一模块中的原声明与后来追加的子句、函数分属不同变更。
    // 只记录本次初始选择器、排序约束和引用实际用到的追加声明。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    additions: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Group(Vec<Member>);

fn fingerprint(value: impl Serialize) -> Check<String> {
    Ok(digest(
        &serde_json::to_vec(&value).map_err(|e| e.to_string())?,
    ))
}

impl Group {
    fn identity(&self, name: &str) -> Check<String> {
        fingerprint((name, self))
    }
    pub fn packages(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|m| m.module.as_str())
    }
    pub(super) fn binding(&self, from: &str, target: &str) -> Check<String> {
        if from == target {
            return self.identity(target);
        }
        match self
            .0
            .iter()
            .find(|m| m.module == from)
            .and_then(|m| m.imports.get(target))
        {
            Some(Binding::External(change)) => Ok(change.clone()),
            Some(Binding::Local(_)) => self.identity(target),
            None => Err(format!("原选择器未绑定到目标包：{from} → {target}")),
        }
    }
    fn validate(&self, pkg: &str, path: &str, intro: &Introduction) -> Check<()> {
        let member = self
            .0
            .iter()
            .find(|m| m.module == pkg)
            .ok_or_else(|| format!("引入记录缺少包：{pkg}"))?;
        if member.source != fingerprint((path, &intro.file))?
            || !member.imports.keys().eq(intro.dependencies.iter())
            || self.packages().collect::<BTreeSet<_>>().len() != self.0.len()
        {
            return Err(format!("引入记录与初次语法或绑定不符：{pkg}"));
        }
        for m in &self.0 {
            for (name, batch) in &m.additions {
                let id = qualified(name)?;
                if !m.imports.contains_key(&id.pkg)
                    || batch.len() != 64
                    || !batch.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(format!("引入记录的追加子句绑定不符：{} → {name}", m.module));
                }
            }
            for (name, binding) in &m.imports {
                let valid = match binding {
                    Binding::Local(i) => {
                        self.0.get(*i).is_some_and(|target| &target.module == name)
                    }
                    Binding::External(source) => {
                        source.len() == 64
                            && source.bytes().all(|b| b.is_ascii_hexdigit())
                            && !self.packages().any(|p| p == name)
                    }
                };
                if !valid {
                    return Err(format!("引入记录的依赖不符：{} → {name}", m.module));
                }
            }
        }
        Ok(())
    }
}

impl Release {
    // 互引组用引入时的局部序号表达依赖。文件清单改变应用顺序时，
    // 保留这些原始序号，避免所有组员及其外部使用方被误认成新来源。
    pub(in crate::release) fn retain_layout_sources(
        &self,
        positions: &BTreeMap<&str, usize>,
        removed: &BTreeSet<String>,
        introductions: &mut Introductions,
    ) -> Check<()> {
        let position = |pkg: &str| {
            positions
                .get(pkg)
                .copied()
                .filter(|_| !removed.contains(pkg))
        };
        if self
            .modules()
            .iter()
            .filter_map(|m| position(&m.pkg))
            .is_sorted()
        {
            return Ok(());
        }
        let groups = self.introduction_groups()?;
        for (index, module) in self.modules().iter().enumerate() {
            let name = &module.pkg;
            if removed.contains(name) || introductions.get(name).is_some_and(|i| i.group.is_some())
            {
                continue;
            }
            let group = &groups[name];
            if group.packages().filter_map(position).is_sorted() {
                continue;
            }
            let initial = introductions
                .entry(name.clone())
                .or_insert_with(|| Introduction {
                    file: self.syntax()[index].1.clone(),
                    dependencies: dependencies(self, module),
                    group: None,
                    closures: vec![],
                    selectors: BTreeMap::new(),
                    additions: vec![],
                });
            initial.group = Some(group.clone());
        }
        Ok(())
    }

    pub(crate) fn source_identities(&self) -> Check<Vec<String>> {
        let groups = self.introduction_groups()?;
        self.modules()
            .iter()
            .map(|m| groups[&m.pkg].identity(&m.pkg))
            .collect()
    }

    // 旧发布物未记录追加子句的依赖，不能在读档或无关修订时改变原有来源。
    // 只在本次引入时确认这种绑定，并把整个互引组写入程序版本。
    pub(super) fn bind_addition_users(
        &self,
        pending: &BTreeMap<Id, String>,
        introduced: &BTreeSet<String>,
    ) -> Check<(Vec<String>, Introductions)> {
        let groups = self.groups_with_pending(pending, introduced)?;
        let mut sources = vec![];
        let mut saved = Introductions::new();
        for (i, module) in self.modules().iter().enumerate() {
            let group = &groups[&module.pkg];
            sources.push(group.identity(&module.pkg)?);
            if introduced.contains(&module.pkg) && group.0.iter().any(|m| !m.additions.is_empty()) {
                saved.insert(
                    module.pkg.clone(),
                    Introduction {
                        file: self.syntax()[i].1.clone(),
                        dependencies: dependencies(self, module),
                        group: Some(group.clone()),
                        closures: vec![],
                        selectors: BTreeMap::new(),
                        additions: vec![],
                    },
                );
            }
        }
        Ok((sources, saved))
    }

    pub(super) fn introduction_groups(&self) -> Check<BTreeMap<String, Group>> {
        self.groups_with_pending(&BTreeMap::new(), &BTreeSet::new())
    }

    fn groups_with_pending(
        &self,
        pending: &BTreeMap<Id, String>,
        introduced: &BTreeSet<String>,
    ) -> Check<BTreeMap<String, Group>> {
        let mut known = BTreeMap::<String, Group>::new();
        let mut imports = BTreeMap::new();
        let mut indices = BTreeMap::new();
        for (i, module) in self.modules().iter().enumerate() {
            let pkg = &module.pkg;
            let initial = self.archive.introductions.get(pkg);
            if let Some(intro) = initial
                && let Some(group) = &intro.group
            {
                group.validate(pkg, &self.syntax()[i].0, intro)?;
                known.insert(pkg.clone(), group.clone());
            } else {
                indices.insert(pkg.as_str(), i);
                imports.insert(
                    i,
                    initial.map_or_else(
                        || dependencies(self, module),
                        |intro| intro.dependencies.clone(),
                    ),
                );
            }
        }

        // 若 A 指向 B 而 B 不能回到 A，B 的可达集严格小于 A 的可达集。
        // 从小到大计算，各组的外部引用均已确定，互达的模块同时编号。
        let mut reachable = BTreeMap::new();
        for &root in imports.keys() {
            let mut pending = vec![root];
            let mut seen = BTreeSet::new();
            while let Some(i) = pending.pop() {
                if seen.insert(i) {
                    pending.extend(
                        imports[&i]
                            .iter()
                            .filter_map(|p| indices.get(p.as_str()).copied()),
                    );
                }
            }
            reachable.insert(root, seen);
        }
        let mut order = imports.keys().copied().collect::<Vec<_>>();
        order.sort_by_key(|i| reachable[i].len());
        for i in order {
            if known.contains_key(&self.modules()[i].pkg) {
                continue;
            }
            let members = reachable[&i]
                .iter()
                .filter(|j| reachable[j].contains(&i))
                .copied()
                .collect::<Vec<_>>();
            let mut group = Group(vec![]);
            for j in &members {
                let module = self.modules()[*j].pkg.clone();
                let (path, file) = &self.syntax()[*j];
                let original = self
                    .archive
                    .introductions
                    .get(&module)
                    .map_or(file, |intro| &intro.file);
                let source = fingerprint((path, original))?;
                let mut bindings = BTreeMap::new();
                for name in &imports[j] {
                    let binding = if let Some(target) = known.get(name) {
                        Binding::External(target.identity(name)?)
                    } else {
                        let index = members
                            .iter()
                            .position(|k| &self.modules()[*k].pkg == name)
                            .ok_or_else(|| format!("引入记录的依赖不符：{module} → {name}"))?;
                        Binding::Local(index)
                    };
                    bindings.insert(name.clone(), binding);
                }
                let additions = if introduced.contains(&module) {
                    let artifact = self.complete(&self.modules()[*j]);
                    artifact
                        .patches
                        .iter()
                        .map(|p| &p.target.decl)
                        .chain(
                            artifact
                                .patch_groups
                                .iter()
                                .flat_map(|g| g.order.iter().map(|o| &o.target)),
                        )
                        .chain(artifact.imports.iter().map(|import| &import.target))
                        .filter_map(|mut id| {
                            // 匿名函数的外层声明仍然来自那次追加。
                            while let Some(parent) = id.derivation() {
                                id = &parent.owner;
                            }
                            let batch = pending.get(id).or_else(|| {
                                let intro = self.archive.introductions.get(&id.pkg)?;
                                Some(&intro.addition(&id.name)?.batch)
                            })?;
                            Some((key(id), batch.clone()))
                        })
                        .collect()
                } else {
                    BTreeMap::new()
                };
                group.0.push(Member {
                    module,
                    source,
                    imports: bindings,
                    additions,
                });
            }
            for name in group.packages() {
                known.insert(name.to_owned(), group.clone());
            }
        }
        Ok(known)
    }
}
