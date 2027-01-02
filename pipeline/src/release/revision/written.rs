//! 选中的操作引用哪些声明，以写下它的原文为准。发射会把一条语句拆成多种节点，按节点的
//! 形状列举总会漏掉一些。原文中每个名字绑定的声明、每个表达式的类型都算，遇到作者写的
//! `{ … }` 停下，里面的代码只由外面的操作安排何时执行。匿名函数的值就是它的函数体，全部
//! 计入。没有写出的实参和字段取默认值，沿默认值的表达式继续。
use super::*;
use ast::NodeId;
use std::cell::OnceCell;

pub(super) fn id(value: &Value) -> Option<NodeId> {
    serde_json::from_value(value.get("id")?.clone()).ok()
}

// 选择器 `at node 6` 中的编号属于目标所在的文件，与这份语法无关。
fn own((key, value): &(&String, &Value)) -> bool {
    *key != "Node" || value.get("whole").is_none()
}

pub(super) fn find(value: &Value, wanted: NodeId) -> Option<&Value> {
    if id(value) == Some(wanted) {
        return Some(value);
    }
    match value {
        Value::Object(fields) => {
            let mut fields = fields.iter().filter(own);
            fields.find_map(|(_, value)| find(value, wanted))
        }
        Value::Array(items) => items.iter().find_map(|value| find(value, wanted)),
        _ => None,
    }
}

// 去掉编号和行列，两份语法才能比较。
pub(super) fn plain(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields = fields.iter().filter(|(key, _)| *key != "id" && *key != "pos");
            fields.map(|(key, value)| (key.clone(), plain(value))).collect()
        }
        Value::Array(items) => items.iter().map(plain).collect(),
        value => value.clone(),
    }
}

/// 语句标签所选的语句在两版之间的变化。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Statement {
    /// 选中的不是整条语句。
    None,
    /// 原文和里面名字的含义都没有变。
    Same,
    /// 作者改写了这条语句。
    Rewritten,
    /// 原文没有变，里面的名字改了含义。
    Changed,
}

// 状态的类型实参另存在文件上，放回它所在的节点。
fn embed(value: &mut Value, file: &File) {
    match value {
        Value::Object(items) => {
            let id = items.get("id").and_then(|id| serde_json::from_value(id.clone()).ok());
            if let Some(ty) = id.and_then(|id: NodeId| file.state_args.get(&id)) {
                items.insert("state".into(), json!(ty));
            }
            let items = items.iter_mut().filter(|(key, value)| own(&(*key, &**value)));
            items.for_each(|(_, value)| embed(value, file));
        }
        Value::Array(items) => items.iter_mut().for_each(|item| embed(item, file)),
        _ => (),
    }
}

// 依次访问原文中的节点。inside 说明要不要进入花括号，匿名函数的函数体总要进入。
pub(super) fn outline(value: &Value, inside: bool, visit: &mut impl FnMut(NodeId)) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| outline(item, inside, visit)),
        Value::Object(items) if inside || !items.contains_key("stmts") => {
            id(value).into_iter().for_each(&mut *visit);
            let lambda = |kind: &Value| kind.get("Lambda").is_some();
            let inside = inside || items.get("kind").is_some_and(lambda);
            let items = items.iter().filter(own);
            items.for_each(|(_, item)| outline(item, inside, visit));
        }
        _ => (),
    }
}

/// 依次访问第 at 个文件写到的字段：所在的节点、所属类型、字段名和是否写明了类型。
pub(super) fn members(
    file: &File,
    at: usize,
    checked: &faux::CheckedUses,
    visit: &mut impl FnMut(NodeId, &str, &str, bool),
) {
    fn walk(
        value: &Value,
        at: usize,
        checked: &faux::CheckedUses,
        visit: &mut impl FnMut(NodeId, &str, &str, bool),
    ) {
        let items = match value {
            Value::Object(items) => items,
            Value::Array(items) => {
                return items.iter().for_each(|item| walk(item, at, checked, visit));
            }
            _ => return,
        };
        if let Some(id) = id(value) {
            let steps = checked.stores.get(&(at, id)).into_iter().flatten();
            steps.for_each(|(owner, name)| visit(id, owner, name, true));
            let record = |id| checked.records.get(&(at, id));
            if let Some(uses) = Uses::of(value, record, |id| checked.resolved.contains(&(at, id))) {
                let names = uses.names.iter();
                names.for_each(|name| visit(id, uses.owner, name, uses.construct));
            }
        }
        let items = items.iter().filter(own);
        items.for_each(|(_, item)| walk(item, at, checked, visit));
    }
    walk(&tree(file), at, checked, visit);
}

/// 整个文件的声明和登记，连同状态的类型实参。
pub(super) fn tree(file: &File) -> Value {
    let mut tree = json!([file.decls, file.applications]);
    embed(&mut tree, file);
    tree
}

// 一条声明可以分别改写的各部分和名字。结构、枚举和扩展的成员，以及函数的形参各自成项，其余部分
// 另成一项。
fn pieces(item: &Value) -> Vec<(String, Value)> {
    // 用声明形式写下的登记：各个子句、回调的形参和回调的其余部分分别改写。它前面的声明数目不算。
    if let [_, app] = item.as_array().map_or(&[][..], Vec::as_slice) {
        let routine = &app["routine"];
        let name = routine["name"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let name = name.collect::<Vec<_>>().join(".");
        let entry = format!("{} {name}", app["form"].as_str().unwrap_or_default());
        let clauses = app["clauses"].as_array().into_iter().flatten();
        let clauses = clauses.map(|clause| (entry.clone(), clause.clone()));
        let mut result = clauses.collect::<Vec<_>>();
        let callback = json!({"kind":{"Routine":routine}});
        result.extend(pieces(&callback));
        return result;
    }
    let kind = item["kind"].as_object().and_then(|kind| kind.iter().next());
    let path = |value: &Value| match value {
        Value::String(name) => Some(name.clone()),
        Value::Array(path) => {
            let path = path.iter().filter_map(Value::as_str);
            Some(path.collect::<Vec<_>>().join("."))
        }
        _ => None,
    };
    let name = kind.and_then(|(_, kind)| path(&kind["name"]).or_else(|| path(&kind["target"])));
    let name = name.unwrap_or_else(|| "登记".into());
    let mut whole = item.clone();
    let mut result = vec![];
    if let Some((form, _)) = kind {
        let lists = match form.as_str() {
            "Record" | "Enum" | "Extend" => &["fields", "variants"][..],
            "Routine" => &["params"],
            _ => &[],
        };
        for list in lists {
            let Some(members) = whole["kind"][form].get_mut(list) else {
                continue;
            };
            for member in members.as_array_mut().into_iter().flat_map(std::mem::take) {
                let part = match member["binder"]["name"].as_str() {
                    Some(param) => signatures::parameter_name(&name, param),
                    None => format!("{name}.{}", member["name"].as_str().unwrap_or_default()),
                };
                result.push((part, member));
            }
        }
    }
    result.push((name, whole));
    result
}

// 局部变量 → 引入它的模式经过的枚举和变体。负载取自哪个变体，由模式决定。
fn payloads(
    value: &Value,
    variants: &dyn Fn(NodeId) -> Option<[String; 2]>,
    path: &BTreeSet<String>,
    output: &mut BTreeMap<NodeId, BTreeSet<String>>,
) {
    match value {
        Value::Object(items) => {
            let variant = id(value).and_then(variants);
            if let (Some(variant), Some(args)) = (variant, items.get("args")) {
                let mut path = path.clone();
                path.extend(variant);
                payloads(args, variants, &path, output);
                return;
            }
            if let (false, Some(id)) = (path.is_empty(), id(value)) {
                output.insert(id, path.clone());
            }
            let items = items.iter().filter(own);
            items.for_each(|(_, item)| payloads(item, variants, path, output));
        }
        Value::Array(items) => {
            let items = items.iter();
            items.for_each(|item| payloads(item, variants, path, output));
        }
        _ => (),
    }
}

/// 一版全部原文的引用。要重新检查类型，只在合并补丁时使用。
pub(in crate::release) struct Mentions<'a> {
    release: &'a Release,
    fields: BTreeMap<String, fields::Field<'a>>,
    // 逐文件列出语法节点引用的声明，包括表达式的类型中写到的。
    names: Vec<BTreeMap<NodeId, BTreeSet<String>>>,
    // 取自模式的局部变量和捕获的宿主变量，含义还取决于经过的枚举和变体。它们不是表达式的类型。
    payloads: BTreeMap<(usize, NodeId), BTreeSet<String>>,
    // 表达式自身的结构或枚举类型，字段由它决定。
    records: BTreeMap<(usize, NodeId), String>,
    // 自己就绑定到声明的表达式，同名字段与它无关。
    resolved: BTreeSet<(usize, NodeId)>,
    // 补丁在声明头里写出的名字，没有语法节点。
    patches: Vec<BTreeMap<String, BTreeSet<String>>>,
    omitted: BTreeMap<(usize, NodeId), Vec<(usize, NodeId)>>,
    trees: Vec<OnceCell<Value>>,
}

#[derive(Default)]
struct Collected {
    names: BTreeSet<String>,
    // 没有写出的实参和字段所取的默认值。只在收集选中的操作时计入，普通声明省略扩展的字段，
    // 不算引用贡献它的模块。
    defaults: Option<BTreeSet<(usize, NodeId)>>,
}

impl<'a> Mentions<'a> {
    pub(in crate::release) fn new(release: &'a Release) -> Check<Self> {
        let (targets, checked) = release.checked_targets()?;
        let mut names = targets
            .into_iter()
            .map(|targets| {
                let targets = targets.into_iter();
                let targets = targets.map(|(node, name)| (node, BTreeSet::from([name])));
                targets.collect::<BTreeMap<_, _>>()
            })
            .collect::<Vec<_>>();
        for (&(file, node), mentions) in &checked.mentions {
            names[file].entry(node).or_default().extend(mentions.iter().cloned());
        }
        let mut patterns = BTreeMap::new();
        for (at, (_, file)) in release.syntax().iter().enumerate() {
            let variants = |id| {
                let (owner, name) = checked.variants.get(&(at, id))?;
                Some([owner.clone(), release.member_key(owner, name)])
            };
            let mut found = BTreeMap::new();
            payloads(&tree(file), &variants, &BTreeSet::new(), &mut found);
            patterns.extend(found.into_iter().map(|(binder, used)| ((at, binder), used)));
        }
        let resolved = &checked.resolution;
        let binders = resolved.binders.iter().map(|(at, local)| (local.0, *at));
        let binders = binders.collect::<BTreeMap<_, _>>();
        let locals = resolved.refs.iter().filter_map(|(at, target)| match target {
            faux::resolve::Target::Local(local) => Some((*at, *binders.get(&local.0)?)),
            _ => None,
        });
        let hosts = checked.hosts.iter().map(|(at, binder)| (*at, *binder));
        let payloads = locals.chain(hosts);
        let payloads = payloads.filter_map(|(at, binder)| Some((at, patterns.get(&binder)?.clone())));
        let payloads = payloads.collect();
        // 扩展贡献的字段和变体有自己的来源，类型的来源不能代替它。
        for (&(file, node), (owner, name)) in &checked.variants {
            let member = release.member_key(owner, name);
            names[file].entry(node).or_default().insert(member);
        }
        // 关联位置没有逐段的表达式类型，由编译器直接给出经过的字段。
        for (&(file, node), steps) in &checked.stores {
            let steps = steps.iter().map(|(owner, name)| release.member_key(owner, name));
            names[file].entry(node).or_default().extend(steps);
        }
        let modules = 0..release.modules().len();
        let patches = modules.map(|at| release.patch_names(at, &checked)).collect();
        Ok(Self {
            release,
            patches,
            fields: release.fields(),
            names,
            payloads,
            records: checked.records,
            resolved: checked.resolved,
            omitted: checked.omitted,
            trees: release.syntax().iter().map(|_| OnceCell::new()).collect(),
        })
    }

    fn tree(&self, at: usize) -> &Value {
        self.trees[at].get_or_init(|| {
            tree(&self.release.syntax()[at].1)
        })
    }

    /// owner 中的 node 对应的原文引用的声明。展开登记等产生的节点没有原文，返回 None。
    pub(super) fn written(&self, owner: &Id, node: &Node) -> Option<BTreeSet<String>> {
        let wanted = self.release.syntax_node(owner, node).ok()??;
        let (at, _) = self.release.written_in(owner).ok()??;
        self.references(at, wanted)
    }

    /// 匿名函数的原文引用的声明。
    pub(super) fn function(&self, target: &Id) -> Option<BTreeSet<String>> {
        let (at, wanted) = self.release.written_function(target).ok()??;
        self.references(at, wanted)
    }

    /// 草稿新写或改写过的声明和登记，以及其中写到的全部声明。依次为模块的下标、声明的名字和
    /// 引用。字段和变体各算一项，相邻的成员有改动不算改写它们。
    pub(in crate::release) fn rewritten(&self, base: &Release) -> Vec<(usize, String, BTreeSet<String>)> {
        let mut result = vec![];
        for (at, module) in self.release.modules().iter().enumerate() {
            let earlier = base.modules().iter().position(|other| other.pkg == module.pkg);
            let earlier = earlier.map(|at| tree(&base.syntax()[at].1));
            for (part, items) in self.tree(at).as_array().into_iter().flatten().enumerate() {
                let earlier = earlier.iter().flat_map(|tree| tree[part].as_array());
                let earlier = earlier.flatten().flat_map(pieces);
                let earlier = earlier.map(|(name, item)| (name, plain(&item))).collect::<Vec<_>>();
                let items = items.as_array().into_iter().flatten();
                for (name, item) in items.flat_map(pieces) {
                    if earlier.contains(&(name.clone(), plain(&item))) {
                        continue;
                    }
                    let mut output = Collected::default();
                    self.collect(at, &item, true, &mut output);
                    if item["kind"].get("Patch").is_some() {
                        let used = self.patches[at].get(&name);
                        output.names.extend(used.into_iter().flatten().cloned());
                    }
                    result.push((at, format!("{}::{name}", module.pkg), output.names));
                }
            }
        }
        result
    }

    fn references(&self, at: usize, wanted: NodeId) -> Option<BTreeSet<String>> {
        find(self.tree(at), wanted)?;
        let mut output = Collected {
            defaults: Some(BTreeSet::new()),
            ..Collected::default()
        };
        let mut pending = vec![(at, wanted)];
        while let Some((at, node)) = pending.pop() {
            let before = output.defaults.clone().unwrap_or_default();
            if let Some(value) = find(self.tree(at), node) {
                // 选中的就是块时，只看它的结果。
                output.names.extend(self.names(at, value).cloned());
                self.collect(at, value, false, &mut output);
            }
            let defaults = output.defaults.iter().flatten();
            pending.extend(defaults.filter(|node| !before.contains(node)));
        }
        Some(output.names)
    }

    fn names(&self, at: usize, value: &Value) -> impl Iterator<Item = &String> {
        let names = id(value).and_then(|id| self.names[at].get(&id));
        // 类型参数、内建操作等没有声明。
        names.into_iter().flatten().filter(|name| name.contains("::"))
    }

    fn collect(&self, at: usize, value: &Value, inside: bool, output: &mut Collected) {
        let items = match value {
            Value::Object(items) => items,
            Value::Array(items) => {
                let items = items.iter();
                return items.for_each(|item| self.collect(at, item, inside, output));
            }
            _ => return,
        };
        if items.contains_key("stmts") && !inside {
            return;
        }
        output.names.extend(self.names(at, value).cloned());
        let payloads = id(value).and_then(|id| self.payloads.get(&(at, id)));
        output.names.extend(payloads.into_iter().flatten().cloned());
        if let Some(defaults) = &mut output.defaults
            && let Some(omitted) = id(value).and_then(|id| self.omitted.get(&(at, id)))
        {
            defaults.extend(omitted);
        }
        self.members(at, value, output);
        let lambda = |kind: &Value| kind.get("Lambda").is_some();
        let inside = inside || items.get("kind").is_some_and(lambda);
        let items = items.iter().filter(own);
        items.for_each(|(_, item)| self.collect(at, item, inside, output));
    }

    // 读写和构造的字段。没有写出的字段取默认值。
    fn members(&self, at: usize, value: &Value, output: &mut Collected) {
        let Some(uses) = Uses::of(value, |id| self.records.get(&(at, id)), |id| {
            self.resolved.contains(&(at, id))
        }) else {
            return;
        };
        for name in &uses.names {
            let member = self.release.member_key(uses.owner, name);
            if self.fields.contains_key(&member) {
                output.names.insert(member);
            }
        }
        let Some(defaults) = output.defaults.as_mut().filter(|_| uses.construct) else {
            return;
        };
        let prefix = format!("{}.", uses.owner);
        let members = self.fields.range(prefix.clone()..);
        for (name, field) in members.take_while(|(name, _)| name.starts_with(&prefix)) {
            let file = &self.release.syntax()[field.package].1;
            if !uses.names.contains(field.member.name.as_str())
                && let Some(default) = field.expression(file)
            {
                output.names.insert(name.clone());
                defaults.insert((field.package, default.id));
            }
        }
    }
}

/// 一个表达式写出的字段和它们所属的类型。
struct Uses<'a> {
    owner: &'a str,
    names: BTreeSet<&'a str>,
    /// 构造写明了类型，没有写出的字段取默认值。其余的类型由接收者推断。
    construct: bool,
}

impl<'a> Uses<'a> {
    fn of(
        value: &'a Value,
        record: impl Fn(NodeId) -> Option<&'a String>,
        resolved: impl Fn(NodeId) -> bool,
    ) -> Option<Self> {
        let kind = value.get("kind")?;
        let (owner, names) = if let Some(field) = kind.get("Field") {
            if id(value).is_some_and(resolved) {
                return None;
            }
            (&field["base"], vec![&field["name"]])
        } else {
            let fields = kind.get("Record").or_else(|| kind.get("Update"))?;
            let fields = fields["fields"].as_array().into_iter().flatten();
            (value, fields.map(|field| &field[0]).collect())
        };
        Some(Self {
            owner: record(id(owner)?)?,
            names: names.into_iter().filter_map(Value::as_str).collect(),
            construct: kind.get("Record").is_some(),
        })
    }
}

impl Release {
    pub(in crate::release) fn selects_statement(&self, anchor: &Anchor) -> bool {
        self.labelled_statement(anchor).is_some()
    }

    // 锚点选中整条语句时，它所在的文件、声明和语句。
    fn labelled_statement(&self, anchor: &Anchor) -> Option<(usize, Value, NodeId)> {
        let nodes = self.nodes(&anchor.decl);
        let node = nodes.into_iter().find(|node| node.key == anchor.key)?;
        if !matches!(node.op, Op::Mark { .. } | Op::Bind { .. } | Op::Alias { .. }) {
            return None;
        }
        let wanted = self.syntax_node(&anchor.decl, node).ok()??;
        let (at, decl) = self.written_decl(&anchor.decl, wanted)?;
        // 表达式没有 label 这一项。
        find(&decl, wanted)?.get("label")?;
        Some((at, decl, wanted))
    }

    // 写下这个节点的顶层声明或登记。
    fn written_decl(&self, owner: &Id, node: NodeId) -> Option<(usize, Value)> {
        let (at, _) = self.written_in(owner).ok()??;
        let file = &self.syntax()[at].1;
        let decls = file.decls.iter().map(|decl| json!(decl));
        let mut decls = decls.chain(file.applications.iter().map(|item| json!(item)));
        let mut decl = decls.find(|decl| find(decl, node).is_some())?;
        embed(&mut decl, file);
        Some((at, decl))
    }

    /// 合并时比较语句标签所选的语句。标签选的是位置，作者可以改写那条语句。原文没有改时，里面
    /// 每个名字绑定的声明和类型都不能变，花括号里的代码除外。局部变量的值从哪里来可以修改，
    /// 与表达式标签相同，只比较类型。
    pub(super) fn same_statement(&self, next: &Release, old: &Anchor, now: &Anchor) -> Statement {
        let sides = [
            self.labelled_statement(old),
            next.labelled_statement(now),
        ];
        let [Some(before), Some(after)] = sides else {
            return Statement::None;
        };
        let text = |(_, decl, node): &(usize, Value, NodeId)| find(decl, *node).map(plain);
        if text(&before) != text(&after) {
            return Statement::Rewritten;
        }
        let uses = |release: &Release, (at, decl, node): &(usize, Value, NodeId)| -> Check<_> {
            let mut meanings = release.node_meanings()?.swap_remove(*at);
            let mut uses = vec![];
            outline(find(decl, *node).unwrap(), false, &mut |id| {
                uses.push(meanings.remove(&id).map(|meaning| {
                    let bound = match meaning.bound {
                        Bound::Declared(name) => name,
                        Bound::Local(..) => "局部变量".into(),
                        Bound::Member => "成员".into(),
                    };
                    (bound, meaning.ty)
                }));
            });
            Ok(uses)
        };
        match (uses(self, &before), uses(next, &after)) {
            (Ok(before), Ok(after)) if before == after => Statement::Same,
            _ => Statement::Changed,
        }
    }

    /// 选中的语句自己执行的间接调用，按原文的先后排列，不含花括号里的代码和后面的语句。选中的
    /// 不是整条语句时没有结果。
    pub(super) fn statement_calls(&self, anchor: &Anchor) -> Option<Vec<&Node>> {
        let (_, decl, statement) = self.labelled_statement(anchor)?;
        let mut order = vec![];
        outline(find(&decl, statement)?, false, &mut |id| order.push(id));
        let nodes = self.nodes(&anchor.decl).into_iter();
        let calls = nodes.filter(|node| node.op == Op::CallFn).filter_map(|node| {
            let written = self.syntax_node(&anchor.decl, node).ok()??;
            Some((order.iter().position(|id| *id == written)?, node))
        });
        let mut calls = calls.collect::<Vec<_>>();
        calls.sort_by_key(|(at, _)| *at);
        Some(calls.into_iter().map(|(_, node)| node).collect())
    }

    /// 执行图中从 node 出发能到达的全部节点引用的声明。没有原文可以划定范围时使用。
    pub(super) fn reachable_references(&self, owner: &Id, node: &Node) -> BTreeSet<String> {
        let fields = self.fields();
        let mut output = BTreeSet::new();
        let mut pending = vec![(owner.clone(), node.key.clone())];
        let mut seen = BTreeSet::new();
        while let Some((owner, name)) = pending.pop() {
            if !seen.insert((owner.clone(), name.clone())) {
                continue;
            }
            let nodes = self.nodes(&owner);
            let Some(node) = nodes.iter().copied().find(|node| node.key == name) else {
                continue;
            };
            output.extend(query::references(node).0);
            output.extend(self.mentioned(node, &nodes, &fields));
            if let Op::MakeFn { target } = &node.op
                && target.derivation().is_some()
            {
                let inner = self.nodes(target);
                pending.extend(inner.iter().map(|node| (target.clone(), node.key.clone())));
            }
            pending.extend(node.edges.iter().map(|edge| (owner.clone(), edge.child.clone())));
        }
        output
    }
}
