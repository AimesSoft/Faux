//! 将完整草稿对应到当前模块。先得到一批日常修订、撤销、重交和重绑，
//! 再统一解析依赖、类型和组合，不在文件之间产生可采用的中间版。
use super::{Added, Input, arranged, equivalent};
use crate::link::key;
use crate::release::{Release, dependencies, revision::Renames, syntax};
use faux::{
    SourceFile,
    ast::{self, File},
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

mod bodies;
mod sites;
pub(in crate::release) use sites::Draft;
#[cfg(test)]
mod tests;

/// 行列号和 `at node` 号属于当前宿主原文。重开后继续改通知体时，
/// 没有编辑过的选择器沿用归档内的目标，不能拿物理位置重绑。
fn preserve_sites(
    base: &Release,
    logical: &[(String, File)],
    previous: Option<usize>,
    sources: &[SourceFile],
    file: &mut File,
    incoming: &mut BTreeSet<faux::core::Id>,
) -> Result<(), String> {
    use ast::{DeclKind::Patch, Site};
    if !file.decls.iter().any(
        |d| matches!(&d.kind, Patch(p) if matches!(p.site, Site::Node{..} | Site::Position(_))),
    ) {
        return Ok(());
    }
    let mut originals = BTreeMap::new();
    let text;
    if let Some(at) = previous {
        text = arranged(&base.original(at, &sources[at])?, &base.added_functions(at))?;
        for (a, b) in logical[at].1.decls.iter().zip(&text.0.decls) {
            if let (Patch(logical), Patch(physical)) = (&a.kind, &b.kind) {
                originals.insert(&physical.name, (logical, physical));
            }
        }
    }
    for decl in &mut file.decls {
        if let Patch(patch) = &mut decl.kind
            && matches!(patch.site, Site::Node { .. } | Site::Position(_))
        {
            if let Some((logical, physical)) = originals.get(&patch.name)
                && (patch.target == physical.target || patch.target == logical.target)
                && json!(patch.site) == json!(physical.site)
            {
                patch.site = logical.site.clone();
            } else {
                incoming.insert(faux::core::Id::named(
                    file.module.join("."),
                    patch.name.clone(),
                ));
            }
        }
    }
    Ok(())
}

/// 未改动的原文复用已核对过的语法，保留历次修订赋予的位置号。
/// 逻辑来源路径不随物理文件移动。相同的物理路径本身也不保证同源。
fn read<'a>(
    base: &'a Release,
    old_files: &[SourceFile],
    files: &[Input],
    moves: &BTreeMap<String, String>,
) -> Result<Vec<Cow<'a, File>>, String> {
    let before = old_files
        .iter()
        .enumerate()
        .map(|(i, source)| (source.path.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let paths = files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<BTreeSet<_>>();
    if before.len() != base.syntax().len()
        || before.len() != old_files.len()
        || paths.len() != files.len()
    {
        return Err("工程文件路径重复或基础清单与模块不对应".into());
    }
    let mut from = BTreeMap::new();
    for (old, new) in moves {
        let Some(&index) = before.get(old.as_str()) else {
            return Err(format!("找不到原文件：{old}"));
        };
        if !paths.contains(new.as_str()) || from.insert(new.as_str(), index).is_some() {
            return Err(format!("移动目标不存在或对应多个原文件：{new}"));
        }
    }
    let mut result = Vec::with_capacity(files.len());
    let mut modules = BTreeMap::new();
    for source in files {
        let path = source.path.as_str();
        let previous = from.get(path).or_else(|| before.get(path));
        let file = if let Some(&index) = previous.filter(|&&i| old_files[i].text == source.text) {
            Cow::Borrowed(&base.syntax()[index].1)
        } else {
            Cow::Owned(source.raw.0.clone())
        };
        let name = file.module.join(".");
        if let Some(first) = modules.insert(name.clone(), path) {
            return Err(format!("模块 {name} 的文件对应不唯一：{first}、{path}"));
        }
        result.push(file);
    }
    // 明确的文件移动不能与已核对的模块对应矛盾。一次同时改模块名和
    // 路径，旧名消失且新名未被占用时按一撤一增处理，不假定同源。
    for (index, old) in base.modules().iter().enumerate() {
        if let Some(&path) = modules.get(&old.pkg)
            && (from.get(path).is_some_and(|&i| i != index)
                || moves
                    .get(&old_files[index].path)
                    .is_some_and(|new| new != path))
        {
            return Err(format!(
                "文件移动与模块 {} 的唯一对应冲突：{} → {path}",
                old.pkg, old_files[index].path
            ));
        }
    }
    Ok(result)
}

// 结构化修订可在 revise 内附上 targets。源码草稿中的 revise 由文件产生，
// 作者实际追加的是 retarget。它会把缩写的目标补成限定名，所以必须用同一
// 操作检查建议并计算候选的程序版本、工程修订和字节区间。
fn choice(batch: &Value, generated: usize) -> Value {
    let mut proposed = batch.as_array().unwrap().clone();
    let mut moves = vec![];
    for edit in &mut proposed[..generated] {
        if let Some(Value::Object(targets)) = edit.as_object_mut().unwrap().remove("targets") {
            for (clause, key) in targets {
                moves.push(json!({"retarget":clause,"target":edit["revise"],"key":key}));
            }
        }
    }
    proposed.extend(moves);
    Value::Array(proposed)
}

// 沿用旧语法的声明仍带引入时的行列，前面插入别的声明后与草稿对不上。失败时把
// 草稿本身整份编译一次。没有附加编辑时草稿自身的诊断就是失败的原因，有附加编辑时
// 只在内容逐条相同时改用草稿中的位置。失败与编译无关时保留原来的说明。沿用的行列选择器
// 要先换到草稿中的同一处，换不了时草稿自身的诊断可能只是选择器错位，也按内容核对。
fn located(
    base: &Release,
    files: &[Input],
    hosts: usize,
    fresh: &BTreeSet<faux::core::Id>,
    complete: bool,
    error: String,
) -> String {
    let raw = files
        .iter()
        .map(|file| (file.path.clone(), file.raw.0.clone()))
        .collect();
    let Ok((mut raw, _)) = dependencies::initial(raw, hosts) else {
        return error;
    };
    let complete = sites::settle(base, &mut raw, fresh).is_ok() && complete;
    let Err(found) = faux::emit_release_bindings(raw) else {
        return error;
    };
    let found = found.join("\n");
    fn messages(text: &str) -> Vec<&str> {
        let mut lines = text
            .lines()
            .map(|line| line.split_once(": ").map_or(line, |(_, message)| message))
            .collect::<Vec<_>>();
        lines.sort_unstable();
        lines
    }
    if complete || messages(&found) == messages(&error) {
        found
    } else {
        error
    }
}

pub(super) fn derive(
    base: &Release,
    old_files: &[SourceFile],
    files: &[SourceFile],
    moves: &BTreeMap<String, String>,
    extra: &Value,
    revision: &str,
) -> Result<Release, String> {
    derive_inputs(
        base,
        old_files,
        &base.inputs(files)?,
        moves,
        extra,
        revision,
    )
}

pub(super) fn derive_inputs(
    base: &Release,
    old_files: &[SourceFile],
    files: &[Input],
    moves: &BTreeMap<String, String>,
    extra: &Value,
    revision: &str,
) -> Result<Release, String> {
    let hosts = files.iter().take_while(|file| !file.is_mod).count();
    if hosts == 0 || files[hosts..].iter().any(|file| !file.is_mod) {
        return Err("先给出基础模块，再按顺序给出扩展".into());
    }
    let incoming = read(base, old_files, files, moves)?;
    let mut old = base
        .modules()
        .iter()
        .enumerate()
        .map(|(i, module)| (module.pkg.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let extra = extra.as_array().ok_or("额外变更需要操作数组")?;
    // 明确撤销但清单中仍有同名模块，即使原文完全相同也要重新引入。
    let removed = extra
        .iter()
        .filter_map(|op| op.get("remove")?.as_str())
        .collect::<BTreeSet<_>>();
    // 改名先于其他修订确定。引用按基础版的绑定换名，再与草稿逐条比较，其余变化仍是
    // 普通修订，没有跟着改的引用会因此报告。
    let mut renames = Renames::new();
    for file in &incoming {
        if let Some(&at) = old.get(file.module.join(".").as_str())
            && !removed.contains(base.modules()[at].pkg.as_str())
        {
            renames.extend(base.written_renames(at, file)?);
        }
    }
    let mut edits = renames
        .iter()
        .map(|(old, new)| json!({"rename":key(old),"to":key(new)}))
        .collect::<Vec<_>>();
    let plan = base.rename_plan(renames)?;
    let mut renamed = Cow::Borrowed(base.syntax());
    if let Some(plan) = &plan {
        plan.apply(renamed.to_mut())?;
    }
    let touched = plan.as_ref().map(|plan| plan.packages()).unwrap_or_default();
    let mut order = vec![];
    let mut layout = hosts != base.hosts();
    let mut fresh = BTreeSet::new();
    let mut functions = BTreeMap::new();
    let mut fields = BTreeMap::new();
    let mut views = Vec::with_capacity(files.len());
    for (source, mut file) in files.iter().zip(incoming) {
        let name = file.module.join(".");
        let previous = old.remove(name.as_str());
        layout |= previous != Some(order.len());
        order.push(name.clone());
        let reintroduced = removed.contains(name.as_str());
        if reintroduced {
            file = Cow::Owned(source.raw.0.clone());
        }
        let prior = fresh.len();
        if let Cow::Owned(parsed) = &mut file {
            preserve_sites(
                base,
                &renamed,
                previous.filter(|_| !reintroduced),
                old_files,
                parsed,
                &mut fresh,
            )?;
        }
        if let Some(i) = previous
            && !reintroduced
        {
            // 作者改写的物理号可能正好等于归档的旧逻辑号。这种修改仍需检查。
            if fresh.len() == prior {
                if matches!(file, Cow::Borrowed(_)) && !touched.contains(&name) {
                    views.push(source.clone().arrange(base.added_functions(i))?);
                    continue;
                }
                let current = &renamed[i].1;
                let added = match &plan {
                    Some(plan) => plan.arrangement(base, i),
                    None => base.added_functions(i),
                };
                if let Some(draft) = bodies::align(base, i, current, added, &file)? {
                    let same = equivalent(current, &draft.file);
                    let revisions = if same {
                        Some(vec![])
                    } else {
                        bodies::edits(base, i, current, &draft.file)?
                    };
                    if let Some(revisions) = revisions {
                        edits.extend(revisions);
                        views.push(source.clone().arrange(draft.added)?);
                        if !draft.fields.is_empty() {
                            layout = true;
                            fields.insert(name.clone(), draft.fields);
                        }
                        if !draft.functions.is_empty() {
                            layout = true;
                            functions.insert(name, draft.functions);
                        }
                        continue;
                    }
                }
            }
            // 模块重新引入后，写明的旧名无从对应，不能只丢下这层关系。
            if let Some(edit) = edits.iter().find(|edit| {
                let old = edit["rename"].as_str();
                old.is_some_and(|old| old.strip_prefix(&name).is_some_and(|rest| rest.starts_with("::")))
            }) {
                return Err(format!(
                    "{} 改名为 {} 的同时还改了 {name} 的声明结构，请分开修改",
                    edit["rename"].as_str().unwrap_or_default(),
                    edit["to"].as_str().unwrap_or_default()
                ));
            }
            edits.push(json!({"remove":name}));
        }
        views.push(source.clone().arrange(Added::default())?);
        // compose 在附带工程时把基础修订记入引入路径。只用定义和
        // 单独提供的源码清单进行核对时，也要按同一规则确定新来源。
        let path = if base.project_revision().is_some() {
            source.path.clone()
        } else {
            format!("project/{revision}/{}", source.path)
        };
        edits.push(json!({"module":file.as_ref(),"path":path}));
        layout = true;
    }
    for name in old.into_keys() {
        if !removed.contains(name) {
            edits.push(json!({"remove":name}));
        }
    }
    // 声明的删除从原文得出。另行列出时只作确认，原文仍写着它就不能同时删除。
    let (withdrawn, extra): (Vec<_>, Vec<_>) = extra
        .iter()
        .partition(|op| op["remove"].as_str().is_some_and(|name| name.contains("::")));
    if let Some(op) = withdrawn.into_iter().find(|op| !edits.contains(op)) {
        let name = op["remove"].as_str().unwrap_or_default();
        return Err(format!("{name} 没有从草稿中单独删去"));
    }
    let generated = edits.len();
    edits.extend(extra.iter().map(|op| (*op).clone()));
    if edits.is_empty() && !layout {
        return Ok(base.clone());
    }
    let edits = Value::Array(edits);
    let written = fresh.clone();
    let draft = Draft {
        order: &order,
        hosts,
        changed: layout,
        files: views,
        fresh,
        functions,
        fields,
    };
    let apply = |batch: &Value| {
        let pinned = base.pinned_edits(batch)?;
        base.apply_edits_with_layout(&pinned, Some(&draft))
    };
    apply(&edits).map_err(|error| {
        let error = located(base, files, hosts, &written, extra.is_empty(), error);
        // 候选位置也必须落在本次草稿上。沿用旧工程写回会丢失移动、
        // 注释和缩进，还可能把旧的字节区间作为作者的选择交回。
        let verify = |batch: &Value| {
            let proposed = choice(batch, generated);
            let next = apply(&proposed)?;
            if base.project_revision().is_some() {
                base.reconcile(next, files, &proposed, true)
            } else {
                Ok(next)
            }
        };
        let uses = base.pinned_edits(&edits);
        let uses = uses.map(|edits| base.pending_uses(&edits, Some(&draft))).unwrap_or_default();
        base.conflict_report(&edits, error, Some(&verify), &draft.functions, &uses)
            .to_string()
    })
}
