//! 合并双方都改过的原文没有共同的节点号。按字节位置找到两侧的每处引用和补丁选中的
//! 位置在合并结果中的去处，确认它们仍是作者写下时看到的含义。
use super::super::uses::{
    Reference, Uses, WrittenSite, name_end, offset, place, place_end, place_start, position,
};
use super::*;

// 一侧原文中的一处名字或成员调用。
pub(super) struct Use {
    range: (usize, usize),
    target: Reference,
    // 同一绑定在合并结果中的写法。
    expected: Reference,
    // 引用和它所在的整条声明都与基础版相同。同一声明里改过别处，就不能认为作者接受
    // 另一侧赋予它的新含义。
    inherited: bool,
}

// 模块名 → 合并结果中引用的末尾 → 引用。名字已被另一侧改掉的没有位置。
pub(super) type Placed = BTreeMap<String, Vec<(Option<usize>, Use)>>;

/// 基础、当前、草稿和合并结果的原文。文件可以改名或互换路径，一律按模块名对应。
/// 以下的 side 为 0 指当前，为 1 指草稿。
pub(super) struct Texts<'a> {
    versions: [&'a [SourceFile]; 3],
    merged: &'a [SourceFile],
    modules: [BTreeMap<String, &'a SourceFile>; 4],
}

// 未命名声明按在文件中的次序取名，次序只在各自的文件里有意义。登记等有名字的内部
// 声明保留原名。
fn unindexed(name: &str) -> String {
    let Some((pkg, local)) = name
        .split_once("::")
        .filter(|(_, local)| local.starts_with('$'))
    else {
        return name.to_owned();
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let parts = local
        .split('.')
        .map(|part| match part.strip_prefix("$entry") {
            Some(index) if digits(index) => "$entry",
            None if digits(part) => "#",
            _ => part,
        });
    format!("{pkg}::{}", parts.collect::<Vec<_>>().join("."))
}

/// 选中的代码，或被调值所在的代码，没有链接，又有标签与自动编的键相同。
pub(super) fn unclear(key: &str) -> String {
    format!(
        "选中的 {key} 无法核对，它用到的代码没有参与链接，其中有标签与自动编号相同，请换用其他标签"
    )
}

impl<'a> Texts<'a> {
    pub(super) fn new(
        base: &Release,
        versions: [&'a [SourceFile]; 3],
        merged: &'a [SourceFile],
    ) -> Result<Self, String> {
        let modules = |files: &'a [SourceFile]| -> Result<BTreeMap<_, _>, String> {
            let inputs = base.inputs(files)?;
            let names = inputs.iter().map(|input| input.raw.0.module.join("."));
            Ok(names.zip(files).collect())
        };
        let [old, left, right] = versions;
        Ok(Self {
            versions,
            merged,
            modules: [
                modules(old)?,
                modules(left)?,
                modules(right)?,
                modules(merged)?,
            ],
        })
    }

    // 一侧的模块与合并结果的对应。模块已不在合并结果中时没有对应。
    fn pieces(&self, side: usize, module: &str) -> Result<Option<Pieces>, String> {
        let [old, left, right, merged] = self
            .modules
            .each_ref()
            .map(|files| Some(files.get(module)?.text.as_str()));
        Ok(match (merged, [left, right][side], old, left, right) {
            (Some(merged), Some(own), ..) if merged == own => Some(Pieces {
                whole: vec![(0..own.len(), 0)],
                ..Pieces::default()
            }),
            (Some(_), _, Some(old), Some(left), Some(right)) => {
                let [left, right] = placements(old, left, right)?;
                Some(if side == 0 { left } else { right })
            }
            _ => None,
        })
    }

    // 基础版的模块与一侧的对应。
    fn kept(&self, side: usize, module: &str) -> Result<Option<Pieces>, String> {
        let [old, own] = [0, side + 1].map(|at| self.modules[at].get(module));
        let (Some(old), Some(own)) = (old, own) else {
            return Ok(None);
        };
        let [kept, _] = placements(&old.text, &old.text, &own.text)?;
        Ok(Some(kept))
    }

    // 本侧原文中与基础版逐字相同的顶层声明。
    fn untouched(&self, side: usize, module: &str) -> Vec<Range<usize>> {
        let [old, own] = [0, side + 1].map(|at| self.modules[at].get(module));
        let (Some(old), Some(own)) = (old, own) else {
            return vec![];
        };
        let before = declarations(&old.text);
        let before = before
            .iter()
            .map(|(name, range)| (name.as_str(), &old.text[range.clone()]))
            .collect::<BTreeSet<_>>();
        declarations(&own.text)
            .into_iter()
            .filter(|(name, range)| before.contains(&(name.as_str(), &own.text[range.clone()])))
            .map(|(_, range)| range)
            .collect()
    }

    // 空白、注释和已追加函数的挪动也会改变行列和节点号。草稿新写的这类选择器须仍指
    // 原来的位置。草稿可能还缺附加编辑，不能派生，这里只看语法和补丁的目标。
    pub(super) fn check_positions(&self, base: &Release) -> Result<(), String> {
        use faux::ast::{DeclKind::Patch, Site};
        let [original, _, draft] = self.versions;
        let inputs = base.inputs(draft)?;
        let by_place =
            |patch: &faux::ast::Patch| matches!(patch.site, Site::Position(_) | Site::Node { .. });
        let written = inputs.iter().filter(|f| !original.contains(&f.source));
        let mut decls = written.flat_map(|f| &f.raw.0.decls);
        if !decls.any(|d| matches!(&d.kind, Patch(patch) if by_place(patch))) {
            return Ok(());
        }
        let raw = inputs.iter().map(|f| (f.path.clone(), f.raw.0.clone()));
        let program = faux::expand_explicit_syntax(raw.collect()).map_err(|e| e.join("\n"))?;
        let resolved = faux::resolve::resolve(&program);
        for (&(at, decl), target) in &resolved.patch_targets {
            let Patch(patch) = &program.files[at].1.decls[decl].kind else {
                continue;
            };
            if original.contains(&inputs[at].source) || !by_place(patch) {
                continue;
            }
            let host = &inputs[resolved.symbols[target.0].file];
            let module = host.raw.0.module.join(".");
            let merged = self.modules[3].get(&module).map(|file| &file.text);
            let Some(text) = merged.filter(|text| **text != host.text) else {
                continue;
            };
            let pieces = self.pieces(1, &module)?.unwrap_or_default();
            // 两份原文中按同样写法选中的区间。行列只有起点，这条路径上的代码没有变，
            // 从同一处开始的表达式也相同。节点号则可能换成从同一处开始的另一层。
            let (before, after) = match &patch.site {
                Site::Position(pos) => {
                    let start = |text: &str| Some((offset(text, pos.line, pos.col)?, None));
                    (start(&host.text), start(text))
                }
                Site::Node { id, .. } => {
                    let merged = faux::parse_with_ranges(text)?.1;
                    let range = |nodes: &BTreeMap<_, Range<usize>>| {
                        nodes.get(id).map(|range| (range.start, Some(range.end)))
                    };
                    (range(&host.raw.1.nodes), range(&merged.nodes))
                }
                _ => continue,
            };
            let Some(before) = before else {
                continue;
            };
            let end = before.1.and_then(|end| place_end(&pieces, end));
            let moved = place_start(&pieces, &host.text, before.0).map(|start| (start, end));
            if moved.is_none() || moved != after {
                return Err(format!(
                    "{} 合并冲突：{}::{} 原来选中 {}:{}，合并后同样的写法不再指这里，请重新确认位置",
                    inputs[at].path,
                    inputs[at].raw.0.module.join("."),
                    patch.name,
                    host.path,
                    position(&host.text, before.0)
                ));
            }
        }
        Ok(())
    }

    // 一侧改过的文件里，每处引用在合并结果中的位置。
    pub(super) fn uses(&self, own: &Uses, side: usize, base: &Uses) -> Result<Placed, String> {
        // 局部变量可以在另一个文件里引入，各模块的对应只求一次。
        let mut memo = [BTreeMap::new(), BTreeMap::new()];
        let mut place = |merged: bool, module: &str, end: usize| -> Result<_, String> {
            let memo = &mut memo[usize::from(merged)];
            if !memo.contains_key(module) {
                let pieces = match merged {
                    true => self.pieces(side, module)?,
                    false => self.kept(side, module)?,
                };
                memo.insert(module.to_owned(), pieces);
            }
            Ok(memo[module].as_ref().and_then(|p| place_end(p, end)))
        };
        let mut result = Placed::new();
        for (module, uses) in own {
            if self.versions[0].contains(self.modules[side + 1][module]) {
                continue;
            }
            let untouched = self.untouched(side, module);
            let mut before = BTreeMap::new();
            for (end, (_, target)) in base.get(module).into_iter().flatten() {
                if let Some(end) = place(false, module, *end)? {
                    before.insert(end, target.placed(|module, end| place(false, module, end))?);
                }
            }
            let mut placed = vec![];
            for (end, (range, target)) in uses {
                let inherited = before.get(end) == Some(target)
                    && untouched
                        .iter()
                        .any(|decl| decl.start <= range.0 && range.1 <= decl.end);
                let used = Use {
                    range: *range,
                    expected: target.placed(|module, end| place(true, module, end))?,
                    inherited,
                    target: target.clone(),
                };
                placed.push((place(true, module, *end)?, used));
            }
            result.insert(module.clone(), placed);
        }
        Ok(result)
    }

    // 一侧新写或改写的补丁没有可沿用的旧目标。另一侧新增的同名声明可能让它的 on
    // 改指别处，前面多出的代码也会使行列、序号选中另一处。类型碰巧相符就能通过
    // 检查，须与作者写下时选中的声明和原文比较。
    pub(super) fn check_targets(
        &self,
        base: &Release,
        edits: &Side<'_>,
        side: usize,
        merged: &Release,
        [own, written]: [&Uses; 2],
    ) -> Result<(), String> {
        let old: BTreeMap<_, _> = base.selectors().collect();
        let now: BTreeMap<_, _> = merged.selectors().collect();
        // 另一侧可能改了函数的名字。操作在换好名的这一侧和合并结果之间比较，原文仍取这一侧的。
        let renamed = edits.release.renamed_as(merged);
        let renamed = renamed.map_err(|why| format!("工程合并冲突：不能对应两侧的改名，{why}"))?;
        let chosen: BTreeMap<_, _> = renamed.selectors().collect();
        for (id, target) in edits.release.selectors() {
            let name = key(id);
            let retained = old.get(id).is_some_and(|before| before.decl == target.decl)
                && base.definition_origin(&name) == edits.release.definition_origin(&name);
            let Some(&found) = now.get(id).filter(|_| !retained) else {
                continue;
            };
            let path = edits
                .files
                .get(id.pkg.as_str())
                .map_or(id.pkg.as_str(), |file| &file.path);
            let before = edits.release.written_target(&target.decl);
            let expected = edits.release.address_in(merged, &before);
            let after = merged.written_target(&found.decl);
            if expected.map(|name| unindexed(&name)) != Some(unindexed(&after)) {
                return Err(format!(
                    "{path} 合并冲突：{name} 的目标会从 {} 变为 {after}，请写明目标",
                    edits
                        .release
                        .address_in(merged, &before)
                        .as_deref()
                        .unwrap_or(&before)
                ));
            }
            let files = [self.versions[side + 1], self.merged];
            let before = edits.release.written_site(files[0], target)?;
            let after = merged.written_site(files[1], found)?;
            let same = match (&before, &after) {
                (WrittenSite::Range(at, range), WrittenSite::Range(to, found)) => {
                    let module = &edits.release.modules()[*at].pkg;
                    let pieces = self.pieces(side, module)?.unwrap_or_default();
                    *module == merged.modules()[*to].pkg
                        && place_start(&pieces, &files[0][*at].text, range.0) == Some(found.0)
                        && place_end(&pieces, range.1) == Some(found.1)
                }
                _ => before == after,
            };
            if !same {
                let describe = |files: &[SourceFile], site: &WrittenSite| match site {
                    WrittenSite::Range(at, range) => format!(
                        "{}:{} 的 {:?}",
                        files[*at].path,
                        position(&files[*at].text, range.0),
                        &files[*at].text[range.0..range.1]
                    ),
                    WrittenSite::Key(key) => key.clone(),
                };
                return Err(format!(
                    "{path} 合并冲突：{name} 原来选中 {}，合并后会选中 {}，请重新确认位置",
                    describe(files[0], &before),
                    describe(files[1], &after)
                ));
            }
            if target.key == "$entry" {
                continue;
            }
            // 另一侧可能改写了宿主并确认过新的绑定，这时选中的原文和标签都没有变。
            let own_target = chosen[id];
            let mut same = renamed.same_written_operation(merged, id, own_target, found);
            if let (WrittenSite::Range(at, range), WrittenSite::Range(to, chosen)) = (before, after)
            {
                let module = &target.decl.pkg;
                let meaning = |uses: &Uses, text: &str, range| {
                    let (_, target) = uses.get(module)?.get(&name_end(text, range))?;
                    Some(target.clone())
                };
                let expected = meaning(own, &files[0][at].text, range)
                    .map(|used| {
                        let used = used.placed(|module, end| {
                            let pieces = self.pieces(side, module)?;
                            Ok::<_, String>(pieces.and_then(|pieces| place_end(&pieces, end)))
                        })?;
                        Ok::<_, String>(used.renamed(edits.release, merged))
                    })
                    .transpose()?;
                // 整条语句由 same_call_source 逐个核对其中的名字，作者也可以改写它。
                same &= edits.release.selects_statement(target)
                    || expected == meaning(written, &files[1][to].text, chosen);
                let ranges = [
                    edits.release.node_ranges(at, &files[0][at])?,
                    merged.node_ranges(to, &files[1][to])?,
                ];
                let pieces = self.pieces(side, module)?.unwrap_or_default();
                same &= renamed
                    .same_call_source(merged, own_target, found, |a, b| {
                        let [a, b] = [(a, &ranges[0]), (b, &ranges[1])]
                            .map(|(node, ranges)| ranges.get(&node).copied());
                        a.is_some_and(|range| place(&pieces, range) == b && b.is_some())
                    });
            }
            if !same {
                let sides = [(edits.release, target), (merged, found)];
                let [before, after] = sides.map(|(release, target)| {
                    let mentions = revision::Mentions::new(release)?;
                    Ok::<_, String>(release.selected_references(target, &mentions))
                });
                let (Some(before), Some(after)) = (before?, after?) else {
                    let reason = unclear(&target.key);
                    return Err(format!("{path} 合并冲突：{name} {reason}"));
                };
                let listed = |names: BTreeSet<String>| Vec::from_iter(names).join("、");
                return Err(format!(
                    "{path} 合并冲突：{name} 选中的 {} 含义已变，原来引用 {}，合并后引用 {}，请重新确认目标",
                    target.key,
                    listed(before),
                    listed(after)
                ));
            }
        }
        Ok(())
    }

    // 作者看到的绑定在合并后须保持。本侧没有改写、另一侧已确认改绑的引用以另一侧为准。
    // 双方各自写下的相同文字若绑定不同，没有一方见过对方的含义，仍须确认。
    pub(super) fn check_uses(
        &self,
        side: usize,
        own: &Placed,
        other: &Placed,
        merged: &Uses,
        replaced: &BTreeSet<String>,
    ) -> Result<(), String> {
        for (module, uses) in own {
            for (at, used) in uses {
                // 名字已由另一侧改写，新的引用在核对另一侧时比较。
                let Some(at) = at else {
                    continue;
                };
                let found = merged
                    .get(module)
                    .and_then(|uses| uses.get(at))
                    .map(|(_, target)| target);
                let withdrawn = found.is_some()
                    && used
                        .target
                        .package()
                        .is_some_and(|pkg| replaced.contains(pkg));
                let confirmed = || {
                    let mut uses = other.get(module).into_iter().flatten();
                    uses.any(|(to, used)| *to == Some(*at) && Some(&used.expected) == found)
                };
                let accepted = found == Some(&used.expected)
                    || used.inherited && (found.is_none() || confirmed());
                if accepted && !withdrawn {
                    continue;
                }
                let text = |at: usize| {
                    move |module: &str| {
                        let file = self.modules[at].get(module)?;
                        Some((file.path.as_str(), file.text.as_str()))
                    }
                };
                let file = self.modules[side + 1][module];
                let found = found.map_or("没有对应的引用".into(), |found| {
                    format!("绑定 {}", found.describe(text(3)))
                });
                return Err(format!(
                    "{}:{} 合并冲突：{:?} 原来绑定 {}，合并后{found}，请确认绑定",
                    file.path,
                    position(&file.text, used.range.0),
                    &file.text[used.range.0..used.range.1],
                    used.target.describe(text(side + 1)),
                ));
            }
        }
        Ok(())
    }
}
