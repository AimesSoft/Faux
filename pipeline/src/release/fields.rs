//! 记录字段以所属声明和字段名寻址，来源包括扩展模块。
//! 观察只覆盖一次参考根工作的持久位置赋值，不把静态候选当成动态事件。
use super::*;
use crate::premises::Flavor;
use std::borrow::Cow;
use faux::core::{Member, Ty};
use faux_exec::{
    abi::{Fact, Layout},
    ir::Config,
    model::{Projection, Root},
    reference::{FrameMeter, ObservedWrite, Session},
};

pub(super) struct Field<'a> {
    id: Id,
    pub owner: &'a Id,
    pub member: &'a Member,
    pub package: usize,
    pub ordinal: (usize, usize),
    pub extension: bool,
}

// row.n 与 row.n() 可以合法地出现在同一表达式。方法用声明的原名，
// 只有本来会覆盖方法的成员才需要额外的路径段。归档中仍使用原始声明。
pub(super) fn aliases(modules: &[Artifact]) -> BTreeMap<String, Id> {
    let mut aliases = BTreeMap::new();
    for id in modules.iter().flat_map(|m| &m.decls).map(|d| &d.id) {
        if id.derivation().is_none()
            && let Some((owner, member)) = id.name.split_once('.')
            && !owner.starts_with('$') && !member.contains('.')
        {
            aliases.insert(key(id), Id::named(id.pkg.clone(), format!("{owner}.#member.{member}")));
        }
    }
    aliases
}

// 执行图按默认值或回退树的内部声明定位，编辑接口按拥有它的成员定位。
pub(super) fn member_names(fields: &BTreeMap<String, Field<'_>>) -> BTreeMap<String, String> {
    fields.iter().filter_map(|(name, field)| {
        Some((key(field.body_owner()?), name.clone()))
    }).collect()
}

pub(super) fn editable_target(target: &Anchor, names: &BTreeMap<String, String>) -> Value {
    let owner = key(&target.decl);
    json!({"owner":names.get(&owner).unwrap_or(&owner),"key":target.key})
}

impl<'a> Field<'a> {
    pub(super) fn body_owner(&self) -> Option<&'a Id> {
        self.member.fallback_tree.as_ref().map(|tree| &tree.decl)
            .or_else(|| self.member.initial.as_ref()?.from.as_ref())
    }
    pub(super) fn id(&self) -> Id {
        self.id.clone()
    }

    /// 模块 from 中不带 #member 的写法是否改指 methods 中的同名方法。看不见的私有方法
    /// 和变体在名字查找中都不会让位给它。
    pub(super) fn shadowed_by<'m>(
        &self,
        methods: &'m BTreeMap<Id, faux::MethodOwner>,
        from: &str,
    ) -> Option<&'m Id> {
        if self.member.fallback_tree.is_some() {
            return None;
        }
        methods.iter().find_map(|(method, found)| {
            let (_, name) = method.name.rsplit_once('.')?;
            let visible = !found.private || method.pkg == from;
            (visible && &found.owner == self.owner && name == self.member.name).then_some(method)
        })
    }
}

// 省略字段时按当前版本补默认值，构造者并未显式引用贡献包。
// 这类使用参与版本影响分析，不能变成撤回扩展的词法依赖。
fn uses_default(node: &Node, field: &Field<'_>) -> bool {
    field.member.initial.is_some()
        && matches!(&node.ty, Ty::Named { id } if id == field.owner)
        && matches!(&node.op, Op::Construct { form, names }
            if form == "record" && !names.contains(&field.member.name))
}

pub(super) fn field_defaults<'a>(
    node: &Node,
    fields: &'a BTreeMap<String, Field<'_>>,
) -> Vec<&'a str> {
    let (Op::Construct { form, .. }, Ty::Named { id }) = (&node.op, &node.ty) else {
        return vec![];
    };
    if form != "record" {
        return vec![];
    }
    let prefix = format!("{}.", key(id));
    fields
        .range(prefix.clone()..)
        .take_while(|(name, _)| name.starts_with(&prefix))
        .filter(|(_, field)| uses_default(node, field))
        .map(|(name, _)| name.as_str())
        .collect()
}

pub(super) fn projected(node: &Node, nodes: &[&Node]) -> Option<String> {
    let Op::Field { name } = &node.op else {
        return None;
    };
    let first = node.edges.first()?;
    let base = nodes.iter().find(|n| n.key == first.child)?;
    let Ty::Named { id } = &base.ty else {
        return None;
    };
    Some(format!("{}.{name}", key(id)))
}

// 从值读取字段时，临时记录的绑定和读取都在同一个表达式里。
// 普通位置读取则只有 Load 一层。按实际字段、状态或组件核对目标。
pub(super) fn read_place<'a>(node: &'a Node, nodes: &[&'a Node]) -> Option<&'a Node> {
    let input = |n: &Node, i: usize| {
        let edge = n.edges.get(i)?;
        nodes.iter().copied().find(|child| child.key == edge.child)
    };
    if !node.named && !node.key.starts_with('e') {
        return None;
    }
    let root = if node.op == Op::Block && node.edges.len() == 1 {
        let child = input(node, 0)?;
        if !matches!(child.op, Op::Bind { .. }) || !internal(child) {
            return None;
        }
        child
    } else {
        node
    };
    let place = match &root.op {
        Op::Bind { .. } => faux::lineage::temporary_projection(root, |id| nodes.iter().copied().find(|n| n.key == id))?,
        Op::Load if root.edges.first()?.r#use == faux::core::Use::Forward => input(root, 0)?,
        _ => return None,
    };
    matches!(place.op, Op::Field { .. } | Op::Resource { .. } | Op::Component { .. }).then_some(place)
}

fn internal(node: &Node) -> bool {
    !node.named && node.key.bytes().all(|b| b.is_ascii_digit())
}

// 存储、借用和继续投影仍使用原位置。一个读取不再另外报告内部位置。
fn field_use(node: &Node, nodes: &[&Node]) -> Option<String> {
    if matches!(node.op, Op::Field { .. }) {
        if nodes.iter().any(|n| {
            n.op == Op::Load && n.edges.first().is_some_and(|edge| edge.child == node.key)
                && (internal(node) || read_place(n, nodes).is_some())
        }) {
            return None;
        }
        return projected(node, nodes);
    }
    projected(read_place(node, nodes)?, nodes)
}

// 逐层按已绑定的枚举和负载类型展开。不同枚举的同名分支不能混用。
fn pattern_members(
    release: &Release,
    pattern: &faux::core::Pattern,
    ty: &Ty,
    fields: &BTreeMap<String, Field<'_>>,
    uses: &mut Vec<String>,
) {
    use faux::core::Pattern;
    let tuple = |items: &[Pattern], ty: &Ty, uses: &mut Vec<String>| {
        if let Some(types) = crate::lower::tuple_items(ty) {
            for (pattern, ty) in items.iter().zip(types) {
                pattern_members(release, pattern, ty, fields, uses);
            }
        }
    };
    match (pattern, ty) {
        (Pattern::Tuple { items }, ty) => tuple(items, ty, uses),
        (Pattern::Tag { name, payload }, Ty::Named { id }) => {
            let member = release.member_key(&key(id), name);
            let Some(field) = fields.get(&member) else {
                return;
            };
            uses.push(member);
            match payload.as_slice() {
                [] => (),
                [item] => pattern_members(release, item, &field.member.ty, fields, uses),
                many => tuple(many, &field.member.ty, uses),
            }
        }
        _ => (),
    }
}

impl Release {
    /// 按执行形的布局名和成员名取得字段或变体的编辑地址。
    pub fn member_key(&self, layout: &str, member: &str) -> String {
        self.member_address(format!("{layout}.{member}"))
    }

    pub(super) fn member_address(&self, name: String) -> String {
        self.member_aliases.get(&name).map(key).unwrap_or(name)
    }

    /// 补丁目标的编辑地址。选中字段默认值时图中的目标是内部常量，改用它所属的成员。
    pub(super) fn target_address(&self, id: &Id) -> String {
        let names = member_names(&self.fields());
        names.get(&key(id)).cloned().unwrap_or_else(|| key(id))
    }

    /// 写下补丁目标的声明。匿名函数的编号只在一份语法内有意义，取它所在的声明。
    pub(super) fn written_target(&self, id: &Id) -> String {
        let file = self.syntax().iter().find(|(_, f)| f.module.join(".") == id.pkg);
        match file.filter(|_| id.derivation().is_some()) {
            Some((_, file)) => key(&self.closure_owner(file, id)),
            None => self.target_address(id),
        }
    }

    /// 补丁目标所在的字段或变体，包括默认值和回退里的匿名函数。
    pub(super) fn target_member(&self, id: &Id) -> Option<String> {
        if id.derivation().is_some() {
            return batch::lexical_member(self, id).map(|owner| key(&owner));
        }
        member_names(&self.fields()).remove(&key(id))
    }

    /// next 新增的方法及其所属类型。
    pub(super) fn added_methods(&self, next: &[Syntax]) -> BTreeMap<Id, faux::MethodOwner> {
        let mut methods = faux::method_owners(next.to_vec());
        let old = faux::method_owners(self.syntax().to_vec());
        methods.retain(|id, _| !old.contains_key(id));
        methods
    }

    /// 本版的 name 所指声明在 other 中的地址。新增同名方法会使成员改用 #member
    /// 地址，原来的写法转指方法，跨版本查找时不能直接沿用同一个字符串。
    /// 那个地址在 other 中属于另一种声明，或属于本版中另有名字的声明时返回 None，其他声明是否
    /// 存在由调用方查询。
    pub(crate) fn address_in<'a>(&self, other: &Release, name: &'a str) -> Option<Cow<'a, str>> {
        if let Ok(id) = batch::target(name)
            && let Some(next) = self.renamed_in(other, &id)
        {
            return Some(key(&next).into());
        }
        let address: Cow<'a, str> = if let Some((owner, member)) = name.split_once(".#member.") {
            other.member_address(format!("{owner}.{member}")).into()
        } else {
            match other.member_aliases.get(name) {
                Some(_) if self.member_aliases.contains_key(name) => name.into(),
                Some(member) => key(member).into(),
                None => name.into(),
            }
        };
        // 本版的声明删去以后，另一条声明可以改用它的名字。
        if let Ok(id) = batch::target(&address)
            && other.renamed_in(self, &id).is_some_and(|old| key(&old) != name)
        {
            return None;
        }
        // 一版只有字段、另一版只有同名方法时，两者的地址相同。
        match (self.names_field(name), other.names_field(&address)) {
            (Some(a), Some(b)) if a != b => None,
            _ => Some(address),
        }
    }

    // 地址指字段或变体，还是指其他声明。没有这条声明时返回 None。
    fn names_field(&self, name: &str) -> Option<bool> {
        self.origins.get(name).map(|origin| origin.get("extension").is_some())
    }

    /// 两版放在同一份报告里时，仍在新版中的声明一律用新版的地址，已撤下的保留旧写法。
    /// 撤下的声明若把地址让给了另一条同名声明，写成 #method 或 #member，不合成一项。让出名字的
    /// 普通函数也写成 #method。
    pub fn reported_address(&self, next: &Release, name: String) -> String {
        match self.address_in(next, &name) {
            Some(new) if next.origins.contains_key(&*new) => new.into_owned(),
            _ if !next.origins.contains_key(&name) => name,
            _ if self.names_field(&name) == Some(true) => {
                qualified(&name).map_or(name, |id| key(&batch::explicit_member(id)))
            }
            _ => name.replacen("::", "::#method.", 1),
        }
    }

    /// 归档记录的地址是否指 current。记录写下时可能还没有同名方法，归档不改写，
    /// 只有现在确实属于该成员时才接受不带 #member 的旧写法。
    pub(super) fn same_address(&self, recorded: &str, current: &str) -> bool {
        recorded == current
            || self.member_aliases.get(recorded).is_some_and(|id| key(id) == current)
            || self.introduced_address(current.to_owned()) == recorded
    }

    // 遍历节点只保留游标。循槽绑定回到这次打开的序列或注册表，得到行类型。
    fn row_members(
        &self,
        pattern: &faux::core::Pattern,
        node: &Node,
        nodes: &[&Node],
        fields: &BTreeMap<String, Field<'_>>,
        uses: &mut Vec<String>,
    ) -> Option<()> {
        use faux::core::{CursorSource, Pattern};
        let first = |n: &Node| {
            let input = n.edges.first()?;
            nodes.iter().copied().find(|child| child.key == input.child)
        };
        let Op::Local { slot } = &first(node)?.op else {
            return None;
        };
        let binding = nodes
            .iter()
            .find(|n| matches!(&n.op, Op::Bind { slot: s } if &s.key == slot))?;
        let open = first(binding)?;
        let Op::OpenCursor { source } = &open.op else {
            return None;
        };
        match source {
            CursorSource::Inputs { id } => {
                pattern_members(self, pattern, &Ty::Named { id: id.clone() }, fields, uses);
            }
            CursorSource::Registry { id } => {
                let Pattern::Tuple { items } = pattern else {
                    return None;
                };
                let registry = self
                    .modules()
                    .iter()
                    .flat_map(|m| &m.decls)
                    .find(|d| d.id == *id)?;
                pattern_members(self, items.get(1)?, &registry.api.result, fields, uses);
            }
            CursorSource::Sequence => {
                let Ty::App { head, arg } = &first(open)?.ty else {
                    return None;
                };
                match &**head {
                    Ty::App { head, arg: element } if matches!(&**head, Ty::Prim { name } if name == "fixedArray") => {
                        pattern_members(self, pattern, element, fields, uses)
                    }
                    Ty::App { head, arg: key } if matches!(&**head, Ty::Prim { name } if name == "orderedMap") =>
                    {
                        let Pattern::Tuple { items } = pattern else {
                            return None;
                        };
                        pattern_members(self, items.first()?, key, fields, uses);
                        pattern_members(self, items.get(1)?, arg, fields, uses);
                    }
                    _ => pattern_members(self, pattern, arg, fields, uses),
                }
            }
            CursorSource::Rows { .. } => (),
        }
        Some(())
    }

    // 附加分支的模式属于子句入口，在宿主匹配点获取被匹配值的类型。
    pub(super) fn case_members(
        &self,
        patch: &Patch,
        fields: &BTreeMap<String, Field<'_>>,
    ) -> Vec<String> {
        let mut uses = vec![];
        if let faux::core::Advice::ExtraCase { pattern } = &patch.advice {
            let nodes = self.nodes(&patch.target.decl);
            if let Some(subject) = nodes
                .iter()
                .find(|n| n.key == patch.target.key)
                .and_then(|matched| matched.edges.first())
                .and_then(|e| nodes.iter().find(|n| n.key == e.child))
            {
                pattern_members(self, pattern, &subject.ty, fields, &mut uses);
            }
        }
        uses
    }

    pub(super) fn mentioned(
        &self,
        node: &Node,
        nodes: &[&Node],
        fields: &BTreeMap<String, Field<'_>>,
    ) -> Vec<String> {
        let subject = |i: usize| {
            let edge = node.edges.get(i)?;
            Some(&nodes.iter().find(|n| n.key == edge.child)?.ty)
        };
        let mut uses = vec![];
        match &node.op {
            Op::Construct { form, names } if matches!(form.as_str(), "record" | "variant") => {
                if let Ty::Named { id } = &node.ty {
                    uses.extend(names.iter().map(|name| self.member_key(&key(id), name)));
                }
            }
            Op::MatchOn { patterns } => {
                if let Some(ty) = subject(0) {
                    for pattern in patterns {
                        pattern_members(self, pattern, ty, fields, &mut uses);
                    }
                }
            }
            Op::Conditions { checks } => {
                for (i, check) in checks.iter().enumerate() {
                    if let faux::core::Condition::Present { pattern } = check
                        && let Some(ty) = subject(i)
                    {
                        let inner = match ty {
                            Ty::App { head, arg } if matches!(&**head, Ty::Prim { name } if name == "optional") => {
                                &**arg
                            }
                            _ => ty,
                        };
                        pattern_members(self, pattern, inner, fields, &mut uses);
                    }
                }
            }
            Op::AdvanceRow { pattern, .. } => {
                let _ = self.row_members(pattern, node, nodes, fields, &mut uses);
            }
            _ => uses.extend(field_use(node, nodes).map(|name| self.member_address(name))),
        }
        uses
    }
}

// 表键和集合元素只能随容器加入、撤下。外层已经是键时，内部表值也属于键。
// 记录和变体只展开一层，反查包含关系时按声明和是否在键中截断递归。
fn named_values<'a>(ty: &'a Ty, in_key: bool, visit: &mut impl FnMut(&'a Id, bool)) {
    match ty {
        Ty::Named { id } => visit(id, in_key),
        Ty::App { head, arg } => match &**head {
            Ty::Prim { name } if name == "Id" => (),
            Ty::Prim { name } if name == "set" => named_values(arg, true, visit),
            Ty::App { head, arg: key } if matches!(&**head,Ty::Prim{name} if matches!(name.as_str(),"map"|"orderedMap")) => {
                named_values(key, true, visit);
                named_values(arg, in_key, visit);
            }
            _ => {
                named_values(arg, in_key, visit);
                named_values(head, in_key, visit);
            }
        },
        _ => (),
    }
}

#[derive(Default, Clone, Copy)]
struct Roles {
    value: bool,
    membership: bool,
}

impl Roles {
    fn any(self) -> bool {
        self.value || self.membership
    }

    fn merge(&mut self, other: Self, in_key: bool) {
        self.value |= other.value && !in_key;
        self.membership |= other.membership || (other.value && in_key);
    }

    fn annotate(self, site: &mut Value) {
        if self.membership {
            site["kind"] = json!(if self.value { "valueAndMembership" } else { "membership" });
        }
    }
}

type Owners<'a> = BTreeMap<&'a Id, Roles>;

fn enclosing<'a>(field: &Field<'a>, fields: &BTreeMap<String, Field<'a>>) -> Owners<'a> {
    let mut parents = BTreeMap::<_, Vec<_>>::new();
    for member in fields.values() {
        named_values(&member.member.ty, false, &mut |id, in_key| {
            parents.entry(id).or_default().push((member.owner, in_key))
        });
    }
    let mut owners = Owners::new();
    let mut pending = vec![(field.owner, false)];
    while let Some((id, in_key)) = pending.pop() {
        let roles = owners.entry(id).or_default();
        let seen = if in_key { &mut roles.membership } else { &mut roles.value };
        if !*seen {
            *seen = true;
            if let Some(next) = parents.get(id) {
                pending.extend(next.iter().map(|&(parent, key)| (parent, in_key || key)));
            }
        }
    }
    owners
}

fn roles(ty: &Ty, owners: &Owners<'_>) -> Roles {
    let mut found = Roles::default();
    named_values(ty, false, &mut |id, in_key| {
        if let Some(&child) = owners.get(id) {
            found.merge(child, in_key);
        }
    });
    found
}

/// 反向走位置形成路径。复合赋值会先把左边保存到别名槽。
fn assigns(nodes: &[&Node], write: &Node, field: &str, owners: &Owners<'_>) -> Roles {
    let mut found = Roles::default();
    let mut node = write;
    let mut seen = BTreeSet::new();
    while seen.insert(node.key.as_str()) {
        let Some(edge) = node.edges.first() else { break };
        let Some(dst) = nodes.iter().find(|n| n.key == edge.child) else { break };
        if node.key == write.key {
            found = roles(&dst.ty, owners);
        }
        if projected(dst, nodes).as_deref() == Some(field) {
            found.value = true;
        }
        node = match &dst.op {
            Op::LocalPos { slot } => {
                let Some(binding) = nodes
                    .iter()
                    .find(|n| matches!(&n.op,Op::Alias{slot:item} if &item.key == slot))
                else { break };
                binding
            }
            Op::Field { .. } | Op::Inside | Op::Index => dst,
            _ => break,
        }
    }
    found
}

fn resources(release: &Release, cfg: &Config, write: &ObservedWrite) -> Option<BTreeSet<String>> {
    let place = &write.place;
    let mut layout = match &place.root {
        Root::Resource(root) => &cfg.resources.get(root)?.0,
        Root::Component(_, component, _) => cfg.components.get(component)?,
        Root::Local(..) => return None,
    };
    let mut names = BTreeSet::new();
    for (projection, _) in &place.path {
        layout = match (cfg.layouts.get(layout)?, projection) {
            (Layout::Record(fields), Projection::Field(name)) => {
                names.insert(release.member_key(layout, name));
                fields.get(name)?
            }
            (Layout::Array(element) | Layout::FixedArray(element, _), Projection::Index(_)) => {
                element
            }
            (Layout::Map(_, value), Projection::Key(_)) => value,
            (Layout::Sum(variants), Projection::Case(tag)) => {
                names.insert(release.member_key(layout, tag));
                variants.get(tag)?
            }
            _ => return None,
        };
    }
    for (layout, member) in &write.members {
        names.insert(release.member_key(layout, member));
    }
    Some(names)
}

impl Release {
    pub(super) fn fields(&self) -> BTreeMap<String, Field<'_>> {
        let mut fields = BTreeMap::new();
        for (package, module) in self.modules().iter().enumerate() {
            // 删除的声明仍占着原来的位置，后面各类型的成员不换序号。
            let removed = self.removed_slots.get(&module.pkg).map_or(&[][..], Vec::as_slice);
            let position = |i: usize| i + removed.iter().filter(|at| **at <= i).count();
            let declared = module
                .decls
                .iter()
                .enumerate()
                .map(|(i, d)| (false, position(i), &d.id, &d.members));
            let extensions = module
                .extensions
                .iter()
                .enumerate()
                .map(|(i, e)| (true, i, &e.target, &e.members));
            for (extension, i, owner, items) in declared.chain(extensions) {
                for (j, member) in items.iter().enumerate() {
                    if member.api.is_some() {
                        continue;
                    }
                    let id = Id::named(owner.pkg.clone(), format!("{}.{}", owner.name, member.name));
                    let id = self.member_aliases.get(&key(&id)).cloned().unwrap_or(id);
                    fields.insert(
                        key(&id),
                        Field {
                            id,
                            owner,
                            member,
                            package,
                            ordinal: (i, j),
                            extension,
                        },
                    );
                }
            }
        }
        fields
    }

    pub(super) fn member_nodes<'a>(&'a self, field: &Field<'a>) -> Vec<&'a Node> {
        if let Some(tree) = &field.member.fallback_tree {
            tree.body.nodes.iter().collect()
        } else if let Some(id) = field.body_owner() {
            self.nodes(id)
        } else {
            self.folded_nodes(&field.id()).collect()
        }
    }

    // 默认值可能作为求值常量发射，回退树则附着于变体。
    // 对外同时保留可编辑的成员身份，便于从被调用者反查。
    pub(super) fn member_uses(
        &self,
        name: &str,
        fields: &BTreeMap<String, Field<'_>>,
        mut visit: impl FnMut(&Node, &Value),
    ) -> (Vec<Value>, Vec<Value>) {
        let mut uses = vec![];
        let mut defaults = vec![];
        let target = fields.get(name);
        for (owner, field) in fields {
            let nodes = self.member_nodes(field);
            for node in &nodes {
                if target.is_some_and(|field| uses_default(node, field)) {
                    defaults.push(json!({"owner":owner,"key":node.key,"site":node.site}));
                }
                if query::site_references(node, &nodes)
                    .0
                    .into_iter()
                    .chain(self.mentioned(node, &nodes, fields))
                    .any(|dep| dep == name)
                {
                    let usage = json!({"owner":owner,"key":node.key,"site":node.site});
                    visit(node, &usage);
                    uses.push(usage);
                }
            }
        }
        (uses, defaults)
    }

    pub(super) fn member_content(&self, field: &Field<'_>) -> Value {
        json!((field.member, self.member_nodes(field)))
    }

    /// 在初始状态运行一次独立的参考工作。只记录已提交的持久根写入。
    pub fn observe(&self, entry: &str, args: &[Value]) -> Check<Observation> {
        let loaded = Arc::new(self.analysis_program()?);
        loaded.message_entry(entry)?;
        let config = &loaded.program.config;
        let mut session = Session::new(&loaded.program)?;
        // 独立执行只观察本次工作，结束后丢弃它发出的采用请求。
        session.set_extern_handler(crate::program::bind_reference(
            self,
            &Default::default(),
            loaded.clone(),
        ));
        let meter = FrameMeter {
            budget: config.budget,
            fuel: config.fuel,
        };
        let (result, writes) = session
            .root_observed(entry, args, 0, false, meter)?
            .map_err(|fault| format!("{:?} @ {}", fault.kind, fault.site))?;
        let mut observations = vec![];
        let mut key_membership = true;
        for write in writes {
            let Some(fields) = resources(self, config, &write) else {
                continue;
            };
            key_membership &= !write.unknown_keys;
            let (owner, key, path): (String, String, Value) =
                serde_json::from_str(&write.site.node)
                    .map_err(|e| format!("写入位点没有来源：{e}"))?;
            let mut item = json!({"owner":owner,"key":key,"path":path,"fields":fields,"write":write});
            if let Some(source) = self.project_site(&owner, crate::source_key(&key)) {
                item["projectSource"] = source;
            }
            observations.push(item);
        }
        Ok(Observation {
            version: self.version().to_owned(),
            project_revision: self.project_revision().map(str::to_owned),
            entry: entry.to_owned(),
            args: args.to_vec(),
            suspended: result.is_none(),
            result,
            writes: observations,
            key_membership,
        })
    }

    pub fn inspect_observed(&self, name: &str, observed: &Observation) -> Check<Value> {
        if observed.version != self.version() {
            return Err("观察与程序版本不符".into());
        }
        if observed.project_revision.as_deref() != self.project_revision() {
            return Err("观察与工程修订不符".into());
        }
        let mut report = self.inspect_field(name)?;
        self.annotate_query(name, &mut report);
        if !observed.key_membership
            && let Some(unknown) = report["writers"]["unknown"].as_array_mut()
        {
            unknown.push(json!({"kind":"unobservedMembership","source":"reference"}));
        }
        let key_member = json!([report["owner"], report["definition"]["name"]]);
        let writes = observed.writes.iter().filter_map(|w| {
            // 既有观察记录中的字段可能仍是物理布局名。
            let value = w["fields"].as_array()?.iter().filter_map(Value::as_str)
                .any(|id| id == name || self.member_aliases.get(id).is_some_and(|alias| key(alias) == name));
            let mut actions = vec![];
            for (field, action) in [("removedKeys", "remove"), ("insertedKeys", "insert")] {
                if w["write"][field].as_array().is_some_and(|items| items.contains(&key_member)) {
                    actions.push(action);
                }
            }
            let roles = Roles { value, membership: !actions.is_empty() };
            if !roles.any() {
                return None;
            }
            let mut write = w.clone();
            if roles.membership {
                roles.annotate(&mut write);
                write["membership"] = json!(actions);
            }
            Some(write)
        }).collect::<Vec<_>>();
        report["writers"]["observed"] = json!({"source":"reference","entry":observed.entry,
            "args":observed.args,"suspended":observed.suspended,"writes":writes});
        Ok(report)
    }

    pub(super) fn analysis_program(&self) -> Check<Loaded> {
        self.load_program(Default::default())
    }

    pub(super) fn inspect_field(&self, name: &str) -> Check<Value> {
        let fields = self.fields();
        let Some(field) = fields.get(name) else {
            return Err(format!("声明或成员不存在：{name}"));
        };
        let layout = key(field.owner);
        let storage = format!("{layout}.{}", field.member.name);
        let owners = enclosing(field, &fields);
        let mut in_components = Roles::default();
        let mut mutators = BTreeSet::new();
        for decl in self.modules().iter().flat_map(|m| &m.decls) {
            if decl.kind == faux::core::Kind::Component {
                if let Some(&roles) = owners.get(&decl.id) {
                    in_components.merge(roles, false);
                }
            } else if decl.id.pkg == "std.core"
                && matches!(decl.id.name.as_str(),
                    "Map.remove" | "OrderedMap.remove" | "Set.insert" | "Set.remove"
                    | "Array.push" | "Array.pop" | "Array.clear")
                && decl.body.is_none()
                && faux::standard::provides(decl, |_| None)
            {
                mutators.insert(&decl.id);
            }
        }
        let (mut uses, mut defaults) = self.member_uses(name, &fields, |_, _| {});
        for patch in self.patches() {
            if self.case_members(patch, &fields).iter().any(|id| id == name) {
                uses.push(json!({"owner":key(&patch.id),"key":"$entry","kind":"pattern"}));
            }
        }
        let member_bodies = fields.values().filter_map(Field::body_owner).collect::<BTreeSet<_>>();
        // 关闭的通知仍可修改，共享条件只有一处词法使用。写入者只统计执行图。
        for scope in self.definitions_by_module().flat_map(faux::lineage::scopes) {
            if member_bodies.contains(scope.id) {
                continue;
            }
            let nodes = scope.nodes().chain(self.folded_nodes(scope.id)).collect::<Vec<_>>();
            for node in &nodes {
                let defaulted = uses_default(node, field);
                if !defaulted && !self.mentioned(node, &nodes, &fields).iter().any(|s| s == name) {
                    continue;
                }
                let condition = self.conditions.get(scope.id)
                    .is_some_and(|c| c.sites.contains(&node.key));
                if condition && revision::clause(&scope.id.name).1 != 0 {
                    continue;
                }
                let mut site = json!({"owner":key(scope.id),"key":node.key,"site":node.site});
                if condition {
                    site["kind"] = json!("condition");
                }
                if defaulted {
                    defaults.push(site);
                } else {
                    uses.push(site);
                }
            }
        }
        let mut possible = vec![];
        let (_, mut unknown) = self.dependencies();
        for module in self.modules() {
            // 保存闭包只写入函数值。环境中的副本不是可沿持久位置投影的记录。
            for decl in &module.decls {
                for slot in &decl.api.captures {
                    if roles(&slot.ty, &owners).any() {
                        unknown.push(json!({"kind":"closureEnvironment","owner":key(&decl.id),"slot":slot.key}));
                    }
                }
            }
            for scope in faux::lineage::scopes(module) {
                let nodes = scope.nodes().collect::<Vec<_>>();
                for node in &nodes {
                    let site = || json!({"owner":key(scope.id),"key":node.key,"site":node.site});
                    let changes = match &node.op {
                        Op::Install { id } | Op::Remove { id } => owners.get(id).copied().unwrap_or_default(),
                        Op::Destroy => in_components,
                        Op::Store | Op::Insert | Op::InsertKey => assigns(&nodes, node, &storage, &owners),
                        // 这些标准操作直接写接收者。按执行图中的调用点报告，保留借用未知项。
                        Op::Apply { plan } if plan.receiver
                            && matches!(&plan.target, faux::core::PlanTarget::Decl(id) if mutators.contains(id)) => {
                            node.edges.first()
                                .and_then(|arg| nodes.iter().find(|n| n.key == arg.child))
                                .map(|args| assigns(&nodes, args, &storage, &owners))
                                .unwrap_or_default()
                        }
                        _ => Roles::default(),
                    };
                    if changes.any() {
                        let mut item = site();
                        changes.annotate(&mut item);
                        possible.push(item);
                    }
                    if matches!(&node.op, Op::Arguments { .. })
                        && matches!(&node.ty, Ty::Args{slots} if slots.iter().any(|slot|slot.mode == faux::core::Mode::Inout))
                    {
                        let mut item = site();
                        item["kind"] = json!("inout");
                        unknown.push(item);
                    }
                }
            }
        }
        let dependencies = self.layout_uses(&layout, &field.member.name);
        let (implementations, why) = match dependencies {
            Ok(rows) => (rows, None),
            Err(why) => (vec![], Some(why)),
        };
        let origin = &self.origins[name];
        let file = &self.syntax()[field.package].1;
        let introduced = self.introduced_member(file, field);
        let nodes = self.member_nodes(field);
        let anonymous = nodes
            .iter()
            .filter_map(|node| match &node.op {
                Op::MakeFn { target } if target.derivation().is_some() => Some(key(target)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut unresolved = vec![];
        let calls = std::cell::OnceCell::new();
        let sites = nodes
            .iter()
            .map(|node| {
                let mut item = json!(node);
                let (mut deps, open) = query::site_references(node, &nodes);
                if let Some(kind) = open {
                    unresolved.push(json!({"owner":name,"key":node.key,"kind":kind}));
                }
                deps.extend(self.mentioned(node, &nodes, &fields));
                item["references"] = json!(deps);
                let omitted = field_defaults(node, &fields);
                if !omitted.is_empty() {
                    item["fieldDefaults"] = json!(omitted);
                }
                query::describe_indexed_callee(self, node, &nodes, &fields, &calls, &mut item);
                item
            })
            .collect::<Vec<_>>();
        let revision =
            digest(&serde_json::to_vec(&self.member_content(field)).map_err(|e| e.to_string())?);
        let layers = self.order.iter().filter_map(|id| {
            let p = self.patches().find(|p| &p.id == id)?;
            (Some(&p.target.decl) == field.body_owner()).then(||
                json!({"id":key(id),"key":p.target.key,"advice":p.advice}))
        }).collect::<Vec<_>>();
        Ok(
            json!({"id":name,"version":self.version(),"owner":layout,"definition":field.member,
            "origin":origin,"extension":field.extension,"revision":revision,"uses":uses,"defaultUses":defaults,"sites":sites,"unknown":unresolved,
            "editableBody":field.published_body(file)?,"introducedBody":field.published_body(&introduced)?,"anonymous":anonymous,"layers":layers,
            "writers":{"possible":possible,"unknown":unknown,"observed":null},
            "implementations":implementations,"unavailable":why}),
        )
    }

    // 由编译后实际区域的前提反查字段和传递布局，包括内联带入的依据。
    fn layout_uses(&self, layout: &str, member: &str) -> Check<Vec<Value>> {
        let loaded = self.analysis_program()?;
        let depends = |fact: &Fact| match fact {
            Fact::Field(id, name) | Fact::Offset(id, name) => id == layout && name == member,
            Fact::Layout(id) | Fact::Whole(id) | Fact::Variants(id) => id == layout,
            _ => false,
        };
        let mut result = vec![];
        for (kind, flavor) in [("full", Flavor::Full), ("open", Flavor::Open)] {
            for (region, premises) in loaded.version_premises(flavor)? {
                for record in premises {
                    let fact = record.premise;
                    let via = fact
                        .because
                        .iter()
                        .filter(|f| depends(f))
                        .collect::<Vec<_>>();
                    if depends(&fact.key) || !via.is_empty() {
                        result.push(json!({"flavor":kind,"region":region,"through":record.through,"fact":fact.key,"because":via}));
                    }
                }
            }
        }
        Ok(result)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    version: String,
    #[serde(default, rename = "projectRevision", skip_serializing_if = "Option::is_none")]
    project_revision: Option<String>,
    entry: String,
    args: Vec<Value>,
    suspended: bool,
    result: Option<Value>,
    writes: Vec<Value>,
    #[serde(default, rename = "keyMembership")]
    key_membership: bool,
}
