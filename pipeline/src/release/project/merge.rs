//! 三方比较只生成候选文件。声明、使用位置和版本仍由工程派生流程核对。
mod labels;
mod record_fields;
mod structure;
mod texts;
use super::uses::{Parts, Pieces};
use crate::link::key;
use crate::release::{Release, batch, fields, revision};
use faux::SourceFile;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
pub(super) use structure::aligned;
use texts::Texts;

// 文件移动不改变模块名，重新引入可以保留原文。路径、模块名和引入身份
// 需要分别比较，不能拿其中一个推断另外两个。
struct Side<'a> {
    release: &'a Release,
    paths: BTreeMap<&'a str, &'a str>,
    files: BTreeMap<&'a str, &'a SourceFile>,
    origins: BTreeMap<&'a str, String>,
}

impl<'a> Side<'a> {
    fn new(release: &'a Release, files: &'a [SourceFile]) -> Result<Self, String> {
        // derive 按清单排列模块，新补齐的隐式依赖在清单末尾，只有来源、没有草稿文件。
        let names = || release.modules().iter().map(|m| m.pkg.as_str());
        Ok(Self {
            release,
            paths: files.iter().map(|f| f.path.as_str()).zip(names()).collect(),
            files: names().zip(files).collect(),
            origins: names().zip(release.source_identities()?).collect(),
        })
    }
}

// 基础版按一侧已有的改名换好名字。与那一侧逐条比较时，只改名不算改写。
fn renamed_as<'a>(base: &Side<'a>, side: &Side<'_>) -> Result<Cow<'a, Release>, String> {
    let renamed = base.release.renamed_as(side.release);
    renamed.map_err(|why| format!("工程合并冲突：不能对应两侧的改名，{why}"))
}

/// 先按文件比较，再按两边各自在基础上产生的定义检查。发布先后不能决定
/// 一处修改落到哪条声明。只有两侧核对完后才允许按当前版本重新派生。
pub(super) fn merge_project(
    base: &Release,
    current: &Release,
    draft: &[SourceFile],
) -> Result<Vec<SourceFile>, String> {
    let original = base.project_files()?;
    let latest = current.project_files()?;
    let candidate = merge(&original, &latest, draft)?;
    if base.project_revision() == current.project_revision() {
        return Ok(candidate);
    }

    let before = Side::new(base, &original)?;
    let now = Side::new(current, &latest)?;
    let revision = base.snapshot()?.revision.as_str();
    // 两个分支经常共享未改模块。只有文件逐字相同时，才可跳过文本祖先
    // 检查，继续用下面的声明来源和选择器检查确认编辑可移植。
    let identical_source = original == latest
        && before
            .origins
            .iter()
            .any(|(name, id)| now.origins.get(name) == Some(id));
    if !identical_source
        && current.project_parent() != Some((base.version(), revision))
        && !current
            .snapshot()?
            .ancestors
            .iter()
            .any(|id| id == revision)
    {
        return Err("工程合并冲突：没有可核对的共同来源，请从双方的共同基础修订签出草稿".into());
    }
    if draft == original || draft == latest {
        return Ok(candidate);
    }
    // 当前仅改动了草稿没有编辑的文件原文，声明和位置归属均未变。
    // 这时允许草稿留待调用者连同按当前工程确认的重绑一起检查。
    if base.version() == current.version() && before.paths == now.paths {
        let inputs: BTreeMap<_, _> = draft.iter().map(|f| (f.path.as_str(), f)).collect();
        if before.files.iter().all(|(name, file)| {
            now.files.get(name) == Some(file) || inputs.get(file.path.as_str()) == Some(file)
        }) {
            Texts::new(base, [&original, &latest, draft], &candidate)?.check_positions(base)?;
            return Ok(candidate);
        }
    }

    // 在原基础上识别草稿引入的模块和引用。若先用合并后的正文检查，
    // 同签名的邻居可能已接收了别人的修改，类型检查仍会通过。
    let checked = derive(base, &original, draft, revision)
        .map_err(|e| format!("工程合并冲突：请先核对草稿在签出版本的引用：{e}"))?;
    let incoming = Side::new(&checked, draft)?;
    check_side(&before, &now, &incoming)?;
    check_side(&before, &incoming, &now)?;

    check_contents([&before, &now, &incoming], &candidate)?;

    // 草稿新增的引用不在当前版的绑定表里。即使旧提供者仍在，通配引入的
    // 另一个模块也可能在合并后优先命中。沿用结构化批量编辑的位置配对。
    let providers_changed = |side: &Side<'_>| {
        before.origins != side.origins
            || base
                .syntax()
                .iter()
                .zip(side.release.syntax())
                .any(|(a, b)| {
                    let mut decls = a.1.decls.iter().zip(&b.1.decls);
                    // 公开或收回一个名字，也会改变通配引入的提供者。
                    !revision::same_declarations(&a.1, &b.1)
                        || decls.any(|(a, b)| a.private != b.private)
                        || !revision::same_fields(&a.1, &b.1)
                })
    };
    // 双方都改过的文件即使没有增减声明，一侧新写的调用也可能因另一侧改了接收者的
    // 类型而选中别的方法。只有这种文件时，派生失败留给调用者连同附加编辑一起检查。
    let changed = providers_changed(&now) || providers_changed(&incoming);
    let mixed = candidate
        .iter()
        .any(|file| !latest.contains(file) && !draft.contains(file));
    // 两侧在同一位置写下相同的文字时，合并结果可以恰好等于其中一侧，另一侧的改动却落了空。
    record_fields::check_merged([&original, &latest, draft, &candidate])?;
    if changed || mixed {
        let merged = derive(current, &latest, &candidate, &current.snapshot()?.revision);
        let merged = match merged {
            Ok(merged) => merged,
            Err(error) if changed => return Err(format!("工程合并冲突：{error}")),
            Err(_) => return Ok(candidate),
        };
        let texts = Texts::new(base, [&original, &latest, draft], &candidate)?;
        // 除了改过的文件，还要知道补丁选中的宿主原文。
        let hosts: BTreeSet<_> = [&now, &incoming]
            .iter()
            .flat_map(|side| side.release.selectors())
            .filter(|(_, target)| target.key != "$entry")
            .map(|(_, target)| target.decl.pkg.as_str())
            .collect();
        let wanted =
            |module: &str, file: &SourceFile| hosts.contains(module) || !original.contains(file);
        let written = merged.written_uses(&candidate, wanted)?;
        let own = [
            now.release.written_uses(&latest, wanted)?,
            incoming.release.written_uses(draft, wanted)?,
        ];
        let initial = base.written_uses(&original, |_, file| {
            !latest.contains(file) || !draft.contains(file)
        })?;
        let placed = [
            texts.uses(&own[0], 0, &initial)?,
            texts.uses(&own[1], 1, &initial)?,
        ];
        for (i, (other, edits)) in [(&incoming, &now), (&now, &incoming)]
            .into_iter()
            .enumerate()
        {
            // 只移动代码或改写函数体，也能让行列和序号选中别处。
            texts.check_targets(base, edits, i, &merged, [&own[i], &written])?;
            let replaced = before
                .origins
                .iter()
                .filter(|(pkg, origin)| {
                    // 双方作了同样的改动时，两侧看到的是同一份新模块。
                    let current = other.origins.get(*pkg);
                    current != Some(*origin) && current != edits.origins.get(*pkg)
                })
                .map(|(&pkg, _)| pkg.to_owned())
                .collect();
            edits
                .release
                .check_lexical_bindings(
                    &merged,
                    &replaced,
                    revision::Pairing::Merged(base),
                    &|_, _| None,
                )
                .map_err(|e| format!("工程合并冲突：{e}"))?;
            texts.check_uses(i, &placed[i], &placed[1 - i], &written, &replaced)?;
        }
    }
    Ok(candidate)
}

// 双方都改过的文件按记号合并，文字重复时可以对错位置。先按语法树核对，结构上对应不上的部分再看改动
// 是否仍写在原来的那一项里。
fn check_contents(sides: [&Side<'_>; 3], candidate: &[SourceFile]) -> Result<(), String> {
    let [base, now, edits] = sides;
    let mut checked = None;
    // 两侧改过名的函数：现在的地址 → 基础版的地址。
    let renamed = [now, edits].map(|side| {
        let renames = base.release.renames(side.release).into_iter();
        renames.map(|(old, new)| (key(&new), key(&old))).collect::<BTreeMap<_, _>>()
    });
    for (name, original) in &base.files {
        // 合并按路径配对，模块换过路径时已在前面核对。
        let (Some(left), Some(right)) = (now.files.get(name), edits.files.get(name)) else {
            continue;
        };
        let merged = candidate.iter().find(|file| file.path == right.path);
        let Some(merged) = merged.filter(|_| left.text != right.text) else {
            continue;
        };
        if [left, right].iter().any(|file| file.text == original.text) {
            continue;
        }
        let conflict = |why: String| format!("{} 合并冲突：{why}", right.path);
        // 双方的原文都能解析，合出的文字却不能，说明改动对错了位置。
        faux::parse_with_ranges(&merged.text)
            .map_err(|error| conflict(format!("按位置合并后不能解析：{error}")))?;
        if checked.is_none() {
            let [a, b, c] = sides.map(|side| side.release.checked_targets());
            checked = Some([a?.1, b?.1, c?.1]);
        }
        let files = [*original, *left, *right];
        let uses = checked.as_ref().unwrap();
        let known = |side: usize| {
            let release = sides[side].release;
            let mut modules = release.modules().iter();
            let at = modules.position(|module| module.pkg == *name).unwrap();
            let mut known = labels::Known::new(release, at, files[side], &uses[side])?;
            // 改名前后是同一个被调者。
            if let Some(renamed) = side.checked_sub(1).map(|side| &renamed[side]) {
                for call in known.calls.values_mut() {
                    if let Some(old) = renamed.get(&call.callee) {
                        call.callee.clone_from(old);
                    }
                }
            }
            Ok::<_, String>(known)
        };
        // 顶层声明也按基础版的名字对应。
        let labels = renamed.each_ref().map(|renamed| {
            let local = |name: &String| Some(format!("fn {}", name.split_once("::")?.1));
            let own = renamed.iter().filter(|(new, _)| {
                new.split_once("::").is_some_and(|(pkg, _)| pkg == *name)
            });
            let own = own.filter_map(|(new, old)| Some((local(new)?, local(old)?)));
            own.collect::<BTreeMap<_, _>>()
        });
        let known_sides = [known(0)?, known(1)?, known(2)?];
        let unclear = match structure::check(files, known_sides, merged, &labels)? {
            Ok(unclear) => unclear,
            Err(wrong) if wrong.withdrawn => {
                return Err(conflict(format!(
                    "{} 已被一侧删除，合并后的原文仍写着它，请确认去留",
                    wrong.path
                )));
            }
            Err(wrong) if wrong.repeated => {
                return Err(conflict(format!(
                    "{} 处的{}有几份相同的语句，看不出双方的改动各在哪一份上，请确认各项的次序和取值",
                    super::uses::position(&original.text, wrong.at),
                    wrong.path
                )));
            }
            Err(wrong) => {
                return Err(conflict(format!(
                    "按位置合并后，{} 处的{}与双方写下的不同，请确认各项的次序和取值",
                    super::uses::position(&original.text, wrong.at),
                    wrong.path
                )));
            }
        };
        if unclear.is_empty() {
            continue;
        }
        let [old, a, b] = files.map(|file| Text::new(&file.text));
        let (old, a, b) = (old?, a?, b?);
        let changes = [differences(&old, &a), differences(&old, &b)];
        let items = [0, 1, 2].map(|side| labels::Items::new(files[side], known(side)?));
        let [old, a, b] = items;
        let items = [old?, a?, b?];
        for (side, (own, other)) in [("当前", (0, 1)), ("草稿", (1, 0))] {
            let texts = [&items[0], &items[own + 1], &items[other + 1]];
            if let Some(moved) = labels::misplaced(texts, &changes[own], &changes[other], &unclear) {
                return Err(conflict(format!(
                    "{side}改动了 {} 处的{}，另一侧在同一位置写的是{}，请确认各项的次序和取值",
                    super::uses::position(&original.text, moved.at),
                    moved.before,
                    moved.after
                )));
            }
        }
    }
    Ok(())
}

// 与合并时相同的逐段比较。
fn differences<'a>(base: &Text<'_>, other: &Text<'a>) -> Vec<Edit<'a>> {
    edits(base, other, false)
}

fn derive(
    base: &Release,
    old: &[SourceFile],
    files: &[SourceFile],
    revision: &str,
) -> Result<Release, String> {
    let extra = serde_json::json!([]);
    super::delta::derive(base, old, files, &BTreeMap::new(), &extra, revision)
}

// 核对 edits 中发生的修改能否应用到 other。两个方向都要检查，特别是
// 一方移动或重新引入，另一方修改、撤下或调整顺序的情形。
fn check_side(base: &Side<'_>, other: &Side<'_>, edits: &Side<'_>) -> Result<(), String> {
    let different_origin = |name: &str| {
        let target = other.origins.get(name);
        target != base.origins.get(name) && target != edits.origins.get(name)
    };
    let reordered: BTreeSet<_> = base
        .release
        .modules()
        .iter()
        .filter(|m| edits.files.contains_key(m.pkg.as_str()))
        .zip(
            edits
                .release
                .modules()
                .iter()
                .filter(|m| base.files.contains_key(m.pkg.as_str())),
        )
        .filter(|(a, b)| a.pkg != b.pkg)
        .map(|(m, _)| m.pkg.as_str())
        .collect();
    for (&name, &original) in &base.files {
        let path = original.path.as_str();
        let edited = edits.files.get(name).copied();
        if edited == Some(original) && !reordered.contains(name) {
            continue;
        }
        if let Some(&owner) = other.paths.get(path)
            && owner != name
            && edits.paths.get(path) != Some(&owner)
        {
            return Err(format!(
                "{path} 合并冲突：文件原属模块 {name}，另一侧属于 {owner}，请确认修改位置"
            ));
        }
        if let Some(moved) = other.files.get(name)
            && moved.path != path
            && edited.is_none_or(|f| f.path != moved.path)
        {
            return Err(format!(
                "{path} 合并冲突：文件已移动到 {}，请确认删除或移动",
                moved.path
            ));
        }
        if different_origin(name)
            && let Some(source) = other.origins.get(name)
        {
            return Err(format!(
                "{path} 合并冲突：模块 {name} 已重新引入，基础来源 {}，另一侧来源 {source}，请重新确认修改",
                base.origins[name]
            ));
        }
    }

    check_patches(base, other, edits, &reordered)?;
    check_functions(base, other, edits)?;
    record_fields::check(base, other, edits)?;
    if base.origins == other.origins {
        return Ok(());
    }
    for module in edits.release.modules() {
        let name = module.pkg.as_str();
        let Some(&file) = edits.files.get(name) else {
            continue;
        };
        if base.files.get(name) == Some(&file) {
            continue;
        }
        let path = &file.path;
        if !base.origins.contains_key(name) && different_origin(name) {
            return Err(format!(
                "{path} 合并冲突：新增的同名模块 {name} 在两份工程中来源不同"
            ));
        }
        for target in revision::dependencies(edits.release, module) {
            if different_origin(&target) {
                return Err(format!(
                    "{path} 合并冲突：{name} 引用的模块 {target} 已撤下或来源已变，请确认绑定"
                ));
            }
        }
    }
    Ok(())
}

// name 是 from 中的地址。各版按同一条声明查找，同名方法不会被当成原来的字段。
fn replaced(
    from: &Release,
    name: &str,
    base: &Side<'_>,
    other: &Side<'_>,
    edits: &Side<'_>,
) -> bool {
    let [target, before, after] = [other, base, edits].map(|side| {
        let name = from.address_in(side.release, name)?;
        side.release.definition_origin(&name)
    });
    target != before && target != after
}

// name 是 from 中的地址，它在 other 中的来源与草稿看到的不同。
fn difference(from: &Release, name: &str, other: &Side<'_>) -> &'static str {
    let there = from.address_in(other.release, name);
    match there.and_then(|name| other.release.definition_origin(&name).map(drop)) {
        Some(()) => "在两侧来源不同",
        None => "已在另一侧撤下",
    }
}

// 给已有模块追加的子句有各自的引入身份。定义来源还记住了经由其他
// 子句绑定到追加目标的情况。只检查改动的声明和引用，允许同文件的独立编辑。
fn check_patches(
    base: &Side<'_>,
    other: &Side<'_>,
    edits: &Side<'_>,
    reordered: &BTreeSet<&str>,
) -> Result<(), String> {
    let changed = |name: &str| replaced(edits.release, name, base, other, edits);
    let before = renamed_as(base, edits)?;
    let mut original: BTreeMap<_, _> = before.patches().map(|p| (&p.id, p)).collect();
    let orders: BTreeMap<_, _> = base
        .release
        .definitions_by_module()
        .flat_map(|m| &m.patch_groups)
        .filter(|group| !group.order.is_empty())
        .map(|group| (&group.id, &group.order))
        .collect();
    let targets: BTreeMap<_, _> = other.release.selectors().collect();
    let members = fields::member_names(&edits.release.fields());
    let mut mentions = None;
    // 宿主在另一侧改名后仍是同一个声明。
    let same = |from: &Release, target: &faux::core::Anchor, id: &faux::core::Id| {
        let renamed = from.renamed_in(other.release, &target.decl);
        targets.get(id).is_some_and(|now| {
            now.key == target.key && now.decl == *renamed.as_ref().unwrap_or(&target.decl)
        })
    };
    for module in edits.release.definitions_by_module() {
        let mut touched = BTreeSet::new();
        let reordered = reordered.contains(module.pkg.as_str());
        for patch in &module.patches {
            let old = original.remove(&patch.id);
            let name = key(&patch.id);
            if !reordered
                && old == Some(patch)
                && base.release.definition_origin(&name) == edits.release.definition_origin(&name)
            {
                continue;
            }
            touched.insert(revision::clause(&patch.id.name).0);
            let Some(file) = edits.files.get(module.pkg.as_str()) else {
                continue;
            };
            if changed(&name) {
                return Err(format!(
                    "{} 合并冲突：子句 {name} 的来源已变，请确认修改",
                    file.path
                ));
            }
            // 选中的操作引用的方法可以由两侧各自追加，名字和原文相同也不是同一个。
            if mentions.is_none() {
                mentions = Some(revision::Mentions::new(edits.release)?);
            }
            let mentions = mentions.as_ref().unwrap();
            let selected = edits.release.selected_references(&patch.target, mentions);
            // 不知道引用了什么时，任何一条声明在两侧来源不同都可能影响它。
            let unknown = || edits.release.origins.keys().any(|name| changed(name));
            if selected.is_none() && unknown() {
                return Err(format!(
                    "{} 合并冲突：{name} {}",
                    file.path,
                    texts::unclear(&patch.target.key)
                ));
            }
            let mut selected = selected.into_iter().flatten();
            if let Some(callee) = selected.find(|name| changed(name)) {
                return Err(format!(
                    "{} 合并冲突：{name} 选中的操作引用 {callee}，它在两侧来源不同，请确认绑定",
                    file.path
                ));
            }
            // 默认值只在被选中时单独发射，回退没有声明来源，都以所属成员的来源为准。
            let target = key(&patch.target.decl);
            let target = members.get(&target).cloned().unwrap_or(target);
            if changed(&target)
                || old.is_some_and(|p| {
                    !same(&before, &p.target, &p.id)
                        && !same(edits.release, &patch.target, &patch.id)
                })
            {
                return Err(format!(
                    "{} 合并冲突：{name} 的目标 {target} 已变，请确认绑定",
                    file.path
                ));
            }
        }
        for group in &module.patch_groups {
            if group.order.is_empty()
                || (!touched.contains(group.id.name.as_str())
                    && orders.get(&group.id).copied() == Some(&group.order))
            {
                continue;
            }
            for edge in &group.order {
                let target = key(&edge.target);
                if changed(&target)
                    && let Some(file) = edits.files.get(module.pkg.as_str())
                {
                    return Err(format!(
                        "{} 合并冲突：{} 的排序目标 {target} 来源已变，请确认绑定",
                        file.path,
                        key(&group.id)
                    ));
                }
            }
        }
    }
    for id in original.keys() {
        let name = key(id);
        if changed(&name)
            && let Some(file) = base.files.get(id.pkg.as_str())
        {
            return Err(format!(
                "{} 合并冲突：子句 {name} 的来源已变，请确认删除",
                file.path
            ));
        }
    }
    Ok(())
}

// 可以单独增删的声明。整个模块重新引入时由模块的来源核对，只列后来追加的。类型不能单独
// 删除，原有的类型与模块同源。
fn separate<'a>(
    base: &Side<'_>,
    other: &Side<'_>,
    side: &Side<'a>,
) -> impl Iterator<Item = (&'a Release, String)> {
    let release = side.release;
    let modules = release.modules().iter().enumerate();
    let modules = modules.map(|(at, module)| {
        let pkg = module.pkg.as_str();
        let added = release.added_functions(at).functions.into_iter();
        let mut names = added.map(|(_, name)| name).collect::<BTreeSet<_>>();
        if base.origins.get(pkg) == other.origins.get(pkg) {
            let decls = release.syntax()[at].1.decls.iter();
            names.extend(decls.filter_map(revision::plain_function));
        }
        (pkg, names)
    });
    let modules = modules.collect::<Vec<_>>().into_iter();
    modules.flat_map(move |(pkg, names)| {
        let names = names.into_iter();
        names.map(move |name| (release, format!("{pkg}::{name}")))
    })
}

// 函数、方法和类型可以单独增删，各有引入身份，不能由所在模块的来源代替。两侧分别写下同名
// 声明，或一侧删掉又重写时，文本可以恰好相同。对它的修改和新引用只能属于草稿原来看到
// 的那一个。
fn check_functions(base: &Side<'_>, other: &Side<'_>, edits: &Side<'_>) -> Result<(), String> {
    // 两侧各自的改名先换进基础版。下面的名字都取草稿中的。
    let (before, now) = (renamed_as(base, other)?, renamed_as(base, edits)?);
    if let Some(id) = base
        .release
        .signature_conflict([&before, &now], [other.release, edits.release])
    {
        let file = edits.files.get(id.pkg.as_str());
        return Err(format!(
            "{} 合并冲突：两侧都改了 {} 的签名，请确认合并后的签名",
            file.map_or(id.pkg.as_str(), |file| file.path.as_str()),
            key(&id)
        ));
    }
    let added = [base, edits].into_iter().flat_map(|side| separate(base, other, side));
    let signed = [base, other, edits].into_iter().flat_map(|side| {
        let functions = side.release.resigned_functions();
        functions.map(move |name| (side.release, name))
    });
    let replaced: BTreeSet<_> = added
        .chain(signed)
        .filter(|(from, name)| replaced(from, name, base, other, edits))
        .map(|(_, name)| name)
        .collect();
    // 字段可以单独增删，扩展的变体随贡献它的模块换来源，所属类型的来源都不变。
    let members = edits.release.fields().into_keys();
    let members = members.filter(|name| self::replaced(edits.release, name, base, other, edits));
    let members = members.collect::<BTreeSet<_>>();
    if replaced.is_empty() && members.is_empty() {
        return Ok(());
    }
    // 匿名函数单独成为定义，仍归写下它的函数。类型的默认值和回退归这个类型。
    let root = |name: &str| match batch::target(name) {
        Ok(mut id) => {
            while let Some(parent) = id.derivation() {
                id = (*parent.owner).clone();
            }
            key(&revision::written_owner(&id))
        }
        Err(_) => name.to_owned(),
    };
    let path = |name: &str| {
        // 扩展成员写在贡献它的模块里，与类型所在的模块不同。
        let fields = edits.release.fields();
        let pkg = match fields.get(name) {
            Some(field) => edits.release.modules()[field.package].pkg.as_str(),
            None => name.split_once("::").map_or(name, |(pkg, _)| pkg),
        };
        let file = edits.files.get(pkg).or_else(|| base.files.get(pkg));
        file.map_or(pkg, |file| file.path.as_str()).to_owned()
    };
    for (old, new) in base.release.renames(edits.release) {
        if replaced.contains(&key(&old)) || replaced.contains(&key(&new)) {
            return Err(format!(
                "{} 合并冲突：{} 改名为 {}，它{}，请确认改名",
                path(&key(&new)),
                key(&old),
                key(&new),
                difference(base.release, &key(&old), other)
            ));
        }
    }
    let changed = now.rewritten(edits.release)?;
    if let Some(name) = changed.iter().find(|name| replaced.contains(&root(name))) {
        return Err(format!(
            "{} 合并冲突：声明 {} 在两侧来源不同，请确认修改",
            path(name),
            root(name)
        ));
    }
    // 运行图和签名看不到的引用，例如关联位置的类型实参，以草稿新写和改写的原文为准。
    let mentions = revision::Mentions::new(edits.release)?;
    for (at, user, names) in mentions.rewritten(&now) {
        let mut names = names.iter();
        if let Some(target) = names.find(|name| replaced.contains(*name) || members.contains(*name))
        {
            return Err(format!(
                "{} 合并冲突：{user} 引用的 {target} {}，请确认绑定",
                path(&format!("{}::*", edits.release.modules()[at].pkg)),
                difference(edits.release, target, other)
            ));
        }
    }
    // 没有成员的扩展不产生修订，按扩展的数目找出草稿新写的。
    let extends = |release: &Release, pkg: &str, target: &str| {
        let mut modules = release.definitions_by_module();
        let module = modules.find(|module| module.pkg == pkg);
        let extensions = module.into_iter().flat_map(|module| &module.extensions);
        extensions.filter(|item| key(&item.target) == target).count()
    };
    for module in edits.release.definitions_by_module() {
        for target in module.extensions.iter().map(|item| key(&item.target)) {
            let count = |release| extends(release, &module.pkg, &target);
            if replaced.contains(&target) && count(edits.release) > count(base.release) {
                return Err(format!(
                    "{} 合并冲突：扩展的 {target} 在两侧来源不同，请确认绑定",
                    path(&format!("{}::*", module.pkg))
                ));
            }
        }
    }
    let (users, _) = edits.release.dependencies();
    let written = edits.release.signature_users();
    let changed = now.rewritten_uses(edits.release)?;
    let params = edits.release.rewritten_params(&now);
    // 另一侧删掉的函数没有同名声明可以混淆。留下的引用在合并后不能编译，或在核对
    // 引用时报告。
    let present = |name: &&String| other.release.definition_origin(name).is_some();
    for target in replaced.iter().filter(present) {
        let mut users = [&users, &written]
            .into_iter()
            .filter_map(|users| users.get(target))
            .flatten();
        if let Some(user) = users.find(|user| {
            // 改登记的子句不涉及它自己的回调。
            (changed.contains(*user) || params.contains(*user))
                && !edits.release.registers(user, target)
        }) {
            return Err(format!(
                "{} 合并冲突：{} 引用的 {target} 在两侧来源不同，请确认绑定",
                path(user),
                root(user)
            ));
        }
    }
    Ok(())
}

fn merge(
    base: &[SourceFile],
    current: &[SourceFile],
    draft: &[SourceFile],
) -> Result<Vec<SourceFile>, String> {
    let mut paths = BTreeMap::new();
    for (i, files) in [base, current, draft].into_iter().enumerate() {
        let mut extensions = false;
        for file in files {
            if extensions && !file.is_mod {
                return Err(format!(
                    "工程文件顺序冲突，本体 {} 出现在扩展之后",
                    file.path
                ));
            }
            extensions |= file.is_mod;
            let path = file.path.as_str();
            let copies = paths.entry(path).or_insert([None; 3]);
            if copies[i].replace(file).is_some() {
                return Err(format!("工程合并时路径重复：{path}"));
            }
        }
    }
    let mut merged = BTreeMap::new();
    for (path, [old, left, right]) in paths {
        let file = if left == right || old == right {
            left.cloned()
        } else if old == left {
            right.cloned()
        } else if let (Some(original), Some(a), Some(b)) = (old, left, right) {
            let text = merge_text(&original.text, &a.text, &b.text)
                .map_err(|err| format!("{path} 合并冲突：{err}"))?;
            Some(SourceFile {
                path: path.to_owned(),
                text,
                is_mod: if a.is_mod == original.is_mod {
                    b.is_mod
                } else {
                    a.is_mod
                },
            })
        } else {
            let describe = |f: Option<&SourceFile>| match f {
                Some(f) => format!("{} {:?}", if f.is_mod { "扩展" } else { "本体" }, f.text),
                None => "缺失".into(),
            };
            return Err(format!(
                "{path} 增删冲突，基础字节 0..{}，基础 {}，当前 {}，草稿 {}",
                old.map_or(0, |f| f.text.len()),
                describe(old),
                describe(left),
                describe(right)
            ));
        };
        if let Some(file) = file {
            merged.insert(path, file);
        }
    }

    let mut result = Vec::with_capacity(merged.len());
    for role in [false, true] {
        let [old, left, right] = [base, current, draft].map(|files| {
            files
                .iter()
                .filter(|f| {
                    f.is_mod == role
                        && merged
                            .get(f.path.as_str())
                            .is_some_and(|item| item.is_mod == role)
                })
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>()
        });
        let paths = order(&old, &left, &right).ok_or_else(|| {
            format!("工程文件顺序冲突，基础 {old:?}，当前 {left:?}，草稿 {right:?}")
        })?;
        for path in paths {
            result.push(merged.remove(path).unwrap());
        }
    }
    Ok(result)
}

// 只允许有唯一前后关系的插入。若双方在同一间隙新增不同扩展，不能按路径排序。
fn order<'a>(base: &[&'a str], left: &[&'a str], right: &[&'a str]) -> Option<Vec<&'a str>> {
    let names = |list: &[&'a str]| list.iter().copied().collect::<BTreeSet<_>>();
    let common = &names(left) & &names(right);
    let [old, a, b] = [base, left, right].map(|list| {
        list.iter()
            .copied()
            .filter(|p| common.contains(p))
            .collect::<Vec<_>>()
    });
    let anchors = if a == b {
        a
    } else {
        // 双方的前缀都恰好覆盖原来的同一段时，后面的重排与这段无关。
        // 对同一段给出两种顺序、或同一新增文件出现在不同位置时不推断。
        let original: BTreeMap<_, _> = old.iter().copied().zip(0..).collect();
        let mut merged = Vec::with_capacity(old.len());
        let mut furthest = 0;
        for i in 0..a.len() {
            furthest = furthest.max(*original.get(a[i])?).max(*original.get(b[i])?);
            if furthest == i {
                let range = merged.len()..i + 1;
                let (x, y, z) = (&a[range.clone()], &b[range.clone()], &old[range]);
                if x != y && x != z && y != z {
                    return None;
                }
                merged.extend_from_slice(if x == z { y } else { x });
            }
        }
        merged
    };
    let mut gaps = BTreeMap::new();
    for list in [left, right] {
        let mut prev = None;
        let mut start = 0;
        for (i, next) in list.iter().copied().map(Some).chain([None]).enumerate() {
            if next.is_some_and(|path| !common.contains(path)) {
                continue;
            }
            if start < i && gaps.insert((prev, next), &list[start..i]).is_some() {
                return None;
            }
            prev = next;
            start = i + 1;
        }
    }
    let mut out = Vec::new();
    let mut prev = None;
    for next in anchors.into_iter().map(Some).chain([None]) {
        if let Some(extra) = gaps.remove(&(prev, next)) {
            out.extend_from_slice(extra);
        }
        out.extend(next);
        prev = next;
    }
    gaps.is_empty().then_some(out)
}

// 数字、名字、字符串等是不可拆分的记号。保留词法器略过的注释和空白，
// 并把换行的两个字节作为一个单位，确保所有差异都能按原始字节切片。
#[derive(PartialEq, Eq)]
enum Part<'a> {
    Token(&'a str),
    Trivia(&'a str),
}

struct Text<'a> {
    text: &'a str,
    tokens: Vec<Part<'a>>,
    offsets: Vec<usize>,
    // 顶层声明的名字和记号区间，按原文先后排列。原文不能解析时为空。
    decls: Vec<(String, Range<usize>)>,
}

// 顶层声明的名字。接口实现中的方法属于实现，没有自己的名字。
fn declared(
    decl: &faux::ast::Decl,
    ranges: &faux::SourceRanges,
    text: &str,
    range: &Range<usize>,
) -> Option<String> {
    use faux::ast::DeclKind::*;
    Some(match &decl.kind {
        Routine(routine) if routine.implementation.is_some() => return None,
        Removed => return None,
        Routine(routine) => format!("fn {}", routine.name.join(".")),
        // 同一接口可以有多份实现，用 `{` 之前的整个声明头区分。
        Impl { .. } => text[range.clone()].split('{').next()?.trim().to_owned(),
        Extend { target, .. } => format!("extend {}", target.join(".")),
        Define(define) => {
            let target = ranges.nodes.get(&define.target.id)?;
            format!("define {}", &text[target.clone()])
        }
        Patch(patch) => format!("patch {}", patch.name),
        Record { name, .. }
        | Enum { name, .. }
        | Interface { name, .. }
        | Registry { name, .. }
        | Stage { name, .. }
        | Phase { name, .. }
        | Const { name, .. }
        | State { name, .. }
        | Generate { name, .. } => name.clone(),
    })
}

// 能按名字对应的顶层声明，包括声明形式和登记。
fn declarations(text: &str) -> Vec<(String, Range<usize>)> {
    let Ok((file, ranges)) = faux::parse_with_ranges(text) else {
        return vec![];
    };
    let decls = file.decls.iter().zip(&ranges.decls);
    let mut result = decls
        .filter_map(|(decl, range)| {
            Some((declared(decl, &ranges, text, range)?, range.clone()))
        })
        .collect::<Vec<_>>();
    // 声明形式和用它写下的登记单独存放，原文中与其他声明交错。
    let forms = file.forms.iter().zip(&ranges.forms);
    result.extend(forms.map(|(form, range)| (format!("form {}", form.name), range.clone())));
    let applications = file.applications.iter().zip(&ranges.applications);
    result.extend(applications.map(|((_, app), range)| {
        let name = format!("{} {}", app.form, app.routine.name.join("."));
        (name, range.clone())
    }));
    result.sort_by_key(|(_, range)| range.start);
    result
}

// 写明 `was 旧名` 的函数在另一份原文里若还叫旧名，两者是同一条声明。
fn follow(text: &str, decls: &mut [(String, Range<usize>)], known: &[(String, Range<usize>)]) {
    use faux::ast::DeclKind::Routine;
    let Ok((file, _)) = faux::parse_with_ranges(text) else {
        return;
    };
    let module = format!("{}.", file.module.join("."));
    let spellings = |was: &str| {
        let short = was.strip_prefix(&module).map(str::to_owned);
        std::iter::once(was.to_owned()).chain(short).map(|name| format!("fn {name}"))
    };
    let named = |decls: &[(String, Range<usize>)], name: &str| {
        decls.iter().filter(|(other, _)| other == name).count()
    };
    for decl in &file.decls {
        if let (Routine(routine), Some(was)) = (&decl.kind, &decl.was) {
            let new = format!("fn {}", routine.name.join("."));
            let mut found = spellings(&was.join(".")).filter(|old| named(known, old) == 1);
            let Some(old) = found.next() else {
                continue;
            };
            if named(known, &new) == 0
                && named(decls, &old) == 0
                && named(decls, &new) == 1
            {
                for (name, _) in decls.iter_mut().filter(|(name, _)| *name == new) {
                    name.clone_from(&old);
                }
            }
        }
    }
}

impl<'a> Text<'a> {
    fn new(text: &'a str) -> Result<Self, String> {
        let mut offsets = vec![0];
        let mut tokens = Vec::new();
        let mut push = |end, token| {
            let source = &text[*offsets.last().unwrap()..end];
            // 注释里的 g(2) 不能与可执行的 g(2) 对齐。
            tokens.push(if token {
                Part::Token(source)
            } else {
                Part::Trivia(source)
            });
            offsets.push(end);
        };
        let mut at = 0;
        for span in faux::token_ranges(text)?
            .into_iter()
            .chain([text.len()..text.len()])
        {
            while at < span.start {
                let c = text[at..].chars().next().unwrap();
                at += c.len_utf8();
                if c != '\r' || !text[at..].starts_with('\n') {
                    push(at, false);
                }
            }
            if !span.is_empty() {
                push(span.end, &text[span.clone()] != "\n");
                at = span.end;
            }
        }
        let at = |byte| offsets.partition_point(|offset| *offset < byte);
        let decls = declarations(text)
            .into_iter()
            .map(|(name, range)| (name, at(range.start)..at(range.end)))
            .collect();
        Ok(Self {
            text,
            tokens,
            offsets,
            decls,
        })
    }

    // 两份原文的同名声明及其间隔依次成对。新声明整段落在间隔里，它的结尾与前一条
    // 声明的结尾文字相同时，也不会把后者的修改对到前者身上。
    fn segments(&self, other: &Text<'_>) -> Vec<(Range<usize>, Range<usize>)> {
        // 同一类型可以扩展多次，名字相同时不能说明是哪一条。
        let mut counts = BTreeMap::<&str, [usize; 2]>::new();
        for (side, text) in [self, other].into_iter().enumerate() {
            for (name, _) in &text.decls {
                counts.entry(name).or_default()[side] += 1;
            }
        }
        // 两边条数相同时按先后逐条对应，否则留给间隔内的记号比较。
        let named = |text: &'_ Text<'_>| {
            let mut seen = BTreeMap::<&str, usize>::new();
            let mut result = (vec![], vec![]);
            for (name, range) in &text.decls {
                let [a, b] = counts[name.as_str()];
                let index = seen.entry(name).or_default();
                *index += 1;
                if a == b || a.max(b) < 2 {
                    result.0.push((name.clone(), *index));
                    result.1.push(range.clone());
                }
            }
            result
        };
        let ((names, ranges), (others, targets)) = (named(self), named(other));
        let mut pairs = vec![];
        let mut next = (0, 0);
        let mut same = |a: usize, b: usize, next: (usize, usize)| {
            pairs.extend((next.0..a).zip(next.1..b));
        };
        diff(&names, &others, 0, 0, &mut |a, b| {
            same(a.start, b.start, next);
            next = (a.end, b.end);
        });
        same(names.len(), others.len(), next);
        let mut result = vec![];
        let (mut i, mut j) = (0, 0);
        for (a, b) in pairs {
            let (a, b) = (ranges[a].clone(), targets[b].clone());
            result.extend([(i..a.start, j..b.start), (a.clone(), b.clone())]);
            (i, j) = (a.end, b.end);
        }
        result.push((i..self.tokens.len(), j..other.tokens.len()));
        result
    }

    fn bytes(&self, r: Range<usize>, reverse: bool) -> Range<usize> {
        let n = self.tokens.len();
        let r = if reverse { n - r.end..n - r.start } else { r };
        self.offsets[r.start]..self.offsets[r.end]
    }
}

#[derive(PartialEq, Eq)]
struct Edit<'a> {
    span: Range<usize>,
    replacement: &'a str,
}

fn edits<'a>(base: &Text<'_>, other: &Text<'a>, reverse: bool) -> Vec<Edit<'a>> {
    let mut changes: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut segments = base.segments(other);
    if reverse {
        let flip = |range: Range<usize>, len| len - range.end..len - range.start;
        let (n, m) = (base.tokens.len(), other.tokens.len());
        segments.reverse();
        for (a, b) in &mut segments {
            (*a, *b) = (flip(a.clone(), n), flip(b.clone(), m));
        }
    }
    for (a, b) in segments {
        let (old, new) = (&base.tokens[a.clone()], &other.tokens[b.clone()]);
        diff(old, new, a.start, b.start, &mut |a, b| {
            if a.is_empty() && b.is_empty() {
                return;
            }
            if let Some((old, new)) = changes.last_mut()
                && old.end == a.start
                && new.end == b.start
            {
                old.end = a.end;
                new.end = b.end;
            } else {
                changes.push((a, b));
            }
        });
    }
    if reverse {
        changes.reverse();
    }
    changes
        .into_iter()
        .map(|(a, b)| Edit {
            span: base.bytes(a, reverse),
            replacement: &other.text[other.bytes(b, reverse)],
        })
        .collect()
}

// Myers 最短编辑路径。每条对角线只保留最远横坐标和该路径穿过中线时
// 的纵坐标，递归重建两侧的改动，无需分配两个文件长度乘积的矩阵。
fn middle<T: Eq>(a: &[T], b: &[T]) -> usize {
    let pivot = a.len() / 2;
    let size = a.len() + b.len();
    let center = b.len() + 1;
    let mut paths = vec![(0, 0); size + 3];
    for d in 0..=size {
        // 恰好 d 次插入或删除。不能删掉超过 a.len() 项，也不能
        // 插入超过 b.len() 项，尤其是整块删除后只有很短替代文本时。
        let min = center + d - 2 * d.min(b.len());
        let max = center + 2 * d.min(a.len()) - d;
        for k in (min..=max).step_by(2) {
            let (mut x, mut crossing) =
                if k + d == center || k != center + d && paths[k - 1].0 < paths[k + 1].0 {
                    paths[k + 1]
                } else {
                    let (x, y) = paths[k - 1];
                    (x + 1, y)
                };
            let mut y = x + center - k;
            if x == pivot {
                crossing = y;
            }
            while x < a.len() && y < b.len() && a[x] == b[y] {
                x += 1;
                y += 1;
                if x == pivot {
                    crossing = y;
                }
            }
            if x == a.len() && y == b.len() {
                return crossing;
            }
            paths[k] = (x, crossing);
        }
    }
    unreachable!()
}

fn diff<T: Eq>(
    a: &[T],
    b: &[T],
    i: usize,
    j: usize,
    emit: &mut impl FnMut(Range<usize>, Range<usize>),
) {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    let (i, j) = (i + prefix, j + prefix);
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[..a.len() - suffix], &b[..b.len() - suffix]);
    if a.is_empty() && b.is_empty() {
        return;
    }
    if a.len() == 1
        && let Some(at) = b.iter().position(|v| *v == a[0])
    {
        emit(i..i, j..j + at);
        emit(i + 1..i + 1, j + at + 1..j + b.len());
        return;
    }
    if a.len() <= 1 || b.is_empty() {
        emit(i..i + a.len(), j..j + b.len());
        return;
    }
    let x = a.len() / 2;
    let y = middle(a, b);
    diff(&a[..x], &b[..y], i, j, emit);
    diff(&a[x..], &b[y..], i + x, j + y, emit);
}

fn combine(base: &str, left: &[Edit<'_>], right: &[Edit<'_>]) -> Result<String, String> {
    combine_with(base, left, right).map(|combined| combined.text)
}

struct Combined {
    text: String,
    // 两侧原文中保留下来的各段在结果中的位置。
    pieces: [Parts; 2],
    // 两侧各自写入的部分在结果中的位置。
    changes: [Parts; 2],
}

fn combine_with(
    base: &str,
    mut left: &[Edit<'_>],
    mut right: &[Edit<'_>],
) -> Result<Combined, String> {
    let mut text = String::new();
    let mut changes = [Parts::new(), Parts::new()];
    let mut at = 0;
    let mut pieces = [Parts::new(), Parts::new()];
    let mut offsets = [0, 0];
    let mut keep = |side: usize, offsets: &mut [usize; 2], len: usize, to: usize| {
        pieces[side].push((offsets[side]..offsets[side] + len, to));
        offsets[side] += len;
    };
    while !left.is_empty() || !right.is_empty() {
        let before = [left.len(), right.len()];
        let next = match (left.first(), right.first()) {
            (Some(a), Some(b)) if a == b => {
                left = &left[1..];
                right = &right[1..];
                a
            }
            (Some(a), Some(b))
                if a.span.start == b.span.start && a.span.is_empty() && b.span.is_empty()
                    || a.span.end > b.span.start && b.span.end > a.span.start =>
            {
                return Err(format!(
                    "基础字节 {:?} {:?}，当前改为 {:?}；基础字节 {:?} {:?}，草稿改为 {:?}",
                    a.span,
                    &base[a.span.clone()],
                    a.replacement,
                    b.span,
                    &base[b.span.clone()],
                    b.replacement,
                ));
            }
            (Some(a), b) if b.is_none_or(|b| a.span.end <= b.span.start) => {
                left = &left[1..];
                a
            }
            (_, Some(b)) => {
                right = &right[1..];
                b
            }
            _ => unreachable!(),
        };
        for (side, count) in [left.len(), right.len()].into_iter().enumerate() {
            let shared = next.span.start - at;
            keep(side, &mut offsets, shared, text.len());
            if count < before[side] {
                let start = offsets[side];
                let range = start..start + next.replacement.len();
                changes[side].push((range, text.len() + shared));
                keep(
                    side,
                    &mut offsets,
                    next.replacement.len(),
                    text.len() + shared,
                );
            } else {
                offsets[side] += next.span.len();
            }
        }
        text.push_str(&base[at..next.span.start]);
        text.push_str(next.replacement);
        at = next.span.end;
    }
    for side in 0..2 {
        keep(side, &mut offsets, base.len() - at, text.len());
    }
    text.push_str(&base[at..]);
    Ok(Combined {
        text,
        pieces,
        changes,
    })
}

// 对齐只看文字。写进声明内部的修改在合并后须仍在同名的声明里，前后声明的文字相同时
// 不能把它写到邻居中。
fn misplaced(own: &str, changes: &Parts, merged: &str) -> bool {
    let (own, text) = (declarations(own), merged);
    let mut merged = declarations(merged);
    if merged.is_empty() {
        return false;
    }
    follow(text, &mut merged, &own);
    let inside = |range: &Range<usize>, at: usize| range.start < at && at < range.end;
    changes.iter().any(|(range, to)| {
        own.iter()
            .filter(|(_, decl)| {
                if range.is_empty() {
                    inside(decl, range.start)
                } else {
                    decl.start < range.end && range.start < decl.end
                }
            })
            .any(|(name, decl)| {
                let at = to + range.start.max(decl.start) - range.start;
                !merged.iter().any(|(other, found)| {
                    let same = if range.is_empty() {
                        inside(found, at)
                    } else {
                        found.contains(&at)
                    };
                    same && other == name
                })
            })
    })
}

fn placements(base: &str, current: &str, draft: &str) -> Result<[Pieces; 2], String> {
    let [old, a, b] = [base, current, draft].map(Text::new);
    let (mut old, mut a, mut b) = (old?, a?, b?);
    follow(current, &mut a.decls, &old.decls);
    follow(draft, &mut b.decls, &old.decls);
    let (left, right) = (edits(&old, &a, false), edits(&old, &b, false));
    let combined = combine_with(base, &left, &right)?;
    // 相同的文字重复出现时，从后往前对齐会落到另一处。
    for text in [&mut old, &mut a, &mut b] {
        text.tokens.reverse();
    }
    let (left, right) = (edits(&old, &a, true), edits(&old, &b, true));
    let reversed = combine_with(base, &left, &right)?;
    let merged = combined.text;
    let sides = [current, draft].into_iter();
    let pieces = sides.zip(combined.pieces).zip(reversed.pieces);
    let mut pieces = pieces.map(|((own, parts), reversed)| Pieces {
        whole: retained(own, &merged),
        parts,
        reversed,
    });
    Ok([pieces.next().unwrap(), pieces.next().unwrap()])
}

// 名字唯一且逐字相同的声明，以及它们在 to 中的起点。
fn retained(from: &str, to: &str) -> Parts {
    fn unique(text: &str) -> BTreeMap<String, Option<Range<usize>>> {
        let mut result = BTreeMap::new();
        for (name, range) in declarations(text) {
            let entry = result.entry(name).or_insert(Some(range.clone()));
            if *entry != Some(range) {
                *entry = None;
            }
        }
        result
    }
    let targets = unique(to);
    let mut parts = Parts::new();
    for (name, range) in unique(from) {
        if let Some(range) = range
            && let Some(Some(found)) = targets.get(&name)
            && from[range.clone()] == to[found.clone()]
        {
            parts.push((range, found.start));
        }
    }
    parts.sort_by_key(|(range, _)| range.start);
    parts
}

fn merge_text(base: &str, current: &str, draft: &str) -> Result<String, String> {
    if current == draft || draft == base {
        return Ok(current.into());
    }
    if current == base {
        return Ok(draft.into());
    }
    let mut old = Text::new(base).map_err(|e| format!("基础 {e}"))?;
    let mut a = Text::new(current).map_err(|e| format!("当前 {e}"))?;
    let mut b = Text::new(draft).map_err(|e| format!("草稿 {e}"))?;
    follow(current, &mut a.decls, &old.decls);
    follow(draft, &mut b.decls, &old.decls);
    let left = edits(&old, &a, false);
    let right = edits(&old, &b, false);
    let combined = combine_with(base, &left, &right)?;
    let candidate = combined.text;

    // 例如 f(x,x) 缩为 f(x)，另一方改了第一个参数。两种对齐必须给出
    // 相同结果，否则无法仅凭文本判断保留的是哪一处。
    old.tokens.reverse();
    a.tokens.reverse();
    b.tokens.reverse();
    let x = edits(&old, &a, true);
    let y = edits(&old, &b, true);
    if (left != x && candidate != combine(base, &x, &right)?)
        || (right != y && candidate != combine(base, &left, &y)?)
        || (left != x && right != y && candidate != combine(base, &x, &y)?)
        || misplaced(current, &combined.changes[0], &candidate)
        || misplaced(draft, &combined.changes[1], &candidate)
    {
        return Err(format!(
            "基础字节 0..{} 有多个合并位置，当前 {current:?}，草稿 {draft:?}",
            base.len()
        ));
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, text: &str) -> SourceFile {
        SourceFile {
            path: path.into(),
            text: text.into(),
            is_mod: path != "main.fox",
        }
    }

    fn reissue(files: &[SourceFile]) -> (Release, Release) {
        let original = Release::compile_project(files).unwrap();
        let first = original
            .with_project_files(&files[..1], &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let again = first
            .with_project_files(files, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let opened = Release::decode(&again.encode().unwrap()).unwrap();
        assert_eq!(
            opened.project_files().unwrap(),
            original.project_files().unwrap()
        );
        assert_ne!(opened.version(), original.version());
        (original, opened)
    }

    #[test]
    fn an_added_declaration_does_not_receive_an_edit_made_in_its_neighbor() {
        let base = "module m : sim\nstruct A { n:i32 }\nfn read(x:i32)->i32 { let a=1; 10+0 }\nfn last()->i32 { read(5) }\n";
        for method in [
            "fn A.zero()->i32 { 0 }\n",
            "fn A.zero(x:i32)->i32 { let a=1; 10+0 }\n",
            "struct B { n:i32 }\n",
        ] {
            for (anchor, before) in [("fn last", true), ("fn read", true), ("}\n", false)] {
                let at = if before {
                    base.find(anchor).unwrap()
                } else {
                    base.len()
                };
                for (from, to) in [("a=1", "a=2"), ("5", "6"), ("n:i32", "n:i64")] {
                    let mut upstream = base.to_owned();
                    upstream.insert_str(at, method);
                    // 同一侧还有别处的修改时，最短差异会把方法的结尾当成原来的结尾。
                    let whole = |text: &str| text.replacen(from, to, 1);
                    let upstream = format!(
                        "{}{}{}",
                        whole(&upstream[..at]),
                        method,
                        &upstream[at + method.len()..]
                    );
                    let mine = base.replace("10+0", "10+x");
                    let expected = upstream.replacen(
                        "fn read(x:i32)->i32 { let a=1; 10+0",
                        "fn read(x:i32)->i32 { let a=1; 10+x",
                        1,
                    );
                    let expected = expected.replacen(
                        "fn read(x:i32)->i32 { let a=2; 10+0",
                        "fn read(x:i32)->i32 { let a=2; 10+x",
                        1,
                    );
                    assert_eq!(merge_text(base, &upstream, &mine).unwrap(), expected);
                    assert_eq!(merge_text(base, &mine, &upstream).unwrap(), expected);
                }
            }
        }
    }

    #[test]
    fn declarations_of_the_same_kind_are_not_paired_by_their_order() {
        let base = "module m : sim\nimpl S for A { fn f(self)->i32 { 1 } }\nimpl S for B { fn f(self)->i32 { 1 } }\n\
                    extend A { a:i32=1 }\nextend A { b:i32=1 }\n";
        for (added, before) in [
            ("impl S for C { fn f(self)->i32 { 1 } }\n", "impl S for A"),
            ("impl S for C { fn f(self)->i32 { 1 } }\n", "impl S for B"),
            ("extend A { c:i32=1 }\n", "extend A { a"),
            ("extend A { c:i32=1 }\n", "extend A { b"),
        ] {
            let upstream = base.replace(before, &format!("{added}{before}"));
            for line in base.lines().skip(1) {
                let edited = line.replace("1 }", "2 }").replace("=1", "=2");
                let mine = base.replace(line, &edited);
                let expected = upstream.replace(line, &edited);
                for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
                    // 不能唯一对应时可以拒绝，但不能写到别的声明里。
                    if let Ok(text) = merge_text(base, left, right) {
                        assert_eq!(text, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn an_edit_never_moves_into_another_declaration() {
        let base = "module m : sim\nextend Row { a:i32=1 }\nextend Row { b:i32=10+0 }\n";
        let method = "fn Row.zero()->i32 { 10+0 }\n";
        let upstream = format!("{}{method}", base.replace("10+0", "20+0"));
        let mine = base.replace("10+0", "10+5");
        let expected = format!("{}{method}", base.replace("10+0", "20+5"));
        assert_eq!(merge_text(base, &upstream, &mine).unwrap(), expected);
        assert_eq!(merge_text(base, &mine, &upstream).unwrap(), expected);
        // 条数不同时不能逐条对应，宁可拒绝。
        let extra = "extend Row { c:i32=10+0 }\n";
        for upstream in [
            format!("{}{extra}{method}", base.replace("10+0", "20+0")),
            format!("module m : sim\n{extra}{}{method}", &base[15..]),
        ] {
            for (left, right) in [(&upstream, &mine), (&mine, &upstream)] {
                if let Ok(text) = merge_text(base, left, right) {
                    assert!(text.contains(method), "{text}");
                    assert!(text.contains("10+5") || text.contains("20+5"), "{text}");
                }
            }
        }
    }

    #[test]
    fn stale_draft_cannot_change_or_remove_an_identical_reintroduced_file() {
        let files = [
            file("main.fox", "module main : sim\nfn count()->i32 { 1 }"),
            file("rate.fox", "module rate : sim\nfn scale()->i32 { 2 }"),
            file("tax.fox", "module tax : sim\nfn add()->i32 { 3 }"),
        ];
        let (base, current) = reissue(&files);
        let mut draft = files.clone();
        draft[1].text = draft[1].text.replace("{ 2 }", "{ 4 }");
        // 普通三方字节合并无法分辨两次引入。
        assert_eq!(
            merge(&files, &current.project_files().unwrap(), &draft).unwrap(),
            draft
        );
        current
            .with_project_files(&draft, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let error = current.merge_project(&base, &draft).unwrap_err();
        assert!(
            error.contains("rate.fox") && error.contains("来源"),
            "{error}"
        );
        assert!(merge_project(&base, &current, &files[..2]).is_err());
        let mut moved = files.clone();
        moved.swap(1, 2);
        assert!(merge_project(&base, &current, &moved).is_err());
        let mut unrelated = files.clone();
        unrelated[0].text = unrelated[0].text.replace("1", "7");
        assert_eq!(
            merge_project(&base, &current, &unrelated).unwrap(),
            unrelated
        );
        assert_eq!(base.project_files().unwrap(), files);
        assert_eq!(current.project_files().unwrap(), files);
    }

    #[test]
    fn a_new_caller_in_a_stale_draft_keeps_its_original_dependency() {
        let files = [
            file("main.fox", "module main : sim\nfn count()->i32 { 1 }"),
            file("rate.fox", "module rate : sim\nfn scale()->i32 { 2 }"),
        ];
        let (base, current) = reissue(&files);
        let mut draft = files.to_vec();
        draft.push(file(
            "quote.fox",
            "module quote : sim\nuse rate.*\nfn price()->i32 { scale() }",
        ));
        base.with_project_files(&draft, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        current
            .with_project_files(&draft, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let error = merge_project(&base, &current, &draft).unwrap_err();
        assert!(
            error.contains("quote.fox") && error.contains("rate") && error.contains("绑定"),
            "{error}"
        );
    }

    #[test]
    fn swapping_paths_or_moving_a_module_does_not_move_an_edit_to_its_neighbor() {
        let files = [
            file("main.fox", "module main : sim\nfn count()->i32 { 1 }"),
            file("rate.fox", "module rate : sim\nfn scale()->i32 { 2 }"),
            file("tax.fox", "module tax : sim\nfn scale()->i32 { 2 }"),
        ];
        let base = Release::compile_project(&files).unwrap();
        let mut swapped = files.clone();
        swapped[1].path = "tax.fox".into();
        swapped[2].path = "rate.fox".into();
        let current = base
            .with_project_files(&swapped, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        assert_eq!(base.version(), current.version());
        assert_ne!(base.project_revision(), current.project_revision());
        assert_eq!(current.merge_project(&base, &swapped).unwrap(), swapped);
        let mut draft = files.clone();
        draft[1].text = draft[1].text.replace("{ 2 }", "{ 4 }");
        let unchecked = merge(&files, &swapped, &draft).unwrap();
        let wrong = current
            .with_project_files(&unchecked, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        assert_eq!(
            wrong
                .instantiate()
                .unwrap()
                .invoke("tax::scale", &[])
                .unwrap(),
            serde_json::json!(4)
        );
        let error = current.merge_project(&base, &draft).unwrap_err();
        assert!(
            error.contains("rate.fox") && error.contains("tax"),
            "{error}"
        );

        let mut moved = files.clone();
        moved[2].path = "lib/tax.fox".into();
        let current = base
            .with_project_files(&moved, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        assert!(current.merge_project(&base, &files[..2]).is_err());
        assert_eq!(current.merge_project(&base, &moved).unwrap(), moved);
        let merged = current.merge_project(&base, &draft).unwrap();
        assert_eq!(merged[1], draft[1]);
        assert_eq!(merged[2], moved[2]);
    }

    #[test]
    fn moving_a_path_in_a_stale_draft_does_not_transfer_a_published_edit() {
        let files = [
            file("main.fox", "module main : sim\nfn count()->i32 { 1 }"),
            file("rate.fox", "module rate : sim\nfn scale()->i32 { 2 }"),
            file("tax.fox", "module tax : sim\nfn scale()->i32 { 2 }"),
        ];
        let base = Release::compile_project(&files).unwrap();
        let mut edited = files.clone();
        edited[1].text = edited[1].text.replace("{ 2 }", "{ 4 }");
        let current = base
            .with_project_files(&edited, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let mut swapped = files.clone();
        swapped[1].path = "tax.fox".into();
        swapped[2].path = "rate.fox".into();
        let unchecked = merge(&files, &edited, &swapped).unwrap();
        let wrong = current
            .with_project_files(&unchecked, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let mut instance = wrong.instantiate().unwrap();
        assert_eq!(instance.invoke("rate::scale", &[]).unwrap(), 2);
        assert_eq!(instance.invoke("tax::scale", &[]).unwrap(), 4);
        let error = current.merge_project(&base, &swapped).unwrap_err();
        assert!(
            error.contains("rate.fox") && error.contains("tax"),
            "{error}"
        );
    }

    #[test]
    fn moving_a_withdrawn_module_in_a_stale_draft_cannot_revive_it() {
        let files = [
            file("main.fox", "module main : sim\nfn count()->i32 { 1 }"),
            file("tax.fox", "module tax : sim\nfn scale()->i32 { 2 }"),
        ];
        let base = Release::compile_project(&files).unwrap();
        let current = base
            .with_project_files(&files[..1], &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let mut moved = files.clone();
        moved[1].path = "lib/tax.fox".into();
        assert_eq!(merge(&files, &files[..1], &moved).unwrap(), moved);
        let error = current.merge_project(&base, &moved).unwrap_err();
        assert!(
            error.contains("lib/tax.fox") && error.contains("tax.fox"),
            "{error}"
        );
    }

    #[test]
    fn reordering_declarations_cannot_transfer_a_body_change_to_a_neighbor() {
        let files = [file(
            "main.fox",
            "module main : sim\nfn a()->i32 { 2 }\nfn b()->i32 { 2 }",
        )];
        let base = Release::compile_project(&files).unwrap();
        let swapped = [file(
            "main.fox",
            "module main : sim\nfn b()->i32 { 2 }\nfn a()->i32 { 2 }",
        )];
        // 一侧挪走 a，另一侧改了 a，文本阶段就须拒绝。改的是 b 时文本可以合并，两条
        // 声明仍各自对应，但换序使模块重新引入，还要确认来源。
        for (name, merged) in [("a", false), ("b", true)] {
            let mut edited = files.clone();
            let old = format!("fn {name}()->i32 {{ 2 }}");
            edited[0].text = edited[0].text.replace(&old, &old.replace("{ 2 }", "{ 4 }"));
            let unchecked = merge(&files, &edited, &swapped);
            assert_eq!(unchecked.is_ok(), merged);
            if let Ok(files) = unchecked {
                assert_eq!(
                    files[0].text,
                    swapped[0]
                        .text
                        .replace(&old, &old.replace("{ 2 }", "{ 4 }"))
                );
            }
            for (left, right) in [(&edited, &swapped), (&swapped, &edited)] {
                let current = base
                    .with_project_files(left, &BTreeMap::new(), &serde_json::json!([]))
                    .unwrap();
                let error = current.merge_project(&base, right).unwrap_err();
                assert!(
                    error.contains("main.fox") && (!merged || error.contains("来源")),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn reintroducing_the_same_name_with_swapped_parameters_requires_confirmation() {
        let source = |args: &str, body: &str| {
            [file(
                "main.fox",
                &format!("module main : sim\nfn scale({args})->i32 {{ {body} }}"),
            )]
        };
        let files = source("x:i32,y:i32", "x");
        let base = Release::compile_project(&files).unwrap();
        let edited = source("x:i32,y:i32", "y");
        let swapped = source("y:i32,x:i32", "x");
        let evaluate = |r: &Release| {
            r.instantiate()
                .unwrap()
                .invoke("main::scale", &[2.into(), 7.into()])
                .unwrap()
        };
        let apply = |contents: &[SourceFile]| {
            base.with_project_files(contents, &BTreeMap::new(), &serde_json::json!([]))
                .unwrap()
        };
        let unchecked = merge(&files, &edited, &swapped).unwrap();
        assert_eq!(evaluate(&apply(&unchecked)), 2);
        for (left, right) in [(&edited, &swapped), (&swapped, &edited)] {
            let current = apply(left);
            assert_eq!(evaluate(&current), 7);
            let error = current.merge_project(&base, right).unwrap_err();
            assert!(
                error.contains("main.fox") && error.contains("来源"),
                "{error}"
            );
        }
    }

    #[test]
    fn disjoint_body_edits_keep_the_same_source_in_both_directions() {
        let source = |a: i32, b: i32| {
            [file(
                "main.fox",
                &format!("module main : sim\nfn a()->i32 {{ {a} }}\nfn b()->i32 {{ {b} }}"),
            )]
        };
        let base = Release::compile_project(&source(2, 2)).unwrap();
        let (first, second) = (source(4, 2), source(2, 7));
        for (left, right) in [(&first, &second), (&second, &first)] {
            let current = base
                .with_project_files(left, &BTreeMap::new(), &serde_json::json!([]))
                .unwrap();
            let files = current.merge_project(&base, right).unwrap();
            assert_eq!(files, source(4, 7));
            let next = current
                .with_project_files(&files, &BTreeMap::new(), &serde_json::json!([]))
                .unwrap();
            for name in ["main::a", "main::b"] {
                assert_eq!(base.definition_origin(name), next.definition_origin(name));
            }
        }
    }

    #[test]
    fn editing_advice_needs_confirmation_after_its_target_is_rebound() {
        let files = [
            file(
                "main.fox",
                include_str!("../../../../examples/evolving/service.fox"),
            ),
            file(
                "rule.fox",
                include_str!("../../../../examples/evolving/rule.fox"),
            ),
            file(
                "correction.fox",
                include_str!("../../../../examples/evolving/correction.fox"),
            ),
        ];
        let base = Release::compile_project(&files).unwrap();
        let premium = "correction::premium";
        let key = base.inspect(premium).unwrap()["editableTarget"]["key"].clone();
        let mut draft = files.clone();
        draft[2].text = draft[2].text.replace("+ 3", "+ 4");
        let mut split = files.clone();
        split[1].text = files[1].text.replace(
            "{ weight(1) } else",
            r#"{ #two weight(1) } else if message == "four" { #four weight(2) } else"#,
        );
        // 另一侧只改了无关文件的注释。合并先交出文件，让作者在当前版明确选择调用点。
        let mut commented = files.clone();
        commented[0].text.insert_str(0, "// 保留批注\r\n");
        let current = base
            .with_project_files(&commented, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        let merged = current.merge_project(&base, &split).unwrap();
        assert_eq!(merged[0], commented[0]);
        assert_eq!(merged[1], split[1]);
        assert!(
            current
                .with_project_files(&merged, &BTreeMap::new(), &serde_json::json!([]))
                .is_err()
        );
        let confirmed = current
            .with_project_files(
                &merged,
                &BTreeMap::new(),
                &serde_json::json!([
                    {"retarget":premium,"target":"rule::double","key":"four"}
                ]),
            )
            .unwrap();
        assert_eq!(
            confirmed.inspect(premium).unwrap()["editableTarget"]["key"],
            "four"
        );
        for (source, extra) in [
            (
                &files,
                serde_json::json!([
                    {"remove":"rule"},
                    {"retarget":premium,"target":"rule::double","key":key}
                ]),
            ),
            (
                &split,
                serde_json::json!([
                    {"retarget":premium,"target":"rule::double","key":"four"}
                ]),
            ),
        ] {
            let current = base
                .with_project_files(source, &BTreeMap::new(), &extra)
                .unwrap();
            assert_eq!(
                base.definition_origin(premium),
                current.definition_origin(premium)
            );
            let error = current.merge_project(&base, &draft).unwrap_err();
            assert!(
                error.contains("correction.fox") && error.contains("绑定"),
                "{error}"
            );
            let mut confirmed = current.project_files().unwrap();
            confirmed[2].text = confirmed[2].text.replace("+ 3", "+ 4");
            let next = current
                .with_project_files(&confirmed, &BTreeMap::new(), &serde_json::json!([]))
                .unwrap();
            assert_eq!(
                next.inspect(premium).unwrap()["editableTarget"],
                current.inspect(premium).unwrap()["editableTarget"]
            );
        }
    }

    #[test]
    fn only_an_actual_shared_source_can_be_used_for_a_three_way_merge() {
        let files = [file("main.fox", "module main : sim\nfn count()->i32 { 1 }")];
        let base = Release::compile_project(&files).unwrap();
        let foreign = Release::compile_project(&[file(
            "main.fox",
            "module main : sim\nfn count()->i32 { 9 }",
        )])
        .unwrap();
        let mut draft = files.to_vec();
        draft.push(file(
            "quote.fox",
            "module quote : sim\nfn price()->i32 { 2 }",
        ));
        assert!(
            merge_project(&base, &foreign, &draft)
                .unwrap_err()
                .contains("共同来源")
        );
        let mut commented = files.clone();
        commented[0].text.insert_str(0, "// 并发修订\r\n");
        let current = base
            .with_project_files(&commented, &BTreeMap::new(), &serde_json::json!([]))
            .unwrap();
        assert_eq!(current.version(), base.version());
        assert_ne!(current.project_revision(), base.project_revision());
        draft[0].text = draft[0].text.replace("1", "8");
        let result = merge_project(&base, &current, &draft).unwrap();
        assert_eq!(result[0].text, format!("// 并发修订\r\n{}", draft[0].text));
        assert_eq!(result[1], draft[1]);
    }

    #[test]
    fn independent_tokens_keep_the_source_bytes() {
        let old = "// 费用\r\n\tfn f(n:i32) { g(2, 2, 2) }\r\n";
        let a = old.replace("费用", "修订").replace("(2,", "(4,");
        let b = old.replace("n:i32", "count:i64").replace(", 2)", ", 6)");
        let expected = "// 修订\r\n\tfn f(count:i64) { g(4, 2, 6) }\r\n";
        assert_eq!(merge_text(old, &a, &b).unwrap(), expected);
        assert_eq!(merge_text(old, &b, &a).unwrap(), expected);
        let c = old.replace("\r\n", "\n");
        assert_eq!(merge_text(old, &b, &c).unwrap(), b.replace("\r\n", "\n"));
    }

    #[test]
    fn overlapping_literals_show_original_byte_ranges_and_both_changes() {
        let input = |n| [file("rule.fox", &format!("// 中\r\nx*{n}"))];
        let (old, a, b) = (input(12), input(13), input(42));
        let error = merge(&old, &a, &b).unwrap_err();
        for part in ["rule.fox", "10..12", "13", "42"] {
            assert!(error.contains(part), "{error}");
        }
        assert_eq!((old, a, b), (input(12), input(13), input(42)));
        assert!(merge_text("cost", "costX", "newcost").is_err());
        assert!(merge_text("g(a,a)", "g(a)", "g(b,a)").is_err());
    }

    #[test]
    fn insertions_at_the_same_place_must_agree() {
        let err = merge_text("f(x)", "f(x,y)", "f(x,z)").unwrap_err();
        assert!(
            err.contains("3..3") && err.contains(",y") && err.contains(",z"),
            "{err}"
        );
        assert_eq!(merge_text("f(x)", "f(x,y)", "f(x,y)").unwrap(), "f(x,y)");
        assert_eq!(merge_text("f(x)", "f(x,y)", "g(x,y)").unwrap(), "g(x,y)");
        assert_eq!(merge_text("f(x)", "f(x,y)", "f(w)").unwrap(), "f(w,y)");
    }

    #[test]
    fn turning_code_into_a_comment_conflicts_with_editing_that_code() {
        let base = "fn f(){\n    g(2)\n}\n";
        let left = base.replace("g(2)", "// g(2)");
        let right = base.replace("g(2)", "g(3)");
        assert!(merge_text(base, &left, &right).is_err());
    }

    #[test]
    fn added_and_deleted_files_keep_both_sides_or_conflict() {
        let a = file("main.fox", "module main : sim");
        let b = file("one.fox", "fn f(){}");
        let c = file("two.fox", "fn g(){}");
        let old = [a.clone(), b.clone()];
        let left = [a.clone()];
        let right = [a.clone(), b.clone(), c.clone()];
        assert_eq!(merge(&old, &left, &right).unwrap(), [a.clone(), c.clone()]);
        let updated = file("one.fox", "fn f(){ g() }");
        let changed = [a.clone(), updated.clone()];
        let err = merge(&old, &left, &changed).unwrap_err();
        assert!(
            err.contains("one.fox") && err.contains("缺失") && err.contains("g()"),
            "{err}"
        );
        assert!(merge(&left, &old, &changed).is_err());
        let host = SourceFile {
            is_mod: false,
            ..b.clone()
        };
        let promoted = [a.clone(), host];
        assert!(merge(&old, &left, &promoted).is_err());
        assert!(merge(&left, &old, &promoted).is_err());
        assert_eq!(
            merge(&old, &promoted, &changed).unwrap()[1],
            SourceFile {
                is_mod: false,
                ..updated
            }
        );
        assert!(merge(&old, &old, &[a.clone(), a]).is_err());
    }

    #[test]
    fn do_not_guess_extension_order() {
        let project = |s: &str| {
            s.chars()
                .map(|c| file(&format!("{c}.fox"), ""))
                .collect::<Vec<_>>()
        };
        let old = project("abc");
        let check = |a, b| merge(&old, &project(a), &project(b));
        assert_eq!(check("axbc", "abyc").unwrap(), project("axbyc"));
        assert_eq!(check("cab", "abc").unwrap(), project("cab"));
        assert_eq!(check("cab", "cab").unwrap(), project("cab"));
        assert_eq!(
            merge(&project("abcd"), &project("bacd"), &project("abdc")).unwrap(),
            project("badc")
        );
        assert!(check("abxc", "axbc").is_err());
        for (a, b) in [("axbc", "aybc"), ("cab", "abyc"), ("cba", "acb")] {
            let err = check(a, b).unwrap_err();
            assert!(err.contains("顺序") && err.contains("a.fox"), "{err}");
        }
    }

    #[test]
    fn adding_or_removing_a_neighbor_does_not_retarget_a_body_edit() {
        let base = "fn f()->i32 { 1 }\nfn g()->i32 { 1 }\n";
        let current = "fn g()->i32 { 1 }\n";
        let draft = "fn f()->i32 { 2 }\nfn g()->i32 { 1 }\n";
        assert!(merge_text(base, current, draft).is_err());
        let added = format!("fn h()->i32 {{ 1 }}\n{base}");
        assert_eq!(
            merge_text(base, &added, draft).unwrap(),
            format!("fn h()->i32 {{ 1 }}\n{draft}")
        );
    }

    #[test]
    fn sparse_edits_at_opposite_ends() {
        let middle = "fn read(x:i32)->i32 { x }\n".repeat(4096);
        let text = |a, b, c| format!("{a}\n{middle}{b}\n{middle}{c}");
        assert_eq!(
            merge_text(&text(1, 2, 3), &text(4, 2, 6), &text(1, 5, 3)).unwrap(),
            text(4, 5, 6)
        );
    }
}
