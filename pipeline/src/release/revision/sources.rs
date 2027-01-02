//! 互相引用的初始模块按发布顺序形成一组。组内引用用局部下标，组外用
//! 已绑定包的来源摘要。首次修订时只保留本组的摘要表，不需要保存被撤销包的体。
use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Binding {
    Local(usize),
    External(String),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    module: String,
    source: String,
    imports: BTreeMap<String, Binding>,
    // 同一模块中的原声明与后来追加的子句、函数和类型分属不同变更。
    // 只记录本次初始选择器、排序约束和引用实际用到的追加声明。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    additions: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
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
                qualified(name)?;
                if batch.len() != 64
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
                    fields: vec![],
                    renames: Default::default(),
                    signatures: BTreeMap::new(),
                    removed: BTreeSet::new(),
                    renamed: BTreeMap::new(),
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
                        fields: vec![],
                        renames: Default::default(),
                        signatures: BTreeMap::new(),
                        removed: BTreeSet::new(),
                        renamed: BTreeMap::new(),
                    },
                );
            }
        }
        Ok((sources, saved))
    }

    pub(super) fn introduction_groups(&self) -> Check<BTreeMap<String, Group>> {
        self.groups_with_pending(&BTreeMap::new(), &BTreeSet::new())
    }

    fn added_batch(&self, id: &Id) -> Option<String> {
        let intro = self.archive.introductions.get(&id.pkg)?;
        Some(intro.addition(&id.name)?.batch.clone())
    }

    // 制品中的引用，包括追加的函数和子句。类型另按语法登记，见 retained_names。
    fn introduced_references(&self, module: &Artifact) -> BTreeSet<Id> {
        let orders = module.patch_groups.iter().flat_map(|group| &group.order);
        let references = module.patches.iter().map(|patch| &patch.target.decl);
        references
            .chain(orders.map(|order| &order.target))
            .chain(module.imports.iter().map(|import| &import.target))
            .map(|mut id| {
                // 匿名函数的外层声明仍然来自那次追加。
                while let Some(parent) = id.derivation() {
                    id = &parent.owner;
                }
                types::written_owner(id).into_owned()
            })
            .collect()
    }

    /// 重开时核对各包引入时记下的追加声明。派生中的候选还没有登记完，由绑定检查负责。
    ///
    /// 引入时写下、现在仍保留的引用必须有记录，批次与现在的追加相同。修订掉的引用无从核对，
    /// 补丁也可能早已改选目标，都按合法的历史接受。记录按当时的名字写下，那条声明删除后，名字
    /// 可以改归另一条原有的声明，不能拿后者去核对。归档没有防伪，这里只查出不一致。
    pub(in crate::release) fn check_recorded_additions(&self) -> Check<()> {
        let recorded = |intro: &Introduction| {
            let mut members = intro.group.iter().flat_map(|group| &group.0);
            members.any(|member| !member.additions.is_empty())
        };
        let mut introductions = self.archive.introductions.values();
        let extended = |intro: &Introduction| {
            !intro.additions.is_empty() || !intro.fields.is_empty() || !intro.signatures.is_empty()
        };
        if !introductions.any(|intro| recorded(intro) || extended(intro)) {
            return Ok(());
        }
        let checked = self.checked_targets()?;
        let groups = self.introduction_groups()?;
        let none = BTreeMap::new();
        let provided = self.provided_fields();
        for (at, module) in self.modules().iter().enumerate() {
            let pkg = &module.pkg;
            let intro = self.archive.introductions.get(pkg);
            let mut members = intro
                .and_then(|intro| intro.group.as_ref())
                .into_iter()
                .flat_map(|group| &group.0);
            let member = members.find(|member| member.module == *pkg);
            let additions = member.map_or(&none, |member| &member.additions);
            let wrong = |name: &str| Err(format!("引入记录的追加声明不符：{pkg} → {name}"));
            let names = self.retained_names(at, &checked, intro);
            // 撤掉初值不增加节点，要与初始语法整体比较。
            let unrevised = intro.is_none_or(|intro| {
                intro.selectors.is_empty() && json!(intro.file) == json!(self.syntax()[at].1)
            });
            // 仍写着同组的另一个模块，那个模块就没有撤下过，两份记录必须都在。
            if let Some(intro) = intro
                && let Some(group) = &intro.group
            {
                for name in group.packages().filter(|name| name != pkg) {
                    let prefix = format!("{name}::");
                    let other = self.archive.introductions.get(name);
                    if names.iter().any(|used| used.starts_with(&prefix))
                        && other.and_then(|intro| intro.group.as_ref()) != Some(group)
                    {
                        return Err(format!("同次引入的记录不一致：{pkg}、{name}"));
                    }
                }
            }
            // 只要求类型。早期发布物没有记录函数和子句。
            let mut required = BTreeSet::new();
            for name in names {
                // 接口方法等名字不是声明的地址。
                let Ok(id) = qualified(&name) else { continue };
                if self.is_added_type(&id) {
                    if additions.get(&name) != self.added_batch(&id).as_ref() {
                        return wrong(&name);
                    }
                    required.insert(name);
                }
            }
            // 写明了所属类型的字段与类型相同。由接收者推断的只登记。
            for (name, explicit) in self.retained_fields(at, &checked.1, intro) {
                if let Some(Some(batch)) = provided.get(&name).filter(|_| explicit) {
                    if additions.get(&name) != Some(batch) {
                        return wrong(&name);
                    }
                    required.insert(name);
                }
            }
            for name in additions.keys().filter(|name| !required.contains(*name)) {
                let id = qualified(name)?;
                let binding = member.and_then(|member| member.imports.get(&id.pkg));
                // 不产生导入的引用修订掉以后无从核对。从未修订时，它们都在上面的集合里。
                if binding.is_none() && unrevised {
                    return wrong(name);
                }
                let target = self.modules().iter().find(|module| module.pkg == id.pkg);
                let (Some(Binding::External(change)), Some(target)) = (binding, target) else {
                    continue;
                };
                let target = self.complete(target);
                let declared = target.decls.iter().any(|decl| decl.id == id)
                    || target.patches.iter().any(|patch| patch.id == id)
                    || provided.contains_key(name);
                // 目标包没有重新引入过时，它最初就有的声明和字段不会是后来追加的。
                let batch = provided.get(name).cloned().flatten();
                // 使用方仍在用的声明不能删除，所以它必定修订过。
                let earlier = !unrevised
                    && self.took_released_name(&id)
                    && !intro
                        .is_some_and(|intro| self.named_at_introduction(at, &checked, intro, &id));
                if declared
                    && !earlier
                    && self.added_batch(&id).or(batch).is_none()
                    && groups[&id.pkg].identity(&id.pkg)? == *change
                {
                    return wrong(name);
                }
            }
        }
        Ok(())
    }

    fn groups_with_pending(
        &self,
        pending: &BTreeMap<Id, String>,
        introduced: &BTreeSet<String>,
    ) -> Check<BTreeMap<String, Group>> {
        let checked = match introduced.is_empty() {
            true => None,
            false => Some(self.checked_targets()?),
        };
        let provided = match introduced.is_empty() {
            true => BTreeMap::new(),
            false => self.provided_fields(),
        };
        let mut known = BTreeMap::<String, Group>::new();
        let mut imports = BTreeMap::new();
        let mut indices = BTreeMap::new();
        for (i, module) in self.modules().iter().enumerate() {
            let pkg = &module.pkg;
            let initial = self.archive.introductions.get(pkg);
            if let Some(intro) = initial
                && let Some(group) = &intro.group
            {
                // 同次引入的其他成员另有一份记录，两份必须相同。已重新引入的成员不再与本包
                // 同组，这里只留下当时的内容。
                let differs = |name: &str| {
                    let other = self.archive.introductions.get(name);
                    let other = other.and_then(|intro| intro.group.as_ref());
                    other.is_some_and(|other| other.packages().any(|p| p == pkg) && other != group)
                };
                if let Some(other) = group.packages().find(|name| differs(name)) {
                    return Err(format!("同次引入的记录不一致：{pkg}、{other}"));
                }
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
                let additions = if let Some(checked) = &checked
                    && introduced.contains(&module)
                {
                    let artifact = self.complete(&self.modules()[*j]);
                    let mut references = self.introduced_references(artifact);
                    let names = self.retained_names(*j, checked, None).into_iter();
                    let types = names.filter_map(|name| qualified(&name).ok());
                    references.extend(types.filter(|id| self.declares_type(id)));
                    let added = references.into_iter().filter_map(|id| {
                        let batch = pending.get(&id).cloned().or_else(|| self.added_batch(&id))?;
                        Some((key(&id), batch))
                    });
                    let used = self.retained_fields(*j, &checked.1, None);
                    let fields = used.into_keys().filter_map(|name| {
                        let batch = provided.get(&name)?.clone()?;
                        Some((name, batch))
                    });
                    added.chain(fields).collect()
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
