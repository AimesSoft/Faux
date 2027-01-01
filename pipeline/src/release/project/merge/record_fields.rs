//! 已有类型的字段可以在两侧分别增删，各有引入身份。文字相同不能说明是同一个字段，
//! 对它的修改只能属于草稿原来看到的那一个。新写的引用随函数和类型一起按原文核对，
//! 表单声明写下的字段没有语法节点，在这里另查。
use super::*;
use revision::written_fields;
use serde_json::Value;

pub(super) fn check(base: &Side<'_>, other: &Side<'_>, edits: &Side<'_>) -> Result<(), String> {
    check_withdrawn(base, other, edits)?;
    // 草稿新增的同名方法会占用字段原来的地址，一律用草稿中的写法。
    let replaced = |from: &Release, name: String| {
        super::replaced(from, &name, base, other, edits).then(|| {
            let shown = from.reported_address(edits.release, name.clone());
            (shown, difference(from, &name, other))
        })
    };
    let sides = [base.release, edits.release].into_iter();
    let replaced = sides
        .flat_map(|from| from.fields().into_keys().map(move |name| (from, name)))
        .filter_map(|(from, name)| replaced(from, name))
        .collect::<BTreeMap<_, _>>();
    if replaced.is_empty() {
        return Ok(());
    }
    // 默认值的内部常量和其中的匿名函数都归写下它们的字段。
    for name in base.release.changed_revisions(edits.release)?.keys() {
        let mut sides = [edits, base].into_iter();
        let side = sides.find(|side| side.release.definition_origin(name).is_some());
        let field = match (batch::target(name), side) {
            (Ok(id), Some(side)) => side.release.written_target(&id),
            _ => name.clone(),
        };
        if let Some(why) = replaced.get(&field) {
            let origin = side.and_then(|side| side.release.definition_origin(&field));
            let pkg = origin.and_then(|origin| origin["module"].as_str());
            return Err(format!(
                "{} 合并冲突：字段 {field} {why}，请确认修改",
                path(base, edits, pkg.unwrap_or_default(), &field)
            ));
        }
    }
    for form in edits.release.forms.declarations.keys() {
        let fields = edits.release.form_fields(form);
        let known = base.release.form_fields(form).into_iter();
        let known = known.map(|field| base.release.reported_address(edits.release, field));
        if known.eq(fields.iter().cloned()) {
            continue;
        }
        let mut fields = fields.iter();
        if let Some((field, why)) = fields.find_map(|field| Some((field, replaced.get(field)?))) {
            return Err(format!(
                "{} 合并冲突：表单 {} 引用的字段 {field} {why}，请确认绑定",
                path(base, edits, &form.pkg, &form.pkg),
                key(form)
            ));
        }
    }
    Ok(())
}

// 两侧都不再保留同一个旧字段时，旧值的去处也要相同。只看新字段发现不了一侧改名、另一侧撤下。
fn check_withdrawn(base: &Side<'_>, other: &Side<'_>, edits: &Side<'_>) -> Result<(), String> {
    let renamed = [other, edits].map(|side| side.release.renamed_fields());
    if renamed.iter().all(BTreeMap::is_empty) {
        return Ok(());
    }
    for name in base.release.fields().into_keys() {
        let kept = [other, edits].iter().any(|side| {
            let now = base.release.address_in(side.release, &name);
            now.is_some_and(|now| side.release.definition_origin(&now).is_some())
        });
        let Some(source) = base.release.field_source(&name)?.filter(|_| !kept) else {
            continue;
        };
        let [there, here] = [0, 1].map(|at| renamed[at].get(&source));
        if there != here {
            let describe = |to: Option<&String>| match to {
                Some(to) => format!("改名为 {to}"),
                None => "撤下".into(),
            };
            let origin = base.release.definition_origin(&name);
            let pkg = origin.and_then(|origin| origin["module"].as_str());
            return Err(format!(
                "{} 合并冲突：字段 {name} 在另一侧{}，草稿中{}，请确认旧值的去处",
                path(base, edits, pkg.unwrap_or_default(), &name),
                describe(there),
                describe(here)
            ));
        }
    }
    Ok(())
}

// 列表中每一项的名字：构造和 `with` 的字段、具名实参。有一项没有名字或重名时不按名字对应。
fn labels(items: &[Value]) -> Option<Vec<&str>> {
    fn label(item: &Value) -> Option<&str> {
        match item {
            Value::Array(pair) => pair.first()?.as_str(),
            item => item["label"].as_str(),
        }
    }
    let found = items.iter().map(label).collect::<Option<Vec<_>>>()?;
    (found.iter().collect::<BTreeSet<_>>().len() == found.len()).then_some(found)
}

// 语法结构上的三方合并。同一个节点的不同部分可以由两侧分别改动，具名的项按名字对应，其他
// 列表要求两侧改的是不同的项，否则可能只是换了先后。得不出唯一结果时返回 None。
fn combined(old: &Value, left: &Value, right: &Value) -> Option<Value> {
    if left == old || left == right {
        return Some(right.clone());
    }
    if right == old {
        return Some(left.clone());
    }
    match (old, left, right) {
        (Value::Object(old), Value::Object(left), Value::Object(right))
            if old.keys().eq(left.keys()) && old.keys().eq(right.keys()) =>
        {
            let items = old.iter().map(|(key, old)| {
                Some((key.clone(), combined(old, &left[key], &right[key])?))
            });
            items.collect::<Option<_>>().map(Value::Object)
        }
        (Value::Array(old), Value::Array(left), Value::Array(right)) => {
            // 一项具名的字段写作名字和表达式。
            if let ([name, old], [a, left], [b, right]) = (&old[..], &left[..], &right[..])
                && name.is_string()
                && name == a
                && name == b
            {
                let value = combined(old, left, right)?;
                return Some(Value::Array(vec![name.clone(), value]));
            }
            let names = [old, left, right].map(|items| labels(items));
            let items = if let [Some(a), Some(b), Some(c)] = &names {
                // 名字的增减和先后只能由一侧决定。
                let order = if a == b { c } else if a == c { b } else { return None };
                let sides = [(old, a), (left, b), (right, c)];
                let item = |name: &str| {
                    sides.map(|(items, names)| {
                        names.iter().position(|other| *other == name).map(|at| &items[at])
                    })
                };
                // 一侧去掉的项，另一侧不能改过。
                let mut dropped = a.iter().filter(|name| !order.contains(name));
                if dropped.any(|name| {
                    let [old, left, right] = item(name);
                    left.or(right) != old
                }) {
                    return None;
                }
                let merged = order.iter().map(|name| match item(name) {
                    [Some(old), Some(left), Some(right)] => combined(old, left, right),
                    [None, left, right] => left.xor(right).cloned(),
                    _ => None,
                });
                merged.collect::<Option<Vec<_>>>()
            } else if old.len() == left.len() && old.len() == right.len() {
                let items = old.iter().zip(left.iter().zip(right));
                let items = items.map(|(old, (left, right))| match (left == old, right == old) {
                    (true, _) => Some(right.clone()),
                    (_, true) => Some(left.clone()),
                    _ => (left == right).then(|| left.clone()),
                });
                items.collect()
            } else {
                None
            };
            items.map(Value::Array)
        }
        _ => None,
    }
}

/// 按字节合并不知道字段的边界。一侧换了次序、另一侧改了其中一行时，合并结果可能拼出双方都
/// 没有写过的字段，例如把改名接到相邻的字段上。每个字段都要与三方比较的结果一致。双方都改过
/// 同一个字段时按语法结构合并，得不出唯一结果就要求确认。
///
/// 依次给出基础版、当前版、草稿和合并结果。拼错的原文不一定能派生，因此直接比较语法。派生时补入
/// 的标准库不在这些文件里。
pub(super) fn check_merged(files: [&[SourceFile]; 4]) -> Result<(), String> {
    // 语法错误由后面的派生报告。
    let parsed = files.into_iter().map(faux::parse_sources).collect::<Result<Vec<_>, _>>();
    let Ok(parsed) = parsed else {
        return Ok(());
    };
    let [original, now, draft, result] = [0, 1, 2, 3].map(|at| written_fields(&parsed[at]));
    let names = [&original, &now, &draft, &result].map(|fields| fields.keys());
    for name in names.into_iter().flatten().collect::<BTreeSet<_>>() {
        let [old, left, right, written] =
            [&original, &now, &draft, &result].map(|fields| fields.get(name));
        let (module, owner, field) = name;
        let agrees = match (old, left, right) {
            _ if right == old || left == right => written == left,
            _ if left == old => written == right,
            (Some(old), Some(left), Some(right)) => {
                combined(old, left, right).is_some_and(|expected| written == Some(&expected))
            }
            // 各自加入的同名字段和撤下另一侧改过的字段已在前面报告。
            _ => false,
        };
        if !agrees {
            let file = parsed[3].iter().find(|(_, file)| file.module.join(".") == *module);
            return Err(format!(
                "{} 合并冲突：两侧都改动了 {module} 的 {owner}.{field} 附近的字段，按位置合并的\
                 结果与双方写下的不同，请确认字段的次序、改名和默认值",
                file.map_or(module, |(path, _)| path)
            ));
        }
    }
    Ok(())
}

fn path(base: &Side<'_>, edits: &Side<'_>, pkg: &str, missing: &str) -> String {
    let file = edits.files.get(pkg).or_else(|| base.files.get(pkg));
    file.map_or(missing, |file| file.path.as_str()).to_owned()
}
