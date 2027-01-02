//! 后来加入的函数、方法和类型在定义图中排在本模块原有声明之后，原文里可以写在任意顶层
//! 位置。删除的声明在定义图中留有空位，原文里没有对应。编译器用声明下标给扩展字段
//! 的默认值、变体回退和未命名的实现取名，因此不能按原文位置插入或收紧。比较、定位和
//! 写回之前，先把重读的语法与区间一起排成定义图的次序。只移动已记录的追加声明，其余
//! 声明换序仍视为结构变化。
use super::*;
use ast::{Decl, DeclKind, File};
use faux::SourceRanges;

/// 定义图与原文次序不同的部分。
#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::release) struct Added {
    /// 追加的函数和类型在定义图中的下标和名字，按下标从小到大。
    pub(in crate::release) functions: Vec<(usize, String)>,
    /// 空位在定义图中的下标，以及排在它前面的声明形式应用数。
    pub(in crate::release) removed: Vec<(usize, usize)>,
    /// 改过名的声明的下标。引入记录已写明它的旧名，原文里的 `was` 只是说明，去留都
    /// 不改变定义。
    pub(in crate::release) renamed: BTreeSet<usize>,
}

impl Added {
    pub(super) fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.removed.is_empty() && self.renamed.is_empty()
    }
}

/// 逐项给出定义图次序对应的原文声明下标，空位没有对应。
pub(super) fn order(file: &File, added: &Added) -> Check<Vec<Option<usize>>> {
    let names = added
        .functions
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<BTreeSet<_>>();
    let mut found = BTreeMap::new();
    let mut order = Vec::with_capacity(file.decls.len());
    for (at, decl) in file.decls.iter().enumerate() {
        match revision::plain_declaration(decl).filter(|name| names.contains(name.as_str())) {
            Some(name) => {
                if found.insert(name.clone(), at).is_some() {
                    return Err(format!("声明重复：{name}"));
                }
            }
            None => order.push(Some(at)),
        }
    }
    let mut slots = added
        .removed
        .iter()
        .map(|(at, _)| (*at, None))
        .collect::<Vec<_>>();
    for (at, name) in &added.functions {
        let source = found
            .remove(name.as_str())
            .ok_or_else(|| format!("原文缺少声明 {name}"))?;
        slots.push((*at, Some(source)));
    }
    slots.sort_unstable();
    for (at, source) in slots {
        if at > order.len() {
            return Err("追加或删除的位置超出原文声明".into());
        }
        order.insert(at, source);
    }
    Ok(order)
}

/// 应用登记在它后面那条声明的下标上。追加的声明都排在原有应用之后，不计入。应用与
/// 空位相邻时，原文看不出谁在前，按记录的应用数确定。
pub(super) fn declarations(file: &File, order: &[Option<usize>], added: &Added) -> File {
    let mut result = file.clone();
    let mut slots = std::mem::take(&mut result.decls)
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>();
    result.decls = order
        .iter()
        .map(|at| at.map_or_else(syntax::removed, |at| slots[at].take().unwrap()))
        .collect();
    let moved = added
        .functions
        .iter()
        .filter_map(|(at, _)| order[*at])
        .collect::<BTreeSet<_>>();
    for (index, (at, _)) in result.applications.iter_mut().enumerate() {
        let gaps = added.removed.iter().filter(|(_, before)| *before <= index);
        *at = *at - moved.range(..*at).count() + gaps.count();
    }
    for &at in &added.renamed {
        if let Some(decl) = result.decls.get_mut(at) {
            decl.was = None;
        }
    }
    unnamed(&mut result.decls, order);
    result
}

/// 去掉空位的同一份语法，供复制到别的程序。那里没有删除记录，未命名的实现改按新的
/// 下标取名。
pub(in crate::release) fn compact(file: &File) -> File {
    let removed = |decl: &Decl| matches!(decl.kind, DeclKind::Removed);
    let order = (0..file.decls.len())
        .filter(|&at| !removed(&file.decls[at]))
        .map(Some)
        .collect::<Vec<_>>();
    let mut result = declarations(file, &order, &Added::default());
    for (at, _) in &mut result.applications {
        *at -= file.decls[..*at]
            .iter()
            .filter(|decl| removed(decl))
            .count();
    }
    result
}

// 省略 as 的实现按声明下标取名，方法名以它开头。
fn unnamed(decls: &mut [Decl], order: &[Option<usize>]) {
    let mut names = BTreeMap::new();
    for (index, (decl, source)) in decls.iter_mut().zip(order).enumerate() {
        if let DeclKind::Impl { name, methods, .. } = &mut decl.kind
            && let Some(source) = source
            && index != *source
            && *name == format!("$impl.{source}")
        {
            let next = format!("$impl.{index}");
            for (method, symbol) in methods {
                *symbol = format!("{next}.{method}");
            }
            names.insert(std::mem::replace(name, next.clone()), next);
        }
    }
    for decl in decls {
        if let DeclKind::Routine(routine) = &mut decl.kind
            && let Some(owner) = &mut routine.implementation
            && let Some(next) = names.get(owner.as_str())
        {
            if let [symbol] = routine.name.as_mut_slice()
                && let Some(method) = symbol.strip_prefix(owner.as_str())
            {
                *symbol = format!("{next}{method}");
            }
            owner.clone_from(next);
        }
    }
}

fn ranges(source: &SourceRanges, order: &[Option<usize>]) -> SourceRanges {
    fn keyed<T: Clone>(items: &BTreeMap<usize, T>, order: &[Option<usize>]) -> BTreeMap<usize, T> {
        order
            .iter()
            .enumerate()
            .filter_map(|(index, at)| Some((index, items.get(at.as_ref()?)?.clone())))
            .collect()
    }
    let mut result = source.clone();
    result.decls = order
        .iter()
        .map(|at| at.map_or(0..0, |at| source.decls[at].clone()))
        .collect();
    result.members = keyed(&source.members, order);
    result.initializers = keyed(&source.initializers, order);
    result.advice = keyed(&source.advice, order);
    result.orders = keyed(&source.orders, order);
    result.patch_conditions = keyed(&source.patch_conditions, order);
    result.patch_targets = keyed(&source.patch_targets, order);
    result.patch_sites = keyed(&source.patch_sites, order);
    result
}

pub(super) fn arranged(parsed: &Parsed, added: &Added) -> Check<Parsed> {
    if added.is_empty() {
        return Ok(parsed.clone());
    }
    let (file, spans) = parsed.as_ref();
    let order = order(file, added)?;
    if spans.decls.len() != file.decls.len() {
        return Err("源码区间与声明不对应".into());
    }
    Ok(Arc::new((
        declarations(file, &order, added),
        ranges(spans, &order),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Parsed {
        input::parse("m.fox", text).unwrap()
    }

    fn appended(functions: Vec<(usize, String)>) -> Added {
        Added {
            functions,
            ..Added::default()
        }
    }

    fn json_of(value: impl Serialize) -> Value {
        serde_json::to_value(value).unwrap()
    }

    // 逐字比较整理前后的声明原文，下标取自未含新函数的同一份文件。
    #[test]
    fn functions_written_between_other_declarations_do_not_renumber_them() {
        let pieces = [
            "struct Row { n:i32=1 }",
            "impl Show for Row { fn show(self)->i32 { self.n } }",
            "extend Row { margin:i32=2 }",
            "row first count 3",
            "patch pair when true on m.old { order after m.other\n map(v) { v }, map(v) { v } }",
            "var total:i32=4",
        ];
        let helpers = ["fn one()->i32 { 1 }", "fn Row.two(self:Row)->i32 { 2 }"];
        let base = parse(&format!("module m : sim\n{}", pieces.join("\n")));
        let count = base.0.decls.len();
        let added = appended(vec![
            (count, "one".to_owned()),
            (count + 1, "Row.two".to_owned()),
        ]);
        for first in 0..=pieces.len() {
            for second in 0..=pieces.len() {
                let mut lines = pieces.to_vec();
                lines.insert(first, helpers[0]);
                lines.insert(second, helpers[1]);
                let text = format!("module m : sim\n{}", lines.join("\n"));
                let view = arranged(&parse(&text), &added).unwrap();
                let (file, spans) = view.as_ref();
                let mut existing = file.clone();
                existing.decls.truncate(count);
                assert!(equivalent(&base.0, &existing), "{text}");
                for (old, new) in base.1.decls.iter().zip(&spans.decls) {
                    let original = format!("module m : sim\n{}", pieces.join("\n"));
                    assert_eq!(original[old.clone()], text[new.clone()]);
                }
                for (span, helper) in spans.decls[count..].iter().zip(helpers) {
                    assert_eq!(&text[span.clone()], helper);
                }
                for (a, b) in [
                    (json_of(&base.1.members), json_of(&spans.members)),
                    (json_of(&base.1.advice), json_of(&spans.advice)),
                    (json_of(&base.1.orders), json_of(&spans.orders)),
                    (json_of(&base.1.initializers), json_of(&spans.initializers)),
                    (json_of(&base.1.patch_sites), json_of(&spans.patch_sites)),
                ] {
                    let keys =
                        |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
                    assert_eq!(keys(&a), keys(&b), "{text}");
                }
            }
        }
    }

    // 逐处删去一个函数，其余声明的下标、按下标取的名字和声明形式应用的位置都不变。
    #[test]
    fn a_removed_function_leaves_the_position_of_every_other_declaration() {
        let pieces = [
            "struct Row { n:i32=1 }",
            "impl Show for Row { fn show(self)->i32 { self.n } }",
            "row first count 3",
            "row second count 4",
            "extend Row { margin:i32=2 }",
            "impl Show for Row as other { fn show(self)->i32 { 9 } }",
        ];
        for at in 0..=pieces.len() {
            let mut lines = pieces.to_vec();
            lines.insert(at, "fn gone()->i32 { 1 }");
            let base = parse(&format!("module m : sim\n{}", lines.join("\n")));
            let index =
                base.0.decls.iter().position(|decl| {
                    revision::plain_function(decl).is_some_and(|name| name == "gone")
                });
            let index = index.unwrap();
            let applications = &base.0.applications;
            let before = applications.iter().filter(|(at, _)| *at <= index).count();
            let mut expected = base.0.clone();
            expected.decls[index] = syntax::removed();
            let helper = "fn late()->i32 { 2 }";
            for place in 0..=pieces.len() {
                let mut lines = pieces.to_vec();
                lines.insert(place, helper);
                let text = format!("module m : sim\n{}", lines.join("\n"));
                let count = base.0.decls.len();
                let added = Added {
                    functions: vec![(count, "late".into())],
                    removed: vec![(index, before)],
                    ..Added::default()
                };
                let view = arranged(&parse(&text), &added).unwrap();
                let (mut file, spans) = (view.0.clone(), &view.1);
                assert_eq!(&text[spans.decls[count].clone()], helper);
                file.decls.truncate(count);
                assert!(equivalent(&expected, &file), "{at} {place}");
            }
        }
    }

    #[test]
    fn a_missing_or_duplicated_function_is_not_guessed() {
        let added = appended(vec![(1, "one".to_owned())]);
        for text in [
            "module m : sim\nfn old()->i32 { 1 }",
            "module m : sim\nfn old()->i32 { 1 }\nfn one()->i32 { 1 }\nfn one()->i32 { 2 }",
            "module m : sim\nfn old()->i32 { 1 }\nextern fn one()->i32",
            "module m : sim\nfn old()->i32 { 1 }\nfn Row.one()->i32 { 1 }",
        ] {
            assert!(arranged(&parse(text), &added).is_err(), "{text}");
        }
        let early = appended(vec![(5, "one".to_owned())]);
        assert!(arranged(&parse("module m : sim\nfn one()->i32 { 1 }"), &early).is_err());
    }
}
