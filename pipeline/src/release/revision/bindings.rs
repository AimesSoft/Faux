//! 通配引入的提供者可以变化，即使新旧依赖集合没有交集。
//! 只比较保留下来的语法。修订体使用新节点，重交模块重新解析全部名字。
use super::*;
use faux::resolve::{Owner, Resolution, Selector, SymId, Target};
use std::borrow::Cow;

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
enum Site {
    Node(ast::NodeId),
    Fresh(String),
    Extension(usize),
    Interface(String),
    Phase(String),
    Order(String, usize),
    Touches(String, usize),
    Bound(String, usize),
    Receiver(String),
    Selector(String, String),
}

// 两侧各自追加的声明排在同一个下标上，不能按下标配对。函数、类型和子句按名字，
// 其余声明不会移动，仍按下标。
fn owner(at: usize, decl: &ast::Decl) -> String {
    match &decl.kind {
        DeclKind::Routine(routine) => format!("fn {}", routine.name.join(".")),
        DeclKind::Patch(patch) => format!("patch {}", patch.name),
        DeclKind::Record { name, .. } | DeclKind::Enum { name, .. } => format!("type {name}"),
        _ => at.to_string(),
    }
}

// 独立编制的编辑合并时，同一文件的两处修订可能从同一个号开始。
// 旧节点仍按原号比较，新增节点只在各自修订的语法内按结构配对。
fn fresh(
    release: &Release,
    file: &File,
    limit: u32,
) -> Check<BTreeMap<ast::NodeId, String>> {
    fn visit(
        file: &File,
        limit: u32,
        value: &Value,
        path: &str,
        ids: &mut BTreeMap<ast::NodeId, String>,
    ) -> Check<()> {
        match value {
            Value::Object(fields) => {
                if let Some(id) = fields.get("id") {
                    let id: ast::NodeId =
                        serde_json::from_value(id.clone()).map_err(|e| e.to_string())?;
                    if id.0 > limit {
                        ids.insert(id, path.to_owned());
                        if let Some(ty) = file.state_args.get(&id) {
                            visit(file, limit, &json!(ty), &format!("{path}/state"), ids)?;
                        }
                    }
                }
                for (key, item) in fields {
                    if key != "Node" || item.get("whole").is_none() {
                        visit(file, limit, item, &format!("{path}/{key}"), ids)?;
                    }
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    visit(file, limit, item, &format!("{path}/{index}"), ids)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    let mut ids = BTreeMap::new();
    for (at, decl) in file.decls.iter().enumerate() {
        visit(file, limit, &json!(decl), &release.site_owner(file, at, decl), &mut ids)?;
    }
    visit(file, limit, &json!(file.applications), "登记", &mut ids)?;
    Ok(ids)
}

/// 两版之间怎样配对语法节点。
#[derive(Clone, Copy)]
pub(in crate::release) enum Pairing<'a> {
    /// 后一版由前一版派生。保留下来的语法沿用原节点号。
    Derived,
    /// 两份变更各从这一版独立编制。各自新增的节点按结构位置配对。
    Independent(&'a Release),
    /// 工程合并。只按节点号比较双方都没有改写的语法，其余由调用方按原文位置核对。
    Merged(&'a Release),
}

impl<'a> Pairing<'a> {
    fn base(self) -> Option<&'a Release> {
        match self {
            Pairing::Derived => None,
            Pairing::Independent(base) | Pairing::Merged(base) => Some(base),
        }
    }
}

// 补丁的选择器写出的名字，例如 `at match E` 的 E。依次为补丁的名字、写出它的那一步和声明。
fn selectors<'a>(
    resolved: &'a Resolution,
    at: usize,
    decl: usize,
) -> impl Iterator<Item = (String, SymId)> + 'a {
    let single = resolved.selectors.get(&(at, decl));
    let single = single.into_iter().map(|selector| (String::new(), selector));
    let steps = resolved.structural_selectors.get(&(at, decl));
    let steps = steps.into_iter().flatten();
    let steps = steps.map(|(step, selector)| (step.clone(), selector));
    single.chain(steps).map(|(step, selector)| match selector {
        Selector::Decl(id) | Selector::InterfaceMethod(id, _) => (step, *id),
    })
}

// 每个文件中名字和成员调用的节点及其目标。
pub(super) fn node_targets(release: &Release, resolved: &Resolution) -> Vec<BTreeMap<ast::NodeId, String>> {
    let target = |id: SymId| {
        let sym = &resolved.symbols[id.0];
        format!("{}::{}", sym.module, sym.name)
    };
    let mut result = vec![BTreeMap::new(); release.syntax().len()];
    for (&(file, node), reference) in &resolved.refs {
        // 展开产生的临时号随文件长度变化。表单和登记另按声明来源核对。
        if node.0 > release.syntax()[file].1.nodes {
            continue;
        }
        let name = match reference {
            Target::Sym(id) | Target::Method(id) | Target::Variant(id, _)
            | Target::Associated(id, _) | Target::ImplSelf(id) | Target::ImplAssociated(id)
            // 登记的出现和消失合法，表的绑定须保持。
            | Target::Entry(id, _) | Target::MissingEntry(id) => target(*id),
            Target::Intrinsic => "内建原语".into(),
            Target::Module(name) => name.clone(),
            // 这几种名字由所在声明给出，同名的局部变量会先被找到。
            Target::Generic => "类型参数".into(),
            Target::ConstGeneric => "常量泛型参数".into(),
            Target::Next => "补丁的 next".into(),
            Target::Local(_) | Target::Host(_) => continue,
        };
        result[file].insert(node, name);
    }
    // `x.f(…)` 选中方法、接口实现还是函数字段，要知道 x 的类型才能决定。新增的
    // 方法优先于后两者，不会报错，只能逐处比较实际选中的声明。
    for (&(file, node), member) in release.member_calls.iter() {
        if node.0 <= release.syntax()[file].1.nodes {
            result[file].insert(node, key(member));
        }
    }
    result
}

/// 每个文件中名字和成员调用的节点及其目标。
pub(super) fn declared_targets(release: &Release) -> Check<Vec<BTreeMap<ast::NodeId, String>>> {
    let (_, resolved) = faux::resolve_explicit_syntax(release.syntax().to_vec())
        .map_err(|errors| errors.join("\n"))?;
    Ok(node_targets(release, &resolved))
}

/// 一处引用的含义。
pub(in crate::release) struct Meaning {
    pub(in crate::release) bound: Bound,
    /// 表达式或以它为被调者的调用的类型，以及接收者类型和类型实参。
    pub(in crate::release) ty: Option<String>,
}

#[derive(Clone)]
pub(in crate::release) enum Bound {
    Declared(String),
    /// 引入局部变量的文件和节点。
    Local(usize, ast::NodeId),
    /// 字段或下标，由接收者的类型说明。
    Member,
}

/// 错误信息中的目标。接口方法和同名类型上的方法写法相同，须分别说明。
pub(in crate::release) fn described(target: &str) -> String {
    if target.contains(".#interface.") {
        return format!("接口方法 {}", target.replacen("#interface.", "", 1));
    }
    target.to_owned()
}

fn bindings(
    release: &Release,
    removed: &BTreeSet<String>,
    shared: &BTreeMap<&str, u32>,
    pairing: Pairing<'_>,
) -> Check<BTreeMap<(String, Site), String>> {
    let (program, resolved) = faux::resolve_explicit_syntax(release.syntax().to_vec())
        .map_err(|errors| errors.join("\n"))?;
    let mut result = BTreeMap::new();
    let mut fresh_sites = BTreeMap::new();
    for (index, (_, file)) in release.syntax().iter().enumerate() {
        let pkg = release.modules()[index].pkg.as_str();
        if let Some(&limit) = shared.get(pkg)
            && file.nodes > limit
            && !removed.contains(pkg)
            && matches!(pairing, Pairing::Independent(_))
        {
            fresh_sites.insert(index, fresh(release, file, limit)?);
        }
    }
    let symbol = |id: SymId| &resolved.symbols[id.0];
    let target = |id| {
        let sym = symbol(id);
        format!("{}::{}", sym.module, sym.name)
    };
    let mut record = |file: usize, site, name| {
        let pkg = &release.modules()[file].pkg;
        if !removed.contains(pkg) {
            result.insert((pkg.clone(), site), name);
        }
    };
    for (file, targets) in node_targets(release, &resolved).into_iter().enumerate() {
        let limit = shared.get(release.modules()[file].pkg.as_str());
        for (node, name) in targets {
            let site = match fresh_sites.get_mut(&file).and_then(|ids| ids.remove(&node)) {
                Some(path) => Site::Fresh(path),
                None if matches!(pairing, Pairing::Merged(_))
                    && limit.is_none_or(|limit| node.0 > *limit) =>
                {
                    continue;
                }
                None => Site::Node(node),
            };
            record(file, site, name);
        }
    }
    // 这些声明的目标不占用语法节点。保留模块内的声明顺序和声明头不会因
    // 单独修订体而变化。追加子句也不会插到已有声明之前。
    for (&(file, decl), &id) in &resolved.extends {
        record(file, Site::Extension(decl), target(id));
    }
    // 函数可能在两版之间改名，一律用引入时的名字配对。
    let named = |symbol: &faux::resolve::Symbol| {
        release.site_name(&symbol.module, symbol.name.clone())
    };
    // 方法所属的类型写在函数名里。没有 self 的方法不会在别处引用这个类型。
    for ((owner, _), &id) in &resolved.methods {
        let sym = symbol(id);
        let owner = match owner {
            Owner::Sym(id) => target(*id),
            Owner::Intrinsic(name) => name.clone(),
        };
        record(sym.file, Site::Receiver(named(sym)), owner);
    }
    for (&owner, &(id, _)) in &resolved.impls {
        let sym = symbol(owner);
        record(sym.file, Site::Interface(sym.name.clone()), target(id));
    }
    for (&owner, &id) in &resolved.phases {
        let sym = symbol(owner);
        record(sym.file, Site::Phase(sym.name.clone()), target(id));
    }
    for &(owner, index, id) in &resolved.order_targets {
        let sym = symbol(owner);
        record(sym.file, Site::Order(sym.name.clone(), index), target(id));
    }
    for (owner, roots) in resolved.declared_touches() {
        let sym = symbol(owner);
        for (index, &id) in roots.iter().enumerate() {
            record(sym.file, Site::Touches(named(sym), index), target(id));
        }
    }
    // 选择器按宿主的作用域解析，宿主新增的同名声明会使它改指。改选过的补丁不再写着名字。
    for (at, (_, file)) in program.files.iter().enumerate() {
        for (index, decl) in file.decls.iter().enumerate() {
            if let DeclKind::Patch(patch) = &decl.kind {
                for (step, id) in selectors(&resolved, at, index) {
                    record(at, Site::Selector(patch.name.clone(), step), target(id));
                }
            }
        }
    }
    // 坐标只在一份语法内有效。换回它所属的声明后才能与另一版比较。
    for (index, (_, file)) in release.syntax().iter().enumerate() {
        for (at, decl) in file.decls.iter().enumerate() {
            let pos = match &decl.kind {
                DeclKind::Routine(routine) if routine.implementation.is_none() => routine.name_pos,
                DeclKind::State { .. } | DeclKind::Impl { .. } => decl.pos,
                _ => continue,
            };
            let bounds = resolved.bounds.get(&(index, pos)).into_iter().flatten();
            for (n, &(_, id)) in bounds.enumerate() {
                record(index, Site::Bound(release.site_owner(file, at, decl), n), target(id));
            }
        }
    }
    Ok(result)
}

impl Release {
    /// 第 at 个模块引入时写下、现在仍保留的引用。limit 是初始语法的最大节点号，修订和追加的
    /// 部分编号都比它大。引入时没有上限，登记和核对用的是同一份结果，也不随别的模块安装补丁
    /// 改变。可选的排序目标可以撤下，改选过的补丁目标不是当时的引用，都不算在内。表达式的类型
    /// 是推断出来的，别处改选目标或修订匿名函数都会改变它，因此只算写出的名字。
    ///
    /// 以 `::` 结尾的一项只说明用到那个模块：声明形式与类型可以同名，扩展的字段和变体由
    /// 贡献它的模块提供，都不能写成类型的名字。
    pub(super) fn retained_names(
        &self,
        at: usize,
        (names, checked): &(Vec<BTreeMap<ast::NodeId, String>>, faux::CheckedUses),
        intro: Option<&Introduction>,
    ) -> BTreeSet<String> {
        let resolved = &checked.resolution;
        let (_, file) = &self.syntax()[at];
        let pkg = &self.modules()[at].pkg;
        let limit = intro.map_or(u32::MAX, |intro| intro.file.nodes);
        let target = |id: SymId| {
            let sym = &resolved.symbols[id.0];
            format!("{}::{}", sym.module, sym.name)
        };
        let module = |pkg: &str| format!("{pkg}::");
        let initial = |name: &str| {
            let id = Id::named(pkg.clone(), name.to_owned());
            self.appended_of(&id).is_none()
        };
        // 改过签名的声明头不再是最初写下的。方法所属的类型写在名字里，不随签名改变。
        let resigned = |name: &str| intro.is_some_and(|intro| intro.resigned(name).is_some());
        // 完整写出的 `模块.类型.方法` 只绑定到方法，中间的类型没有单独的节点。
        let receivers = resolved.methods.iter().filter_map(|((owner, _), method)| match owner {
            Owner::Sym(id) => Some((method.0, *id)),
            Owner::Intrinsic(_) => None,
        });
        let receivers = receivers.collect::<BTreeMap<_, _>>();
        let mut result = BTreeSet::new();
        written::outline(&written::tree(file), true, &mut |id| {
            if id.0 <= limit {
                result.extend(names[at].get(&id).cloned());
                if let Some(Target::Method(method)) = resolved.refs.get(&(at, id)) {
                    result.extend(receivers.get(&method.0).map(|owner| target(*owner)));
                }
                let providers = checked.providers.get(&(at, id));
                result.extend(providers.into_iter().flatten().map(|pkg| module(pkg)));
            }
        });
        // 以下引用不占用语法节点。声明按名字辨认，登记展开出来的都是最初就有的。
        let own = |id: SymId| {
            let sym = &resolved.symbols[id.0];
            sym.file == at && initial(&sym.name)
        };
        let extends = resolved.extends.iter().filter(|((file, _), _)| *file == at);
        result.extend(extends.map(|(_, &id)| target(id)));
        let owners = resolved.methods.iter().filter_map(|((owner, _), &method)| match owner {
            Owner::Sym(id) => Some((method, *id)),
            Owner::Intrinsic(_) => None,
        });
        let interfaces = resolved.impls.iter().map(|(&owner, &(id, _))| (owner, id));
        let phases = resolved.phases.iter().map(|(&owner, &id)| (owner, id));
        let touches = resolved.declared_touches();
        let touches = touches.flat_map(|(owner, roots)| roots.iter().map(move |&id| (owner, id)));
        let touches = touches.filter(|(owner, _)| !resigned(&resolved.symbols[owner.0].name));
        let heads = owners.chain(interfaces).chain(phases).chain(touches);
        result.extend(heads.filter(|(owner, _)| own(*owner)).map(|(_, id)| target(id)));
        for decl in &file.decls {
            let (name, pos, orders) = match &decl.kind {
                DeclKind::Routine(routine) => {
                    (routine.name.join("."), routine.name_pos, &routine.order[..])
                }
                DeclKind::Patch(patch) => (patch.name.clone(), decl.pos, &patch.order[..]),
                DeclKind::Stage { name, order }
                | DeclKind::Phase { name, order }
                | DeclKind::Generate { name, order, .. } => (name.clone(), decl.pos, &order[..]),
                DeclKind::State { name, .. } | DeclKind::Impl { name, .. } => {
                    (name.clone(), decl.pos, &[][..])
                }
                _ => continue,
            };
            if !initial(&name) || resigned(&name) {
                continue;
            }
            let bounds = resolved.bounds.get(&(at, pos)).into_iter().flatten();
            result.extend(bounds.map(|&(_, id)| target(id)));
            for &(owner, index, id) in &resolved.order_targets {
                let sym = &resolved.symbols[owner.0];
                let order = orders.get(index).filter(|order| !order.optional);
                let Some(order) = order.filter(|_| sym.file == at && sym.name == name) else {
                    continue;
                };
                result.insert(target(id));
                // 数据生成器写作 `模块.阶段`，指那个模块的贡献，阶段可以声明在别处。
                if let (DeclKind::Generate { .. }, Some((_, path))) =
                    (&decl.kind, order.target.split_last())
                {
                    result.insert(module(&path.join(".")));
                }
            }
        }
        for (name, used) in self.patch_names(at, checked) {
            let moved = intro.is_some_and(|intro| intro.selectors.contains_key(&name));
            if !moved && initial(&name) {
                result.extend(used);
            }
        }
        // 没有用到的声明形式也绑定注册表、记录和字段的提供者。
        for (form, binding) in &self.forms.declarations {
            if form.pkg == *pkg {
                let registries = binding.field_registries.values();
                let used = [&binding.registry, &binding.record].into_iter().chain(registries);
                result.extend(used.map(key));
                result.extend(binding.field_providers.values().map(|pkg| module(pkg)));
            }
        }
        // 登记的内容是所属注册表的记录。
        for application in self.forms.applications.iter().filter(|app| app.file == at) {
            result.insert(module(&application.form.pkg));
            let binding = self.forms.declarations.get(&application.form);
            result.extend(binding.map(|binding| key(&binding.record)));
        }
        result
    }

    /// 第 at 个模块的补丁在声明头里写出的名字：目标、目标所属的类型和选择器中的名字。目标是扩展的
    /// 成员时，还有贡献它的模块。
    pub(super) fn patch_names(
        &self,
        at: usize,
        checked: &faux::CheckedUses,
    ) -> BTreeMap<String, BTreeSet<String>> {
        let resolved = &checked.resolution;
        let target = |id: SymId| {
            let sym = &resolved.symbols[id.0];
            format!("{}::{}", sym.module, sym.name)
        };
        let receivers = resolved.methods.iter().filter_map(|((owner, _), method)| match owner {
            Owner::Sym(id) => Some((target(*method), target(*id))),
            Owner::Intrinsic(_) => None,
        });
        let receivers = receivers.collect::<BTreeMap<_, _>>();
        let mut result = BTreeMap::<String, BTreeSet<String>>::new();
        for ((file, index), name) in &checked.patches {
            if *file == at {
                let used = selectors(resolved, at, *index).map(|(_, id)| target(id));
                result.entry(name.clone()).or_default().extend(used);
            }
        }
        let fields = self.fields();
        for patch in &self.complete(&self.modules()[at]).patches {
            let used = result.entry(clause(&patch.id.name).0.to_owned()).or_default();
            // 字段默认值和变体回退在图中是内部声明，按它们所属的成员取得类型。
            let member = self.target_member(&patch.target.decl);
            if let Some(field) = member.and_then(|name| fields.get(&name)) {
                used.insert(key(field.owner));
                if field.extension {
                    used.insert(format!("{}::", self.modules()[field.package].pkg));
                }
                continue;
            }
            let mut id = &patch.target.decl;
            while let Some(parent) = id.derivation() {
                id = &parent.owner;
            }
            used.insert(key(&types::written_owner(id)));
        }
        for used in result.values_mut() {
            let owners = used.iter().filter_map(|name| receivers.get(name).cloned());
            let owners = owners.collect::<Vec<_>>();
            used.extend(owners);
        }
        result
    }

    // 检查全部语法，并给出名字和成员调用绑定的声明。
    pub(in crate::release) fn checked_targets(&self) -> Check<(Vec<BTreeMap<ast::NodeId, String>>, faux::CheckedUses)> {
        let checked =
            faux::resolve_uses(self.syntax().to_vec()).map_err(|errors| errors.join("\n"))?;
        Ok((node_targets(self, &checked.resolution), checked))
    }

    fn site_name(&self, pkg: &str, name: String) -> String {
        let introduced = self.introduced_id(&Id::named(pkg.to_owned(), name.clone()));
        introduced.map_or(name, |id| id.name)
    }

    fn site_owner(&self, file: &File, at: usize, decl: &ast::Decl) -> String {
        match &decl.kind {
            DeclKind::Routine(routine) => {
                let name = self.site_name(&file.module.join("."), routine.name.join("."));
                format!("fn {name}")
            }
            _ => owner(at, decl),
        }
    }

    /// 逐文件列出名字和成员调用的节点及其含义，包括局部变量和补丁中的 `host.x`。
    pub(in crate::release) fn node_meanings(&self) -> Check<Vec<BTreeMap<ast::NodeId, Meaning>>> {
        let (names, mut checked) = self.checked_targets()?;
        let resolved = &checked.resolution;
        let binders = resolved.binders.iter();
        let binders = binders
            .map(|(&at, &local)| (local.0, at))
            .collect::<BTreeMap<_, _>>();
        let locals = resolved
            .refs
            .iter()
            .filter_map(|(&at, target)| match target {
                Target::Local(local) => Some((at, *binders.get(&local.0)?)),
                _ => None,
            });
        checked.hosts.extend(locals);
        let mut result = vec![BTreeMap::new(); self.syntax().len()];
        for (file, targets) in names.into_iter().enumerate() {
            let targets = targets.into_iter();
            result[file].extend(targets.map(|(node, name)| (node, Bound::Declared(name))));
        }
        for ((file, node), (host, binder)) in checked.hosts {
            result[file].insert(node, Bound::Local(host, binder));
        }
        for (file, node) in checked.members {
            result[file].entry(node).or_insert(Bound::Member);
        }
        let mut meaning = |file: usize, node, bound| {
            let ty = checked.types.remove(&(file, node));
            (node, Meaning { bound, ty })
        };
        Ok(result
            .into_iter()
            .enumerate()
            .map(|(file, targets)| {
                let targets = targets.into_iter();
                targets
                    .map(|(node, bound)| meaning(file, node, bound))
                    .collect()
            })
            .collect())
    }

    // 节点号只在归档中有意义，另写明所在的声明和工程原文中的位置。
    pub(super) fn describe_node(&self, module: &str, node: ast::NodeId, written: Option<String>) -> String {
        let mut places = vec![];
        if let Some(at) = self.modules().iter().position(|m| m.pkg == module) {
            let contains = |decl: &ast::Decl| {
                let mut found = false;
                let _ = syntax::nodes(&mut json!(decl), &mut |id, _| {
                    found |= id == node;
                    Ok(id)
                });
                found
            };
            let decls = &self.syntax()[at].1.decls;
            let found = decls.iter().position(contains);
            places.extend(found.map(|i| match &decls[i].kind {
                DeclKind::Routine(_)
                | DeclKind::Patch(_)
                | DeclKind::Record { .. }
                | DeclKind::Enum { .. } => owner(i, &decls[i]),
                _ => format!("声明 {}", i + 1),
            }));
            places.extend(written.or_else(|| self.node_location(at, node)));
        }
        if places.is_empty() {
            return format!("节点 {}", node.0);
        }
        format!("节点 {}（{}）", node.0, places.join("，"))
    }

    /// written 给出保留下来的节点在本次草稿中的位置。没有草稿时用本版工程中的位置。
    pub(in crate::release) fn check_lexical_bindings(
        &self,
        after: &Release,
        removed: &BTreeSet<String>,
        pairing: Pairing<'_>,
        written: &dyn Fn(&str, ast::NodeId) -> Option<String>,
    ) -> Check<()> {
        // 即使包集合没有变化，给已有包追加子句也能改变通配引入的解析结果。
        // 改了声明头也一样，新增的类型形参会遮住体内的同名类型。
        if removed.is_empty()
            && self.modules().len() == after.modules().len()
            && self
                .syntax()
                .iter()
                .zip(after.syntax())
                .all(|((_, a), (_, b))| a.module == b.module && signatures::same_heads(a, b))
        {
            return Ok(());
        }
        // 本侧重新引入的模块从头编号，不能拿它的节点号与合并结果比较。
        let sources = |r: &Release| -> Check<BTreeMap<String, String>> {
            let names = r.modules().iter().map(|m| m.pkg.clone());
            Ok(names.zip(r.source_identities()?).collect())
        };
        let mut retained = None;
        if let Pairing::Merged(base) = pairing {
            let own = sources(self)?;
            let mut items = sources(base)?;
            items.retain(|pkg, origin| own.get(pkg) == Some(origin));
            retained = Some(items);
        }
        let shared = pairing
            .base()
            .into_iter()
            .flat_map(|r| r.modules().iter().zip(r.syntax()))
            .filter(|(m, _)| {
                retained
                    .as_ref()
                    .is_none_or(|items| items.contains_key(&m.pkg))
            })
            .map(|(m, (_, file))| (m.pkg.as_str(), file.nodes))
            .collect();
        let current = bindings(after, removed, &shared, pairing)?;
        for (site, old) in bindings(self, removed, &shared, pairing)? {
            // 约束和 touches 写在声明头里。头部改写后按原来的写法找到同一项。
            let mut place = Cow::Borrowed(&site);
            if let (pkg, Site::Bound(owner, index) | Site::Touches(owner, index)) = &site {
                let bound = matches!(site.1, Site::Bound(..));
                let name = owner.strip_prefix("fn ").unwrap_or(owner);
                let id = Id::named(pkg.clone(), name.into());
                let Some(at) = self.constraint_in(after, &id, *index, bound) else {
                    continue;
                };
                if at != *index {
                    let owner = owner.clone();
                    let moved = match bound {
                        true => Site::Bound(owner, at),
                        false => Site::Touches(owner, at),
                    };
                    place = Cow::Owned((pkg.clone(), moved));
                }
            }
            if let Some(new) = current.get(&*place) {
                // 仅在声明中用到的名字（如未实际写入的 touches 根）未必出现在
                // 产物的运行依赖中。重交的同名提供者也需要重新确认。
                let withdrawn = old.split_once("::").map(|(pkg, _)| pkg);
                let withdrawn = withdrawn.filter(|pkg| removed.contains(*pkg));
                let moved = || {
                    let next = self.renamed_in(after, &batch::target(&old).ok()?)?;
                    Some(key(&next) == *new)
                };
                let same = new == &old || moved() == Some(true);
                if same && withdrawn.is_none() {
                    continue;
                }
                let (module, location) = site;
                let location = match location {
                    Site::Node(id) => self.describe_node(&module, id, written(&module, id)),
                    Site::Fresh(path) => format!("修订位置 {path}"),
                    Site::Extension(decl) => format!("扩展声明 {}", decl + 1),
                    Site::Interface(name) => format!("实现 {name}"),
                    Site::Phase(name) => format!("{name} 所属阶段"),
                    Site::Order(name, n) => format!("{name} 第 {} 条先后约束", n + 1),
                    Site::Touches(name, n) => format!("{name} 第 {} 个 touches 目标", n + 1),
                    Site::Bound(name, n) => format!("声明 {name} 第 {} 个类型约束", n + 1),
                    Site::Receiver(name) => format!("方法 {name} 所属类型"),
                    Site::Selector(name, _) => format!("补丁 {name} 的选择器"),
                };
                if new == &old
                    && let Some(pkg) = withdrawn
                {
                    return Err(format!(
                        "{module} 仍依赖已撤销的 {pkg}，请重新确认 {}（{location}）",
                        described(&old)
                    ));
                }
                return Err(format!(
                    "{module} 的{location} 绑定从 {} 变为 {}，请明确修订引用或重交模块",
                    described(&old),
                    described(new)
                ));
            }
        }
        Ok(())
    }
}
