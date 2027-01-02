//! 已有 struct 和 extend 可以单独增删字段或调换次序，类型和其余字段保留引入身份。
//! 字段次序决定布局和表键的次序，因此归档的语法保留作者写下的次序，不像追加的函数
//! 那样排到最后。每条改过的声明只记现在的字段表，不需要沿历次修改重放。
//! 旧值怎样处理由采用时的迁移决定，这里不推断两个名字是否为同一个字段。
use super::*;
use ast::{Decl, NodeId, Type};
use std::borrow::Cow;

/// 一条声明现在的字段表。没有改过的声明不写。
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FieldList {
    // 声明在定义图中的下标。
    decl: usize,
    items: Vec<Item>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Item {
    /// 声明引入时的第几个字段。
    Original(usize),
    Added(Box<Added>),
}

/// 后来加入的字段首次写下时的语法。
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Added {
    field: ast::Field,
    batch: String,
    /// 用 `was` 写明的改名，记下加入时那个旧字段的来源。旧名以后可以属于别的字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renamed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    state_args: Vec<(NodeId, Type)>,
}

impl Added {
    fn identity(&self) -> Check<String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(digest(&bytes))
    }
}

/// 声明下标和新字段名 → 旧字段的来源。只在派生时从基础版带到候选。
pub(super) type Renames = BTreeMap<(usize, String), String>;

/// 草稿中改过的一条声明，按草稿的次序列出字段。
pub(in crate::release) struct Reshaped {
    decl: usize,
    items: Vec<Draft>,
}

enum Draft {
    Kept(String, Option<ast::Path>),
    // 沿用草稿文件的节点号，加入定义图时重新分配。
    New(Box<(ast::Field, Vec<(NodeId, Type)>)>),
}

// 外部结构的字段属于宿主接口，不能单独改。
fn list(decl: &Decl) -> Option<&Vec<ast::Field>> {
    match &decl.kind {
        DeclKind::Record { fields, .. } if !decl.external => Some(fields),
        DeclKind::Extend { fields, .. } => Some(fields),
        _ => None,
    }
}

fn list_mut(decl: &mut Decl) -> Option<&mut Vec<ast::Field>> {
    match &mut decl.kind {
        DeclKind::Record { fields, .. } if !decl.external => Some(fields),
        DeclKind::Extend { fields, .. } => Some(fields),
        _ => None,
    }
}

/// `was` 写的是不是 owner 的字段 name。可以只写字段名，也可以写上类型或模块。
fn names_field(path: &[String], pkg: &str, owner: &str, name: &str) -> bool {
    let path = path.join(".");
    path == name || path == format!("{owner}.{name}") || path == format!("{pkg}.{owner}.{name}")
}

/// 声明中是否有写明改名的字段。
pub(super) fn renames(decl: &Decl) -> bool {
    list(decl).is_some_and(|fields| fields.iter().any(|field| field.was.is_some()))
}

// 逐条声明所写字段属于哪个类型。扩展的目标取自已解析的定义，不看原文怎样书写。
fn owners(release: &Release, index: usize) -> Vec<Option<Id>> {
    let module = &release.modules()[index];
    let mut extensions = module.extensions.iter().map(|extension| &extension.target);
    let decls = release.syntax()[index].1.decls.iter();
    decls
        .map(|decl| match &decl.kind {
            DeclKind::Record { name, .. } => Some(Id::named(module.pkg.clone(), name.clone())),
            DeclKind::Extend { .. } => extensions.next().cloned(),
            _ => None,
        })
        .collect()
}

fn names(fields: &[ast::Field]) -> impl Iterator<Item = &str> {
    fields.iter().map(|field| field.name.as_str())
}

/// 模块、声明中写出的类型和字段名 → 作者写下的字段，不含行列和节点号。
pub(in crate::release) fn written_fields(
    files: &[Syntax],
) -> BTreeMap<(String, String, String), Value> {
    let mut result = BTreeMap::new();
    for (_, file) in files {
        let tree = written::tree(file);
        for (at, decl) in file.decls.iter().enumerate() {
            let owner = match &decl.kind {
                DeclKind::Record { name, .. } => name.clone(),
                DeclKind::Extend { target, .. } => format!("extend {}", target.join(".")),
                _ => continue,
            };
            let kind = tree[0][at]["kind"].as_object().and_then(|kind| kind.values().next());
            let fields = kind.and_then(|kind| kind["fields"].as_array());
            for field in fields.into_iter().flatten().map(written::plain) {
                let name = field["name"].as_str().unwrap_or_default().to_owned();
                result.insert((file.module.join("."), owner.clone(), name), field);
            }
        }
    }
    result
}

/// 两份文件中逐条声明的字段名和次序是否相同。
pub(in crate::release) fn same_fields(left: &File, right: &File) -> bool {
    left.decls
        .iter()
        .zip(&right.decls)
        .all(|(a, b)| match (list(a), list(b)) {
            (Some(a), Some(b)) => names(a).eq(names(b)),
            _ => true,
        })
}

/// 改名采用以后，作者可以从保留的字段上删去 `was`，也可以恢复首次写下的那一句，身份不变。
/// 比较声明前把 left 中已在 right 删去的说明一并去掉。
pub(super) fn settle_renames(left: &mut File, right: &File) {
    for (left, right) in left.decls.iter_mut().zip(&right.decls) {
        let (Some(left), Some(right)) = (list_mut(left), list(right)) else {
            continue;
        };
        for (left, right) in left.iter_mut().zip(right) {
            if left.name == right.name && right.was.is_none() {
                left.was = None;
            }
        }
    }
}

// 把字段连同状态实参移入 file，分配新的节点号。字段自己没有节点，类型里也可能没有，例如
// `fn()`，因此另占一个编号。撤下后再写同样的字段，编号不同，批次也就不同。
fn insert(file: &mut File, field: &(ast::Field, Vec<(NodeId, Type)>)) -> Check<ast::Field> {
    file.nodes = file.nodes.checked_add(1).filter(|n| *n < u32::MAX).ok_or("节点号耗尽")?;
    let mut tree = json!(field);
    let mut mapped = BTreeMap::new();
    syntax::nodes(&mut tree, &mut |old, _| {
        let next = file.nodes.checked_add(1).filter(|n| *n < u32::MAX);
        file.nodes = next.ok_or("节点号耗尽")?;
        let new = NodeId(file.nodes);
        if mapped.insert(old, new).is_some() {
            return Err(format!("节点号重复：{}", old.0));
        }
        Ok(new)
    })?;
    let (field, args): (ast::Field, Vec<(NodeId, Type)>) =
        serde_json::from_value(tree).map_err(|e| e.to_string())?;
    for (id, ty) in args {
        let id = *mapped.get(&id).ok_or("状态实参引用不存在的节点")?;
        file.state_args.insert(id, ty);
    }
    Ok(field)
}

// 取出字段所用的状态实参。
fn detach(file: &mut File, field: ast::Field) -> Check<(ast::Field, Vec<(NodeId, Type)>)> {
    let args = additions::state_arguments(file, &field)?;
    for (id, _) in &args {
        file.state_args.remove(id);
    }
    Ok((field, args))
}

impl Reshaped {
    /// 找出草稿中字段表有变的声明，并把 new 换回原来的字段表，供其余部分按原有规则比较。
    /// 同名字段视为保留，它的类型是否改变由那次比较决定。同一类型的字段从一条声明移到
    /// 另一条时返回 None，由调用方按重新引入处理。old 是基础版的语法，同批改过的函数名已经
    /// 换好。
    pub(in crate::release) fn extract(
        base: &Release,
        index: usize,
        old: &File,
        new: &mut File,
    ) -> Check<Option<Vec<Self>>> {
        let pkg = &base.modules()[index].pkg;
        let introduced = match base.archive.introductions.get(pkg) {
            Some(intro) => intro.with_additions(base, pkg)?,
            None => Cow::Borrowed(old),
        };
        let owners = owners(base, index);
        let mut result = vec![];
        let mut withdrawn = BTreeSet::new();
        let mut added = BTreeSet::new();
        for (at, before) in old.decls.iter().enumerate() {
            let (Some(before), Some(after)) = (list(before), new.decls.get(at).and_then(list))
            else {
                continue;
            };
            let Some(ty) = &owners[at] else {
                continue;
            };
            let written = names(after).collect::<BTreeSet<_>>();
            let first = introduced.decls.get(at).and_then(list);
            let first = first.into_iter().flatten().map(|field| (&field.name, &field.was));
            let first = first.collect::<BTreeMap<_, _>>();
            let known = before.iter().map(|field| (&field.name, &field.was));
            let known = known.collect::<BTreeMap<_, _>>();
            // 保留的字段可以删去改名说明，或恢复首次写下的那一句。
            let settled = |field: &ast::Field| {
                let allowed = field.was.is_none() || first.get(&field.name) == Some(&&field.was);
                known.get(&field.name).is_some_and(|was| **was != field.was) && allowed
            };
            let same = names(before).eq(names(after)) && !after.iter().any(settled);
            // 重名留给编译器报告。
            if same || written.len() != after.len() {
                continue;
            }
            let settled = after.iter().filter(|field| settled(field));
            let settled = settled.map(|field| field.name.clone()).collect::<BTreeSet<_>>();
            let after = std::mem::take(list_mut(&mut new.decls[at]).unwrap());
            let mut kept = BTreeMap::new();
            let mut items = vec![];
            for mut field in after {
                if let Some(&was) = known.get(&field.name) {
                    // 说明不算声明的变化。改成别的旧名由后面的比较发现。
                    let now = field.was.clone();
                    if settled.contains(&field.name) {
                        field.was = was.clone();
                    }
                    items.push(Draft::Kept(field.name.clone(), now));
                    kept.insert(field.name.clone(), field);
                } else {
                    added.insert((ty, field.name.clone()));
                    items.push(Draft::New(Box::new(detach(new, field)?)));
                }
            }
            let mut restored = vec![];
            for field in before {
                restored.push(match kept.remove(&field.name) {
                    Some(field) => field,
                    None => {
                        withdrawn.insert((ty, field.name.clone()));
                        let args = additions::state_arguments(old, field)?;
                        insert(new, &(field.clone(), args))?
                    }
                });
            }
            *list_mut(&mut new.decls[at]).unwrap() = restored;
            result.push(Self { decl: at, items });
        }
        Ok(withdrawn.is_disjoint(&added).then_some(result))
    }

    /// 新字段用 `was` 写明的旧名。它必须是本次从同一声明撤下的字段，且只能改成一个。
    /// 逐项给出类型名、新名和旧名。
    fn renames(&self, pkg: &str, file: &File) -> Check<Vec<(String, &str, String)>> {
        let kept = |name: &str| {
            let mut items = self.items.iter();
            items.any(|item| matches!(item, Draft::Kept(kept, _) if kept == name))
        };
        let decl = file.decls.get(self.decl);
        let owner = match decl.map(|decl| &decl.kind) {
            Some(DeclKind::Record { name, .. }) => name,
            // 扩展字段不能写 `was`，由编译器报告。
            _ => return Ok(vec![]),
        };
        let mut result = vec![];
        let mut used = BTreeSet::new();
        for item in &self.items {
            let Draft::New(field) = item else { continue };
            let Some(path) = &field.0.was else { continue };
            let mut prior = names(decl.and_then(list).ok_or("改名的字段缺少声明")?);
            let prior = prior.find(|name| names_field(path, pkg, owner, name));
            let name = &field.0.name;
            let prior = prior.filter(|prior| !kept(prior)).ok_or_else(|| {
                let path = path.join(".");
                format!("字段 {pkg}::{owner}.{name} 的 `was {path}` 不是本次撤下的字段")
            })?;
            if !used.insert(prior) {
                return Err(format!("{pkg}::{owner}.{prior} 被写成多个新字段的旧名"));
            }
            result.push((owner.clone(), name.as_str(), prior.to_owned()));
        }
        Ok(result)
    }

    fn apply(&self, file: &mut File) -> Check<()> {
        let missing = || format!("找不到第 {} 条声明原有的字段", self.decl + 1);
        let fields = file.decls.get_mut(self.decl).and_then(list_mut);
        let mut old = std::mem::take(fields.ok_or_else(missing)?);
        let mut next = vec![];
        for item in &self.items {
            next.push(match item {
                Draft::Kept(name, was) => {
                    let at = old.iter().position(|field| field.name == *name);
                    let field = old.remove(at.ok_or_else(missing)?);
                    ast::Field { was: was.clone(), ..field }
                }
                Draft::New(field) => insert(file, field)?,
            });
        }
        // 撤下的字段连同其中的状态实参一起离开。
        for field in old {
            detach(file, field)?;
        }
        *list_mut(&mut file.decls[self.decl]).unwrap() = next;
        Ok(())
    }
}

impl FieldList {
    fn restore(&self, template: &mut File, pkg: &str) -> Check<()> {
        let invalid = || format!("字段的引入记录无效：{pkg} 声明下标 {}", self.decl);
        let fields = template.decls.get_mut(self.decl).and_then(list_mut);
        let mut original = std::mem::take(fields.ok_or_else(invalid)?)
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        if self.unchanged(original.len()) {
            return Err(invalid());
        }
        let mut next = vec![];
        for item in &self.items {
            next.push(match item {
                Item::Original(at) => {
                    let field = original.get_mut(*at).and_then(Option::take);
                    field.ok_or_else(invalid)?
                }
                Item::Added(added) => {
                    let batch = &added.batch;
                    let hashes = [Some(batch), added.renamed.as_ref()];
                    let mut hashes = hashes.into_iter().flatten();
                    if hashes.any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                        || added.renamed.is_some() != added.field.was.is_some()
                    {
                        return Err(invalid());
                    }
                    for (id, ty) in &added.state_args {
                        if template.state_args.insert(*id, ty.clone()).is_some() {
                            return Err(invalid());
                        }
                    }
                    added.field.clone()
                }
            });
        }
        if names(&next).collect::<BTreeSet<_>>().len() != next.len() {
            return Err(invalid());
        }
        for field in original.into_iter().flatten() {
            detach(template, field)?;
        }
        *list_mut(&mut template.decls[self.decl]).unwrap() = next;
        Ok(())
    }

    // 与引入时相同的字段表不需要记录。
    fn unchanged(&self, count: usize) -> bool {
        self.items.len() == count
            && self
                .items
                .iter()
                .enumerate()
                .all(|(at, item)| matches!(item, Item::Original(from) if *from == at))
    }
}

impl Introduction {
    /// 把引入时的声明换成现在的字段表。
    pub(super) fn with_fields(&self, template: &mut File, pkg: &str) -> Check<()> {
        if !self.fields.is_sorted_by(|a, b| a.decl < b.decl) {
            return Err(format!("字段的引入记录次序无效：{pkg}"));
        }
        self.fields
            .iter()
            .try_for_each(|list| list.restore(template, pkg))
    }

    // template 是引入时的声明，包括后来追加的，字段表仍为各自最初的样子。
    fn next_fields(&self, template: &File, file: &File, batch: &str) -> Check<Vec<FieldList>> {
        let mut result = vec![];
        for (at, (before, after)) in template.decls.iter().zip(&file.decls).enumerate() {
            let (Some(before), Some(after)) = (list(before), list(after)) else {
                continue;
            };
            let known = self.fields.iter().find(|list| list.decl == at);
            let mut prior = match known {
                Some(list) => list
                    .items
                    .iter()
                    .map(|item| match item {
                        Item::Original(at) => (before[*at].name.as_str(), item.clone()),
                        Item::Added(added) => (added.field.name.as_str(), item.clone()),
                    })
                    .collect::<BTreeMap<_, _>>(),
                None => names(before)
                    .enumerate()
                    .map(|(at, name)| (name, Item::Original(at)))
                    .collect(),
            };
            let mut items = vec![];
            for field in after {
                items.push(match prior.remove(field.name.as_str()) {
                    Some(item) => item,
                    None => Item::Added(Box::new(Added {
                        field: field.clone(),
                        batch: batch.to_owned(),
                        renamed: self.renames.get(&(at, field.name.clone())).cloned(),
                        state_args: additions::state_arguments(file, field)?,
                    })),
                });
            }
            let list = FieldList { decl: at, items };
            if !list.unchanged(before.len()) {
                result.push(list);
            }
        }
        Ok(result)
    }
}

impl Release {
    /// 在 files 中套用草稿的字段表。撤下的字段若含单独修订过的匿名函数，记录随之撤下。
    pub(in crate::release) fn reshape(
        &self,
        files: &mut [Syntax],
        introductions: &mut Introductions,
        drafts: &BTreeMap<String, Vec<Reshaped>>,
    ) -> Check<()> {
        if drafts.is_empty() {
            return Ok(());
        }
        for (pkg, items) in drafts {
            let (_, file) = files
                .iter_mut()
                .find(|(_, file)| file.module.join(".") == *pkg)
                .ok_or_else(|| format!("找不到要修改字段的模块：{pkg}"))?;
            for item in items {
                for (owner, name, prior) in item.renames(pkg, file)? {
                    let owner = format!("{pkg}::{owner}");
                    let origin = self.field_source(&self.member_key(&owner, &prior))?;
                    let intro = introductions.get_mut(pkg).ok_or("改名的字段缺少引入记录")?;
                    let renames = &mut intro.renames;
                    renames.insert(
                        (item.decl, name.to_owned()),
                        origin.ok_or("改名的字段缺少来源")?,
                    );
                }
                self.check_withdrawn_edits(pkg, item, file)?;
                item.apply(file)?;
            }
        }
        closures::prune(self, files, introductions);
        Ok(())
    }

    // 草稿撤下的字段先放回原处参加比较，同批的结构化编辑因此仍能找到它。修订不能随字段一起
    // 悄悄消失。
    fn check_withdrawn_edits(&self, pkg: &str, item: &Reshaped, file: &File) -> Check<()> {
        let at = self.modules().iter().position(|module| module.pkg == pkg);
        let at = at.ok_or("修改的字段缺少模块")?;
        let find = |file: &File| file.decls.get(item.decl).and_then(list).cloned();
        let now = find(file).unwrap_or_default();
        for field in find(&self.syntax()[at].1).unwrap_or_default() {
            let kept = |item: &Draft| matches!(item, Draft::Kept(name, _) if *name == field.name);
            if item.items.iter().any(kept) {
                continue;
            }
            let revised = now.iter().find(|other| other.name == field.name);
            if revised.is_none_or(|revised| json!(revised) != json!(field)) {
                let owner = owners(self, at)[item.decl].as_ref().map(key).unwrap_or_default();
                let name = self.member_key(&owner, &field.name);
                return Err(format!("字段 {name} 已在草稿中撤下，不能同时修订"));
            }
        }
        Ok(())
    }

    /// 记下 changed 中各模块现在的字段表。
    pub(super) fn record_fields(&mut self, changed: &BTreeSet<String>, batch: &str) -> Check<()> {
        let mut updated = vec![];
        for pkg in changed {
            let intro = self
                .archive
                .introductions
                .get(pkg)
                .ok_or("修改的字段缺少引入记录")?;
            let (_, file) = self
                .syntax()
                .iter()
                .find(|(_, file)| file.module.join(".") == *pkg)
                .ok_or("修改的字段缺少模块")?;
            let fields = intro.next_fields(&intro.declarations(), file, batch)?;
            updated.push((pkg, fields));
        }
        let archive = Arc::make_mut(&mut self.archive);
        for (pkg, fields) in updated {
            let intro = archive.introductions.get_mut(pkg).unwrap();
            intro.fields = fields;
            intro.renames.clear();
        }
        Ok(())
    }

    /// 字段来源的摘要。改名的新字段用它记住旧字段。
    pub(crate) fn field_source(&self, name: &str) -> Check<Option<String>> {
        let origin = self.definition_origin(name).map(serde_json::to_vec);
        let origin = origin.transpose().map_err(|e| e.to_string())?;
        Ok(origin.map(|bytes| digest(&bytes)))
    }

    /// 旧字段的来源 → 写明由它改名的字段。归档里的来源与首次写下的旧名可能矛盾，用
    /// `renames_from` 再核对旧名。
    pub(crate) fn renamed_fields(&self) -> BTreeMap<String, String> {
        let mut result = BTreeMap::new();
        if self.reshaped() {
            for (name, field) in self.fields() {
                if let Some(Item::Added(added)) = self.field_item(&field) {
                    result.extend(added.renamed.clone().map(|source| (source, name)));
                }
            }
        }
        result
    }

    /// 字段 name 首次写下时是否说明由 prior 改名。后来删去说明不影响。
    pub(crate) fn renames_from(&self, name: &str, prior: &str) -> bool {
        let fields = self.fields();
        let Some(field) = fields.get(name) else {
            return false;
        };
        let Some(Item::Added(added)) = self.field_item(field) else {
            return false;
        };
        let (pkg, owner) = (&field.owner.pkg, &field.owner.name);
        let was = added.field.was.as_ref();
        was.is_some_and(|path| names_field(path, pkg, owner, prior))
    }

    fn reshaped(&self) -> bool {
        self.archive
            .introductions
            .values()
            .any(|intro| !intro.fields.is_empty())
    }

    fn field_item(&self, field: &Field<'_>) -> Option<&Item> {
        let intro = self
            .archive
            .introductions
            .get(&self.modules()[field.package].pkg)?;
        if intro.fields.is_empty() {
            return None;
        }
        let (decl, at) = field.position(&self.syntax()[field.package].1)?;
        let list = intro.fields.iter().find(|list| list.decl == decl)?;
        list.items.get(at)
    }

    /// 成员在引入时的序号，不受后来增删的字段影响，以及它属于哪次追加。后来加入的字段以
    /// 名字为序号，来源是它自己的引入记录，不是所属类型的。
    pub(in crate::release) fn member_identity(
        &self,
        field: &Field<'_>,
    ) -> Check<(Value, Option<String>)> {
        let (decl, at) = self.member_ordinal(field);
        Ok(match self.field_item(field) {
            Some(Item::Added(added)) => (json!((decl, &field.member.name)), Some(added.identity()?)),
            Some(Item::Original(at)) => (json!((decl, at)), self.type_identity(field)?),
            None => (json!((decl, at)), self.type_identity(field)?),
        })
    }

    /// 后来加入的字段及其来源，按编辑地址排列。
    pub(super) fn added_fields(&self) -> Check<BTreeMap<String, String>> {
        let mut result = BTreeMap::new();
        if self.reshaped() {
            for (name, field) in self.fields() {
                if let Some(Item::Added(added)) = self.field_item(&field) {
                    result.insert(name, added.identity()?);
                }
            }
        }
        Ok(result)
    }

    /// 后来加入的字段首次写下时的语法，仍放在它所属的声明里。
    pub(in crate::release) fn introduced_field(&self, field: &Field<'_>) -> Option<File> {
        let Item::Added(added) = self.field_item(field)? else {
            return None;
        };
        let mut file = self.syntax()[field.package].1.clone();
        let (decl, at) = field.position(&file)?;
        list_mut(&mut file.decls[decl])?[at] = added.field.clone();
        file.state_args.extend(added.state_args.iter().cloned());
        Some(file)
    }

    /// 表单声明写下的字段。没有应用时，执行图里看不到这些引用。
    pub(in crate::release) fn form_fields(&self, form: &Id) -> Vec<String> {
        let Some(definition) = self.forms.declarations.get(form) else {
            return vec![];
        };
        let record = key(&definition.record);
        self.syntax()
            .iter()
            .filter(|(_, file)| file.module.join(".") == form.pkg)
            .flat_map(|(_, file)| &file.forms)
            .filter(|written| written.name == form.name)
            .flat_map(|written| &written.fields)
            .map(|(_, field)| self.member_key(&record, field))
            .collect()
    }

    // 引入记录中字段的写法。同一扩展可以给不同模块的同名类型加字段，写全类型所在的模块。
    fn provided_name(&self, field: &Field<'_>) -> String {
        let provider = &self.modules()[field.package].pkg;
        let (owner, name) = (field.owner, &field.member.name);
        format!("{provider}::{}.{}.#member.{name}", owner.pkg, owner.name)
    }

    /// 引入记录中的写法 → 后来加入的字段的批次。引入时就有的字段没有批次。
    pub(super) fn provided_fields(&self) -> BTreeMap<String, Option<String>> {
        let fields = self.fields();
        let fields = fields.values().filter(|field| field.member.fallback_tree.is_none());
        let fields = fields.map(|field| {
            let batch = match self.field_item(field) {
                Some(Item::Added(added)) => Some(added.batch.clone()),
                _ => None,
            };
            (self.provided_name(field), batch)
        });
        fields.collect()
    }

    /// 第 at 个模块引入时写下、现在仍保留的字段引用，按引入记录中的写法。以原文为准，初值折叠
    /// 或补丁关闭都不影响。值为 true 时写明了所属的类型：构造、关联位置、补丁目标和表单。
    /// 其余由接收者的类型决定，别处的修订会改变它，只登记，不要求核对。
    pub(super) fn retained_fields(
        &self,
        at: usize,
        checked: &faux::CheckedUses,
        intro: Option<&Introduction>,
    ) -> BTreeMap<String, bool> {
        let mut result = BTreeMap::new();
        if !self.reshaped() {
            return result;
        }
        let fields = self.fields();
        let (_, file) = &self.syntax()[at];
        let pkg = &self.modules()[at].pkg;
        let mut record = |member: String, explicit: bool| {
            if let Some(field) = fields.get(&member) {
                *result.entry(self.provided_name(field)).or_default() |= explicit;
            }
        };
        let limit = intro.map_or(u32::MAX, |intro| intro.file.nodes);
        written::members(file, at, checked, &mut |id, owner, name, explicit| {
            if id.0 <= limit {
                record(self.member_key(owner, name), explicit);
            }
        });
        for patch in &self.complete(&self.modules()[at]).patches {
            let name = clause(&patch.id.name).0;
            let moved = intro.is_some_and(|intro| intro.selectors.contains_key(name));
            let id = Id::named(pkg.clone(), name.to_owned());
            if !moved && self.addition_of(&id).is_none() {
                let target = self.target_member(&patch.target.decl);
                target.into_iter().for_each(|member| record(member, true));
            }
        }
        for form in self.forms.declarations.keys().filter(|form| form.pkg == *pkg) {
            let written = self.form_fields(form).into_iter();
            written.for_each(|member| record(member, true));
        }
        result
    }

    /// 保留下来的声明撤下一个字段，同批又由别的声明提供同名字段时，原有的引用和旧值都会
    /// 静默改指后者。撤销重交的模块另按依赖检查。
    pub(in crate::release) fn check_field_providers(
        &self,
        result: &Release,
        removed: &BTreeSet<String>,
    ) -> Check<()> {
        // 撤下最后一个新增字段后，字段表可以恢复原样，结果中不再有记录。
        if !self.reshaped() && !result.reshaped() {
            return Ok(());
        }
        let (before, after) = (self.fields(), result.fields());
        for (name, old) in &before {
            let provider = &self.modules()[old.package].pkg;
            let current = self.address_in(result, name);
            if removed.contains(provider) || removed.contains(&old.owner.pkg) {
                continue;
            }
            if let Some(current) = current
                && let Some(new) = after.get(&*current)
                && self.definition_origin(name) != result.definition_origin(&current)
            {
                let next = &result.modules()[new.package].pkg;
                return Err(format!(
                    "字段 {name} 原由 {provider} 声明，同批撤下后改由 {next} 提供，来源不同。\
                     请换一个名字，或分两次修改"
                ));
            }
        }
        Ok(())
    }
}
