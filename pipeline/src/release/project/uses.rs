//! 合并双方都改过同一个函数体时，节点号和语句序号不再对应。按各自原文的字节
//! 区间找到名字和成员调用，换算到合并结果的同一处，再比较它们绑定的声明。
use super::*;
use ast::NodeId;
use std::{cell::OnceCell, ops::Range};

/// 一侧原文中的各段，以及每段在合并结果中的起点。按原文先后排列。
pub(super) type Parts = Vec<(Range<usize>, usize)>;

/// 一侧原文与合并结果的对应。
#[derive(Default)]
pub(super) struct Pieces {
    /// 两份原文中逐字相同的整条声明。它们可以换了次序，逐段比较时会成为删除和插入。
    pub(super) whole: Parts,
    /// 逐段比较后保留下来的部分。
    pub(super) parts: Parts,
    /// 从后往前比较得到的同一份对应。相同的文字重复出现时与 parts 不同。
    pub(super) reversed: Parts,
}

/// 模块名 → 名字的末尾 → 引用的原文区间和绑定。以名字为准，加括号、换接收者或补上
/// 模块名以后仍是同一处引用。
pub(super) type Uses = BTreeMap<String, BTreeMap<usize, ((usize, usize), Reference)>>;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Reference {
    pub(super) target: Target,
    /// 引用处的类型。接收者换了类型时，后面的成员操作会选中别的声明。
    pub(super) ty: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Declared(String),
    /// 局部变量所在的模块，以及它在引入处的末尾。引入处已被改掉时没有位置。
    Local(String, Option<usize>),
    /// 字段或下标，由类型中的接收者说明。
    Member,
}

impl Reference {
    /// 换算到另一份原文。place 给出某个模块的末尾位置的去处，声明的名字不随原文移动。
    pub(super) fn placed(
        &self,
        place: impl FnOnce(&str, usize) -> Check<Option<usize>>,
    ) -> Check<Self> {
        let target = match &self.target {
            Target::Local(module, Some(end)) => Target::Local(module.clone(), place(module, *end)?),
            other => other.clone(),
        };
        let ty = self.ty.clone();
        Ok(Self { target, ty })
    }

    /// from 中的引用在 to 中改用的名字。另一侧可以给它指向的函数改名。
    pub(super) fn renamed(mut self, from: &Release, to: &Release) -> Self {
        if let Target::Declared(name) = &mut self.target
            && let Ok(id) = batch::target(name)
            && let Some(next) = from.renamed_in(to, &id)
        {
            *name = key(&next);
        }
        self
    }

    pub(super) fn package(&self) -> Option<&str> {
        match &self.target {
            Target::Declared(name) => Some(name.split_once("::")?.0),
            Target::Local(..) | Target::Member => None,
        }
    }

    /// file 给出模块的路径和原文。
    pub(super) fn describe<'a>(
        &self,
        file: impl FnOnce(&str) -> Option<(&'a str, &'a str)>,
    ) -> String {
        let target = match &self.target {
            Target::Declared(name) => revision::described(name),
            Target::Member => "成员".into(),
            Target::Local(module, end) => match (file(module), end) {
                (Some((path, text)), Some(end)) => {
                    let last = text[..*end].char_indices().next_back();
                    let start = last.map_or(0, |(at, _)| at);
                    format!("局部变量（{path}:{}）", position(text, start))
                }
                _ => "局部变量".into(),
            },
        };
        match &self.ty {
            Some(ty) => format!("{target}，类型 {ty}"),
            None => target,
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum WrittenSite {
    /// 文件下标和原文区间。
    Range(usize, (usize, usize)),
    Key(String),
}

// 引用中名字的末尾。结构字面量、类型实参和模式的参数跟在名字后面，其余引用以名字结尾。
pub(super) fn name_end(text: &str, (start, end): (usize, usize)) -> usize {
    let written = &text[start..end];
    let named = written.ends_with(|c: char| c == '_' || c.is_alphanumeric());
    match written.find(['{', '<', '(']) {
        Some(at) if !named => start + written[..at].trim_end().len(),
        _ => end,
    }
}

fn find(parts: &Parts, byte: usize) -> Option<usize> {
    let i = parts.partition_point(|(range, _)| range.end <= byte);
    let (range, to) = parts.get(i).filter(|(range, _)| range.contains(&byte))?;
    Some(to + byte - range.start)
}

fn moved(pieces: &Pieces, byte: usize) -> Option<usize> {
    find(&pieces.whole, byte).or_else(|| find(&pieces.parts, byte))
}

/// 表达式起点的去处。另一侧在旁边写了相同的文字时，从前往后和从后往前比较会落在
/// 不同的地方，不能确定是哪一处。带标签的以标签为准，前面的 `#` 到处都有。
pub(super) fn place_start(pieces: &Pieces, text: &str, start: usize) -> Option<usize> {
    let mark = usize::from(text[start..].starts_with('#'));
    let at = moved(pieces, start + mark)?;
    let last = find(&pieces.whole, start + mark).or_else(|| find(&pieces.reversed, start + mark));
    (last == Some(at)).then(|| at.checked_sub(mark))?
}

/// 末尾前一个字符换算后的末尾。这个字符被改掉时没有对应。
pub(super) fn place_end(pieces: &Pieces, end: usize) -> Option<usize> {
    Some(moved(pieces, end.checked_sub(1)?)? + 1)
}

/// 区间两端分别换算，中间可以有另一侧的修改。
pub(super) fn place(pieces: &Pieces, (start, end): (usize, usize)) -> Option<(usize, usize)> {
    Some((moved(pieces, start)?, place_end(pieces, end)?))
}

/// 从 1 起的行列，列按字符计。
pub(super) fn position(text: &str, byte: usize) -> String {
    let before = &text[..byte];
    let row = before.rsplit('\n').next().unwrap();
    format!(
        "{}:{}",
        before.matches('\n').count() + 1,
        row.chars().count() + 1
    )
}

/// 从 1 起的行列对应的字节。
pub(super) fn offset(text: &str, line: u32, col: u32) -> Option<usize> {
    let mut starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1));
    let start = starts.nth(usize::try_from(line).ok()?.checked_sub(1)?)?;
    let row = text[start..].split('\n').next()?;
    let (at, _) = row
        .char_indices()
        .nth(usize::try_from(col).ok()?.checked_sub(1)?)?;
    Some(start + at)
}

impl Release {
    /// 归档语法的节点 → 给定原文中的区间。
    pub(super) fn node_ranges(
        &self,
        at: usize,
        source: &SourceFile,
    ) -> Check<BTreeMap<NodeId, (usize, usize)>> {
        let raw = self.original(at, source)?;
        let ids = self.written_nodes_in(at, source)?.into_iter();
        let ranges = ids.filter_map(|(node, written)| {
            let range = raw.1.nodes.get(&written)?;
            Some((node, (range.start, range.end)))
        });
        Ok(ranges.collect())
    }

    /// 归档语法的节点 → 给定原文重新解析后的节点。
    pub(super) fn written_nodes_in(
        &self,
        at: usize,
        source: &SourceFile,
    ) -> Check<BTreeMap<NodeId, NodeId>> {
        let error = |why| format!("{}:{why}", source.path);
        let raw = self.original(at, source)?;
        let view = arranged(&raw, &self.added_functions(at)).map_err(error)?;
        correspondence(&self.syntax()[at].1, &view.0).map_err(error)
    }

    /// files 按本版的模块次序给出原文，只取 wanted 选中的文件。末尾的隐式依赖没有
    /// 对应的原文，不参与比较。
    pub(super) fn written_uses(
        &self,
        files: &[SourceFile],
        wanted: impl Fn(&str, &SourceFile) -> bool,
    ) -> Check<Uses> {
        let mut result = Uses::new();
        let targets = self.node_meanings()?;
        // 补丁引用的宿主变量在另一个文件里，用到时才定位。
        let ranges = files.iter().map(|_| OnceCell::new()).collect::<Vec<_>>();
        let range = |at: usize, node: NodeId| -> Check<Option<(usize, usize)>> {
            let (Some(source), Some(cell)) = (files.get(at), ranges.get(at)) else {
                return Ok(None);
            };
            if cell.get().is_none() {
                let _ = cell.set(self.node_ranges(at, source)?);
            }
            Ok(cell.get().unwrap().get(&node).copied())
        };
        for ((at, source), targets) in files.iter().enumerate().zip(targets) {
            let module = &self.modules()[at].pkg;
            if !wanted(module, source) {
                continue;
            }
            let mut uses = BTreeMap::new();
            for (node, meaning) in targets {
                // 省略类型的 self 没有写出引用，留下空区间。
                let Some(written) = range(at, node)?.filter(|(start, end)| start < end) else {
                    continue;
                };
                // 下标没有名字，以右括号为末尾。
                let end = match meaning.bound {
                    revision::Bound::Member => written.1,
                    _ => name_end(&source.text, written),
                };
                let target = match meaning.bound {
                    revision::Bound::Member => Target::Member,
                    revision::Bound::Declared(name) => Target::Declared(name),
                    revision::Bound::Local(host, binder) => {
                        let end = range(host, binder)?.map(|(_, end)| end);
                        Target::Local(self.modules()[host].pkg.clone(), end)
                    }
                };
                let ty = meaning.ty;
                let target = Reference { target, ty };
                uses.insert(end, (written, target));
            }
            result.insert(module.clone(), uses);
        }
        Ok(result)
    }

    /// 图中节点对应的语法节点。带标签的节点以标签为键，到写下它的声明里查找。owner 是
    /// 匿名函数时，节点也可以属于外层函数。
    pub(in crate::release) fn syntax_node(&self, owner: &Id, node: &Node) -> Check<Option<NodeId>> {
        if !node.named {
            return Ok(mapping::numbered(&node.key));
        }
        let mut owner = owner;
        while !self.nodes(owner).iter().any(|n| std::ptr::eq(*n, node)) {
            let Some(outer) = owner.derivation() else {
                return Ok(None);
            };
            // 静态关闭的补丁只留在完整的定义里。
            let module = self.definitions_by_module().find(|m| m.pkg == owner.pkg);
            let holder = module.and_then(|module| faux::lineage::enclosing(module, owner));
            owner = holder.unwrap_or(&outer.owner);
        }
        let Some((at, owner)) = self.written_in(owner)? else {
            return Ok(None);
        };
        Ok(mapping::label_node(self, at, &owner, &node.key))
    }

    /// 写下匿名函数的模块和语法节点。
    pub(in crate::release) fn written_function(&self, target: &Id) -> Check<Option<(usize, NodeId)>> {
        let Some(parent) = target.derivation() else {
            return Ok(None);
        };
        let mut root = &*parent.owner;
        while let Some(outer) = root.derivation() {
            root = &outer.owner;
        }
        let Some((at, owner)) = self.written_in(root)? else {
            return Ok(None);
        };
        let node = mapping::numbered(&parent.node);
        let node = node.or_else(|| mapping::label_node(self, at, &owner, &parent.node));
        Ok(node.map(|node| (at, node)))
    }

    // 写出这条声明的模块和成员。
    pub(in crate::release) fn written_in(&self, owner: &Id) -> Check<Option<(usize, Id)>> {
        // 扩展字段的表达式写在贡献它的模块里，与类型所在的模块不同。
        let Some(at) = self.modules().iter().position(|m| m.pkg == owner.pkg) else {
            return Ok(None);
        };
        // 字段默认值在图中是内部常量，标签写在它所属的成员里。
        let owner = match self.target_member(owner) {
            Some(member) if owner.derivation().is_none() => batch::target(&member)?,
            _ => owner.clone(),
        };
        Ok(Some((at, owner)))
    }

    /// outer 是不是发射器给 call 补出的外层。作者的块和内建操作里也可以只有一个调用，标签还会给
    /// 补出的块改名，因此要看原文。
    pub(in crate::release) fn wraps_call(&self, owner: &Id, outer: &Node, call: &Node) -> bool {
        let owner = self.written_in(owner).ok().flatten();
        owner.is_some_and(|(at, owner)| mapping::same_call(self, at, &owner, [outer, call]))
    }

    /// 补丁在目标声明内部选中的位置，包括按标签选中的。展开登记产生的节点没有对应的
    /// 原文，编号又随文件长度变化，只记为同一种。
    pub(super) fn written_site(&self, files: &[SourceFile], target: &Anchor) -> Check<WrittenSite> {
        if target.key == "$entry" {
            return Ok(WrittenSite::Key(target.key.clone()));
        }
        // 扩展字段的表达式写在贡献它的模块里，与类型所在的模块不同。
        let at = self.modules().iter().position(|m| m.pkg == target.decl.pkg);
        let nodes = self.nodes(&target.decl);
        let node = match nodes.iter().find(|node| node.key == target.key) {
            Some(node) => self.syntax_node(&target.decl, node)?,
            None => mapping::numbered(&target.key),
        };
        if let Some(at) = at
            && let Some(source) = files.get(at)
            && let Some(node) = node
            && let Some(range) = self.node_ranges(at, source)?.get(&node)
        {
            return Ok(WrittenSite::Range(at, *range));
        }
        Ok(WrittenSite::Key("$generated".into()))
    }
}
