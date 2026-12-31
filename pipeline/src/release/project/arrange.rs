//! 后来加入的函数和方法在定义图中排在本模块原有声明之后，原文里可以写在任意顶层
//! 位置。编译器用声明下标给扩展字段的默认值、变体回退和未命名的实现取名，
//! 因此不能按原文位置插入。比较、定位和写回之前，先把重读的语法与区间一起
//! 排成定义图的次序。只移动已记录的函数，其余声明换序仍视为结构变化。
use super::*;
use ast::{Decl, DeclKind, File};
use faux::SourceRanges;

/// 追加的函数在定义图中的下标和名字，按下标从小到大。
pub(in crate::release) type Added = Vec<(usize, String)>;

/// 逐项给出定义图次序对应的原文声明下标。
pub(super) fn order(file: &File, added: &[(usize, String)]) -> Check<Vec<usize>> {
    let names = added
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<BTreeSet<_>>();
    let mut functions = BTreeMap::new();
    let mut order = Vec::with_capacity(file.decls.len());
    for (at, decl) in file.decls.iter().enumerate() {
        match revision::plain_function(decl).filter(|name| names.contains(name.as_str())) {
            Some(name) => {
                if functions.insert(name.clone(), at).is_some() {
                    return Err(format!("函数声明重复：{name}"));
                }
            }
            None => order.push(at),
        }
    }
    for (at, name) in added {
        let source = functions
            .remove(name.as_str())
            .ok_or_else(|| format!("原文缺少函数 {name}"))?;
        if *at > order.len() {
            return Err(format!("函数 {name} 的位置超出原文声明"));
        }
        order.insert(*at, source);
    }
    Ok(order)
}

/// 应用登记在它后面那条声明的下标上。追加的函数都排在原有应用之后，不计入。
pub(super) fn declarations(file: &File, order: &[usize], added: &[(usize, String)]) -> File {
    let mut result = file.clone();
    let mut slots = std::mem::take(&mut result.decls)
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>();
    result.decls = order.iter().map(|&at| slots[at].take().unwrap()).collect();
    let moved = added
        .iter()
        .map(|(at, _)| order[*at])
        .collect::<BTreeSet<_>>();
    for (at, _) in &mut result.applications {
        *at -= moved.range(..*at).count();
    }
    unnamed(&mut result.decls, order);
    result
}

// 省略 as 的实现按声明下标取名，方法名以它开头。
fn unnamed(decls: &mut [Decl], order: &[usize]) {
    let mut names = BTreeMap::new();
    for (index, (decl, source)) in decls.iter_mut().zip(order).enumerate() {
        if let DeclKind::Impl { name, methods, .. } = &mut decl.kind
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

fn ranges(source: &SourceRanges, order: &[usize]) -> SourceRanges {
    fn keyed<T: Clone>(items: &BTreeMap<usize, T>, order: &[usize]) -> BTreeMap<usize, T> {
        order
            .iter()
            .enumerate()
            .filter_map(|(index, at)| Some((index, items.get(at)?.clone())))
            .collect()
    }
    let mut result = source.clone();
    result.decls = order.iter().map(|&at| source.decls[at].clone()).collect();
    result.members = keyed(&source.members, order);
    result.initializers = keyed(&source.initializers, order);
    result.advice = keyed(&source.advice, order);
    result.orders = keyed(&source.orders, order);
    result.patch_conditions = keyed(&source.patch_conditions, order);
    result.patch_targets = keyed(&source.patch_targets, order);
    result.patch_sites = keyed(&source.patch_sites, order);
    result
}

pub(super) fn arranged(parsed: &Parsed, added: &[(usize, String)]) -> Check<Parsed> {
    if added.is_empty() {
        return Ok(parsed.clone());
    }
    let (file, spans) = parsed.as_ref();
    let order = order(file, added)?;
    if spans.decls.len() != order.len() {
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
        let added = vec![(count, "one".to_owned()), (count + 1, "Row.two".to_owned())];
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

    #[test]
    fn a_missing_or_duplicated_function_is_not_guessed() {
        let added = vec![(1, "one".to_owned())];
        for text in [
            "module m : sim\nfn old()->i32 { 1 }",
            "module m : sim\nfn old()->i32 { 1 }\nfn one()->i32 { 1 }\nfn one()->i32 { 2 }",
            "module m : sim\nfn old()->i32 { 1 }\nextern fn one()->i32",
            "module m : sim\nfn old()->i32 { 1 }\nfn Row.one()->i32 { 1 }",
        ] {
            assert!(arranged(&parse(text), &added).is_err(), "{text}");
        }
        let early = vec![(5, "one".to_owned())];
        assert!(arranged(&parse("module m : sim\nfn one()->i32 { 1 }"), &early).is_err());
    }
}
