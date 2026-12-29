//! 三方比较只生成候选文件。声明、使用位置和版本仍由工程派生流程核对。
use faux::SourceFile;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub(super) fn merge(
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
        Ok(Self {
            text,
            tokens,
            offsets,
        })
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
    diff(&base.tokens, &other.tokens, 0, 0, &mut |a, b| {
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

fn combine(base: &str, mut left: &[Edit<'_>], mut right: &[Edit<'_>]) -> Result<String, String> {
    let mut text = String::new();
    let mut at = 0;
    while !left.is_empty() || !right.is_empty() {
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
        text.push_str(&base[at..next.span.start]);
        text.push_str(next.replacement);
        at = next.span.end;
    }
    text.push_str(&base[at..]);
    Ok(text)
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
    let left = edits(&old, &a, false);
    let right = edits(&old, &b, false);
    let candidate = combine(base, &left, &right)?;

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
            is_mod: path != "main.fx",
        }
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
        let input = |n| [file("rule.fx", &format!("// 中\r\nx*{n}"))];
        let (old, a, b) = (input(12), input(13), input(42));
        let error = merge(&old, &a, &b).unwrap_err();
        for part in ["rule.fx", "10..12", "13", "42"] {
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
        let a = file("main.fx", "module main : sim");
        let b = file("one.fx", "fn f(){}");
        let c = file("two.fx", "fn g(){}");
        let old = [a.clone(), b.clone()];
        let left = [a.clone()];
        let right = [a.clone(), b.clone(), c.clone()];
        assert_eq!(merge(&old, &left, &right).unwrap(), [a.clone(), c.clone()]);
        let updated = file("one.fx", "fn f(){ g() }");
        let changed = [a.clone(), updated.clone()];
        let err = merge(&old, &left, &changed).unwrap_err();
        assert!(
            err.contains("one.fx") && err.contains("缺失") && err.contains("g()"),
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
                .map(|c| file(&format!("{c}.fx"), ""))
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
            assert!(err.contains("顺序") && err.contains("a.fx"), "{err}");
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
