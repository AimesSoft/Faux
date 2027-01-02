//! 仅把本次修订覆盖的语法写回原文件。区间一律从本次重读的原文取得。
//! 修订过的块和重新解析的文件可以使用不同的节点号，按树结构配对。
use super::{Added, Parsed, arranged, equivalent, merge, render};
use faux::SourceRanges;
use faux::ast::{Decl, DeclKind, Expr, ExprKind, File, NodeId, Path};
use faux::lexer::Pos;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::ops::Range;

type Check<T> = Result<T, String>;

#[cfg(test)]
fn revise(path: &str, source: &str, old: &File, new: &File) -> Check<String> {
    let parsed = faux::parse_with_ranges(source)?;
    if !equivalent(&parsed.0, old) {
        return Err("原文与基础定义不符，无法定位修订".into());
    }
    if equivalent(old, new) {
        return Ok(source.to_owned());
    }
    write(source, &parsed, new, &Added::default())
        .map(|(text, ..)| text)
        .map_err(|why| format!("{path}:{why}"))
}

pub(super) fn write(
    source: &str,
    (old, ranges): &(File, SourceRanges),
    new: &File,
    added: &Added,
) -> Check<(String, Parsed, Parsed)> {
    let mut plan = Plan {
        source,
        old,
        new,
        ranges,
        edits: vec![],
        index: 0,
        method: None,
    };
    plan.collect()?;
    let result = splice(source, &mut plan.edits)?;
    let raw = Parsed::new(faux::parse_with_ranges(&result)?);
    let reparsed = arranged(&raw, added)?;
    if !equivalent(&reparsed.0, new) {
        let locations = plan
            .edits
            .iter()
            .map(|edit| format!("{:?}", edit.range))
            .collect::<Vec<_>>()
            .join("、");
        let location = if locations.is_empty() {
            "模块头或声明顺序".to_owned()
        } else {
            format!("原文字节 {locations}")
        };
        return Err(format!("{location} 写回后重新解析的定义与候选不符"));
    }
    Ok((result, raw, reparsed))
}

struct Edit {
    range: Range<usize>,
    text: String,
}

fn would_join(left: &str, right: &str) -> bool {
    let (Some(a), Some(b)) = (left.chars().next_back(), right.chars().next()) else {
        return false;
    };
    let word = |c: char| c == '_' || c.is_alphanumeric();
    word(a) && word(b) || matches!((a, b), ('?', '?') | ('!', '=') | ('>', '>' | '='))
}

fn followed_by_else(mut rest: &str) -> bool {
    while let Some(comment) = rest.trim_start().strip_prefix("//") {
        let Some((_, tail)) = comment.split_once('\n') else {
            return false;
        };
        rest = tail;
    }
    rest.trim_start().starts_with("else")
}

fn splice(source: &str, edits: &mut [Edit]) -> Check<String> {
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    let mut last = None;
    for Edit { range, text } in edits.iter() {
        let Range { start, end } = *range;
        if start < cursor || last == Some(start) {
            return Err(format!("字节 {start} 处的编辑区间重叠"));
        }
        if source.get(range.clone()).is_none() {
            return Err(format!("无效的 UTF-8 字节区间 {start}..{end}"));
        }
        result.push_str(&source[cursor..start]);
        // 例如 return"abc" 改成返回变量时，不能让它与 return 合成一个标识符。
        if would_join(&result, text) {
            result.push(' ');
        }
        if text.contains('\n') {
            let line = source[..start]
                .rsplit_once('\n')
                .map_or(&source[..start], |(_, s)| s);
            let indentation = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            let newline = source[start..]
                .find('\n')
                .map(|i| start + i)
                .or_else(|| source[..start].rfind('\n'));
            let crlf = newline.is_some_and(|i| source[..i].ends_with('\r'));
            let separator = if crlf { "\r\n" } else { "\n" };
            result.push_str(&text.replace('\n', &format!("{separator}{indentation}")));
        } else {
            result.push_str(text);
        }
        if would_join(&result, &source[end..]) {
            result.push(' ');
        }
        last = Some(start);
        cursor = end;
    }
    result.push_str(&source[cursor..]);
    Ok(result)
}

// 函数头中可以分别改写的三段。
struct Head {
    /// 名字之后、左括号之前。没有泛型时为空区间。
    generics: Range<usize>,
    /// 左括号之后的空区间，只在原来没有形参时使用。
    params: Range<usize>,
    /// 右括号之后、函数体之前。
    tail: Range<usize>,
}

/// 删除一条声明时一起删去的原文：紧邻其上的 `///` 文档，独占整行时连同换行。前后
/// 都是空行时只留一处。其他注释不能确定属于谁，留在原处。
fn with_docs(source: &str, range: Range<usize>) -> Range<usize> {
    let line = source[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let end = source[range.end..]
        .find('\n')
        .map_or(source.len(), |at| range.end + at + 1);
    if !source[line..range.start].trim().is_empty() || !source[range.end..end].trim().is_empty() {
        return range;
    }
    let mut start = line;
    while let Some(text) = source[..start].strip_suffix('\n') {
        let line = text.rfind('\n').map_or(0, |at| at + 1);
        if !text[line..].trim_start().starts_with("///") {
            break;
        }
        start = line;
    }
    let blank = |text: &str| text.trim().is_empty();
    let above = source[..start].strip_suffix('\n').is_none_or(|text| {
        let line = text.rfind('\n').map_or(0, |at| at + 1);
        blank(&text[line..])
    });
    let below = source[end..].find('\n').map(|at| end + at + 1);
    match below {
        Some(next) if above && blank(&source[end..next]) => start..next,
        _ => start..end,
    }
}

struct Plan<'a> {
    source: &'a str,
    old: &'a File,
    new: &'a File,
    ranges: &'a SourceRanges,
    edits: Vec<Edit>,
    index: usize,
    // 正在比较的接口方法，它没有自己的声明下标。
    method: Option<Range<usize>>,
}

fn tree(item: impl Serialize) -> Check<Value> {
    serde_json::to_value(item).map_err(|e| e.to_string())
}

fn read<T: DeserializeOwned>(item: &Value) -> Check<T> {
    T::deserialize(item).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Normal,
    Nested,
    AfterElse,
}

impl Plan<'_> {
    fn edit(&mut self, range: Option<&Range<usize>>, text: Check<String>) -> Check<()> {
        let range = range.ok_or_else(|| format!("第 {} 项声明缺少原文区间", self.index + 1))?;
        let text = text.map_err(|why| format!("字节 {}..{}：{why}", range.start, range.end))?;
        self.edits.push(Edit {
            range: range.clone(),
            text,
        });
        Ok(())
    }

    fn collect(&mut self) -> Check<()> {
        // batch::apply 只在已有声明序列的两端增加补丁。整包重建由调用者使用新原文。
        let old = self.old;
        let new = self.new;
        let source = self.source;
        let added = new
            .decls
            .len()
            .checked_sub(old.decls.len())
            .ok_or("缺少原声明")?;
        let leading = if let (Some((from, _)), Some((to, _))) =
            (old.applications.first(), new.applications.first())
        {
            to.checked_sub(*from)
                .filter(|&i| i <= added)
                .ok_or("形式应用位置不符")?
        } else {
            new.decls
                .iter()
                .take(added)
                .take_while(|decl| {
                    matches!(&decl.kind, DeclKind::Patch(p) if !old.decls.iter()
                .any(|d| matches!(&d.kind, DeclKind::Patch(q) if q.name == p.name)))
                })
                .count()
        };
        let (before, rest) = new.decls.split_at(leading);
        let (existing, after) = rest.split_at(old.decls.len());
        let additions = |items: &[Decl]| -> Check<String> {
            let mut parts = vec![];
            for item in items {
                if !matches!(item.kind, DeclKind::Patch(_)) {
                    return Err("无法确定新增声明与原文的对应".into());
                }
                parts.push(render::decl(new, item)?);
            }
            Ok(parts.join("\n\n"))
        };
        if !before.is_empty() {
            let first = self
                .ranges
                .decls
                .first()
                .into_iter()
                .chain(self.ranges.applications.first())
                .map(|r| r.start)
                .min()
                .unwrap_or(source.len());
            let prefix = if first == source.len() && !source.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            self.edit(
                Some(&(first..first)),
                additions(before).map(|s| format!("{prefix}{s}\n\n")),
            )?;
        }
        if !after.is_empty() {
            let end = source.len();
            let suffix = if source.ends_with('\n') { "\n" } else { "" };
            self.edit(
                Some(&(end..end)),
                additions(after).map(|s| format!("\n{s}{suffix}")),
            )?;
        }
        if old.uses.len() != new.uses.len() {
            return Err("引入清单的条数发生变化，无法确定原文对应".into());
        }
        for (i, (a, b)) in old.uses.iter().zip(&new.uses).enumerate() {
            if a.path != b.path || tree(&a.names)? != tree(&b.names)? {
                self.edit(self.ranges.uses.get(i), Ok(render::import(b)))?;
            }
        }
        for (i, (a, b)) in old.decls.iter().zip(existing).enumerate() {
            self.index = i;
            if matches!(b.kind, DeclKind::Removed) && !matches!(a.kind, DeclKind::Removed) {
                let range = self.ranges.decls.get(i).ok_or("删除的声明缺少原文区间")?;
                let range = with_docs(source, range.clone());
                self.edit(Some(&range), Ok(String::new()))?;
                continue;
            }
            let mark = self.edits.len();
            let mut next = b.clone();
            if a.private != b.private {
                self.visibility(b.private)?;
                next.private = a.private;
            }
            if !self.visit(&tree(a)?, &tree(next)?, Context::Normal)? {
                self.edits.truncate(mark);
                self.edit(self.ranges.decls.get(i), render::decl(new, b))?;
            }
        }
        if old.applications.len() != new.applications.len() {
            return Err("形式应用数目发生变化，无法确定原文对应".into());
        }
        for (i, ((at, a), (next, b))) in old.applications.iter().zip(&new.applications).enumerate()
        {
            if *at + leading != *next {
                return Err(format!("形式应用 {} 的原文位置不符", a.form));
            }
            if !self.visit(&tree(a)?, &tree(b)?, Context::Normal)? {
                self.edit(self.ranges.applications.get(i), render::application(new, b))?;
            }
        }
        Ok(())
    }

    // 和 release::syntax 一样遍历 AST 线协议，含类型中的数组长度、模式和匿名函数。
    // false 表示该层没有足以独立写出的区间，由外层改写最近的完整语法节点。
    fn visit(&mut self, a: &Value, b: &Value, context: Context) -> Check<bool> {
        let mark = self.edits.len();
        let matched = match (a, b) {
            (Value::Array(xs), Value::Array(ys)) if xs.len() == ys.len() => {
                let mut ok = true;
                for (x, y) in xs.iter().zip(ys) {
                    if !self.visit(x, y, context)? {
                        ok = false;
                        break;
                    }
                }
                ok
            }
            (Value::Object(xs), Value::Object(ys)) if xs.keys().eq(ys.keys()) => {
                self.fields(a, b, context)?
            }
            _ => a == b,
        };
        if matched {
            return Ok(true);
        }
        self.edits.truncate(mark);
        self.replace(a, b, context)
    }

    // 只有确定替换这个节点后才物化整棵子树。递归遍历时不在每层栈上保留 AST。
    fn replace(&mut self, a: &Value, b: &Value, context: Context) -> Check<bool> {
        if b.is_null() {
            return Ok(false);
        }
        if let Some(id) = a.get("id") {
            let range = self.ranges.nodes.get(&read::<NodeId>(id)?);
            let text = if a.get("stmts").is_some() {
                render::block(self.new, &read(b)?)
            } else if a.get("kind").is_none() {
                return Ok(false);
            } else if a.get("label").is_some() {
                render::stmt(self.new, &read(b)?)
            } else {
                let text = self.expression(&read(b)?, context);
                // guard 末尾的条件可能由多层 if 组成。避免最后一个 if 吃掉 guard 的 else。
                // else if 之间不能插入括号，需扩大到整个 if 表达式。
                if let Ok(value) = &text
                    && value.ends_with('}')
                    && range.is_some_and(|r| followed_by_else(&self.source[r.end..]))
                {
                    if context == Context::AfterElse {
                        return Ok(false);
                    }
                    Ok(format!("({value})"))
                } else {
                    text
                }
            };
            self.edit(range, text)?;
        } else if a.get("mode").is_some() && a.get("binder").is_some() {
            let range = self.ranges.params.get(&read::<NodeId>(&a["binder"]["id"])?);
            self.edit(range, render::param(self.new, &read(b)?))?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn expression(&self, value: &Expr, context: Context) -> Check<String> {
        let text = render::expr(self.new, value)?;
        // 嵌入原有运算符、标签或后缀时，顶层输出的优先级可能不足。
        if context == Context::Nested
            && matches!(
                value.kind,
                ExprKind::Binary { .. }
                    | ExprKind::Define(_)
                    | ExprKind::Unary { .. }
                    | ExprKind::Labeled { .. }
            )
            || text.starts_with("optional")
            || text.starts_with("default")
        {
            return Ok(format!("({text})"));
        }
        Ok(text)
    }

    // 状态根的类型实参不在表达式子树里。要用各自文件内的编号取出后再配对。
    fn state_argument(&mut self, a: &Value, b: &Value) -> Check<bool> {
        let source = self.old.state_args.get(&read(&a["id"])?);
        let target = self.new.state_args.get(&read(&b["id"])?);
        match (source, target) {
            (None, None) => Ok(true),
            (Some(x), Some(y)) => self.visit(&tree(x)?, &tree(y)?, Context::Normal),
            _ => Ok(false),
        }
    }

    fn fields(&mut self, a: &Value, b: &Value, context: Context) -> Check<bool> {
        let is_expr = a.get("id").is_some() && a.get("kind").is_some() && a.get("label").is_none();
        if is_expr
            && (!self.old.state_args.is_empty() || !self.new.state_args.is_empty())
            && !self.state_argument(a, b)?
        {
            return Ok(false);
        }
        let context = if is_expr {
            Context::Nested
        } else if a.get("stmts").is_some() {
            Context::Normal
        } else {
            context
        };
        if a.get("flavor").is_some() && a.get("params").is_some() {
            return self.routine(a, b);
        }
        for (key, x) in a.as_object().unwrap() {
            let y = &b[key];
            match key.as_str() {
                "methods" if a.get("iface").is_none() => {
                    if !self.methods(x, y)? {
                        return Ok(false);
                    }
                }
                // Site::Position 和 Site::Node 中的位置与编号有语义。
                "pos" | "name_pos" | "id" => (),
                "linear" if x.is_null() == y.is_null() => (),
                // 调用的实参名与实参值各有自己的原文，改名不重排求值表达式。
                "label" if x != y && x.is_string() && y.is_string() && a.get("value").is_some() => {
                    let id = read::<NodeId>(&a["value"]["id"])?;
                    self.edit(self.ranges.argument_labels.get(&id), read(y))?;
                }
                "name" if a.get("base").is_some() && x != y => {
                    if !self.member_name(a, y)? {
                        return Ok(false);
                    }
                }
                "site" if x != y => self.selector(y)?,
                "target" if a.get("advice").is_some() && x != y => {
                    self.edit(
                        self.ranges.patch_targets.get(&self.index),
                        render::target(&read::<Path>(y)?),
                    )?;
                }
                "when" if x.is_null() != y.is_null() => self.condition(y)?,
                "value" if a.get("transient").is_some() && x.is_null() != y.is_null() => {
                    self.initializer(y)?;
                }
                "advice" | "variants" | "fields"
                    if a.get("flavor").is_some()
                        || a.get("variants").is_some()
                        || a.get("advice").is_some() =>
                {
                    if !self.members(key, x, y)? {
                        return Ok(false);
                    }
                }
                // 模式里的 (-1) 是单元素元组，负数字面量只能写成 -1。
                "Literal" => {
                    if !self.visit(x, y, Context::Normal)? {
                        return Ok(false);
                    }
                }
                "otherwise" => {
                    if !self.visit(x, y, Context::AfterElse)? {
                        return Ok(false);
                    }
                }
                _ if !self.visit(x, y, context)? => return Ok(false),
                _ => (),
            }
        }
        Ok(true)
    }

    // 改名只换声明上名字的最后一段，函数体和注释不动。
    fn function_name(&mut self, routine: &Value, value: &Value) -> Check<()> {
        let missing = "函数名缺少原文位置";
        let pos: Pos = read(&routine["name_pos"])?;
        let start = super::uses::offset(self.source, pos.line, pos.col).ok_or(missing)?;
        let old: Path = read(&routine["name"])?;
        let new: Path = read(value)?;
        let (Some(from), Some(to)) = (old.last(), new.last()) else {
            return Err(missing.into());
        };
        // 名字各段之间只有点。声明头里没有别的写法会先出现同样的段。
        let mut at = start;
        for part in &old[..old.len() - 1] {
            at += self.source[at..].find(part.as_str()).ok_or(missing)? + part.len();
        }
        at += self.source[at..].find(from.as_str()).ok_or(missing)?;
        self.edit(Some(&(at..at + from.len())), Ok(to.clone()))?;
        // 改回原名后，原文里的 `was 旧名` 已与现名相同，一并去掉。
        let begin = self.ranges.decls.get(self.index).ok_or(missing)?.start;
        let header = &self.source[begin..start];
        let tokens = faux::token_ranges(header)?;
        let word = |range: &Range<usize>| &header[range.clone()];
        if let Some(was) = tokens.iter().position(|range| word(range) == "was") {
            let rest = &tokens[was + 1..];
            let end = rest
                .iter()
                .position(|range| matches!(word(range), "extern" | "fn" | "task"))
                .ok_or(missing)?;
            let path = rest[..end].iter().map(word).collect::<String>();
            let name = new.join(".");
            if path == name || path == format!("{}.{name}", self.new.module.join(".")) {
                let range = begin + tokens[was].start..begin + rest[end].start;
                self.edit(Some(&range), Ok(String::new()))?;
            }
        }
        Ok(())
    }

    // 只换 `x.f` 中的 f，保留 x 的写法。中间有注释时由外层改写整个表达式。
    fn member_name(&mut self, field: &Value, value: &Value) -> Check<bool> {
        let id: NodeId = read(&field["base"]["id"])?;
        let (Some(base), Some(from), Some(to)) =
            (self.ranges.nodes.get(&id), field["name"].as_str(), value.as_str())
        else {
            return Ok(false);
        };
        let rest = &self.source[base.end..];
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ')');
        let Some(rest) = rest.strip_prefix('.').map(str::trim_start) else {
            return Ok(false);
        };
        if !rest.starts_with(from) {
            return Ok(false);
        }
        let at = self.source.len() - rest.len();
        self.edit(Some(&(at..at + from.len())), Ok(to.to_owned()))?;
        Ok(true)
    }

    fn selector(&mut self, value: &Value) -> Check<()> {
        use faux::ast::Site;

        let range = self.ranges.patch_sites.get(&self.index);
        let prefix = if range.is_some_and(Range::is_empty) {
            " "
        } else {
            ""
        };
        let target = read(value)?;
        let site = render::site(&target).map(|s| {
            if s.is_empty() {
                s
            } else {
                format!("{prefix}at {s}")
            }
        });
        if let (Some(range), Ok(text)) = (range, &site)
            && matches!(
                target,
                Site::Position(_) | Site::Node { .. } | Site::Clause(_) | Site::Call { .. }
            )
            && self.selector_numbers(range, text)?
        {
            return Ok(());
        }
        self.edit(range, site)
    }

    // 重定位数字地址时只写有变化的数字。保留制表符及另一坐标的前导零。
    // 选择器种类、路径或结构变化时，仍由调用方替换整个选择器。
    fn selector_numbers(&mut self, range: &Range<usize>, text: &str) -> Check<bool> {
        let source = &self.source[range.clone()];
        let old = faux::token_ranges(source)?;
        let new = faux::token_ranges(text)?;
        if old.len() != new.len() {
            return Ok(false);
        }
        let mut changes = vec![];
        for (a, b) in old.into_iter().zip(new) {
            let left = &source[a.clone()];
            let right = &text[b];
            if left == right {
                continue;
            }
            let (Ok(before), Ok(after)) = (left.parse::<u32>(), right.parse::<u32>()) else {
                return Ok(false);
            };
            if before != after {
                changes.push(Edit {
                    range: range.start + a.start..range.start + a.end,
                    text: right.into(),
                });
            }
        }
        self.edits.extend(changes);
        Ok(true)
    }

    fn condition(&mut self, value: &Value) -> Check<()> {
        let when = if value.is_null() {
            Ok(String::new())
        } else {
            self.expression(&read(value)?, Context::Normal)
                .map(|s| format!(" when {s}"))
        };
        self.edit(self.ranges.patch_conditions.get(&self.index), when)
    }

    fn initializer(&mut self, value: &Value) -> Check<()> {
        let init = if value.is_null() {
            Ok("default".into())
        } else {
            self.expression(&read(value)?, Context::Normal)
        };
        self.edit(self.ranges.initializers.get(&self.index), init)
    }

    fn members(&mut self, key: &str, a: &Value, b: &Value) -> Check<bool> {
        let (Some(xs), Some(ys)) = (a.as_array(), b.as_array()) else {
            return Ok(false);
        };
        if xs.len() != ys.len() {
            return Ok(false);
        }
        let ranges = if key == "advice" {
            &self.ranges.advice
        } else {
            &self.ranges.members
        };
        for (i, (x, y)) in xs.iter().zip(ys).enumerate() {
            if !self.visit(x, y, Context::Normal)? {
                let Some(items) = ranges.get(&self.index).filter(|rs| rs.len() == xs.len()) else {
                    return Ok(false);
                };
                if key == "fields" && self.field_default(&items[i], x, y)? {
                    continue;
                }
                let text = match key {
                    "fields" => render::field(self.new, &read(y)?),
                    "variants" => render::variant(self.new, &read(y)?),
                    _ => render::advice(self.new, &read(y)?),
                };
                self.edit(items.get(i), text)?;
            }
        }
        Ok(true)
    }

    // 公开或收回一条声明，只增删 private。
    fn visibility(&mut self, private: bool) -> Check<()> {
        let decl = self.ranges.decls.get(self.index).ok_or("声明缺少原文区间")?;
        let start = decl.start;
        if private {
            return self.edit(Some(&(start..start)), Ok("private ".into()));
        }
        let tokens = faux::token_ranges(&self.source[decl.clone()])?;
        let next = tokens.get(1).ok_or("声明缺少关键字")?;
        self.edit(Some(&(start..start + next.start)), Ok(String::new()))
    }

    // 接口的各个方法分别改写，它们之间的注释不动。
    fn methods(&mut self, a: &Value, b: &Value) -> Check<bool> {
        let (Some(xs), Some(ys)) = (a.as_array(), b.as_array()) else {
            return Ok(false);
        };
        let items = self.ranges.members.get(&self.index);
        let items = items.filter(|items| items.len() == xs.len() && xs.len() == ys.len());
        let Some(items) = items.cloned() else {
            return Ok(false);
        };
        for (item, (x, y)) in items.into_iter().zip(xs.iter().zip(ys)) {
            self.method = Some(item);
            let same = self.visit(x, y, Context::Normal);
            self.method = None;
            if !same? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // 声明头分三段：名字后的泛型、形参表、右括号后的结果和承诺。哪一段变了只重写哪一段，形参
    // 之间和函数体里的注释都不动。
    fn routine(&mut self, a: &Value, b: &Value) -> Check<bool> {
        for key in ["flavor", "implementation", "phase"] {
            if a[key] != b[key] {
                return Ok(false);
            }
        }
        if a["name"] != b["name"] {
            self.function_name(a, &b["name"])?;
        }
        if !self.visit(&a["body"], &b["body"], Context::Normal)?
            || !self.parameters(a, b)?
        {
            return Ok(false);
        }
        for keys in [["generics", "const_generics", "bounds"], ["result", "order", "claims"]] {
            let mark = self.edits.len();
            let mut same = true;
            for key in keys {
                same = same && self.visit(&a[key], &b[key], Context::Normal)?;
            }
            if same {
                continue;
            }
            self.edits.truncate(mark);
            let Some(head) = self.head(a)? else {
                return Ok(false);
            };
            let next = read(b)?;
            if keys[0] == "result" {
                self.edit(Some(&head.tail), render::promises(self.new, &next))?;
            } else if a["implementation"].is_null() {
                self.edit(Some(&head.generics), render::generics(self.new, &next))?;
            } else {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // 用声明形式写下的登记在结果和承诺之间还有各个子句，整条改写。
    fn head(&self, routine: &Value) -> Check<Option<Head>> {
        let decl = self.old.decls.get(self.index).map(|decl| &decl.kind);
        let own = match decl {
            Some(DeclKind::Routine(decl)) => routine["name"] == tree(&decl.name)?,
            _ => false,
        };
        let item = self.method.as_ref();
        let Some(item) = item.or_else(|| self.ranges.decls.get(self.index).filter(|_| own)) else {
            return Ok(None);
        };
        let text = &self.source[item.clone()];
        let tokens = faux::token_ranges(text)?;
        let at = |token: &Range<usize>| item.start + token.start..item.start + token.end;
        let mut depth = 0;
        let mut open = None;
        let mut close = None;
        for token in &tokens {
            match &text[token.clone()] {
                "(" => {
                    open.get_or_insert_with(|| at(token));
                    depth += 1;
                }
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(at(token));
                        break;
                    }
                }
                _ => (),
            }
        }
        let (Some(open), Some(close)) = (open, close) else {
            return Ok(None);
        };
        let angle = tokens.iter().find(|token| &text[(*token).clone()] == "<");
        let generics = angle.map(at).filter(|angle| angle.start < open.start);
        let body = match &routine["body"] {
            Value::Null => item.end,
            body => match self.ranges.nodes.get(&read::<NodeId>(&body["id"])?) {
                Some(body) => body.start,
                None => return Ok(None),
            },
        };
        let last = tokens.iter().map(at).rfind(|token| token.end <= body);
        Ok(Some(Head {
            generics: generics.map_or(open.start, |angle| angle.start)..open.start,
            params: open.end..open.end,
            tail: close.end..last.map_or(close.end, |token| token.end.max(close.end)),
        }))
    }

    fn parameters(&mut self, a: &Value, b: &Value) -> Check<bool> {
        let (Some(xs), Some(ys)) = (a["params"].as_array(), b["params"].as_array()) else {
            return Ok(false);
        };
        let ranges = xs.iter().map(|item| {
            let range = self.ranges.params.get(&read(&item["binder"]["id"])?);
            Ok(range.ok_or("形参缺少原文区间")?.clone())
        });
        let ranges = ranges.collect::<Check<Vec<_>>>()?;
        let text = |file: &File, items: &[Value]| -> Check<Vec<String>> {
            let items = items.iter().map(|item| render::param(file, &read(item)?));
            items.collect()
        };
        let (before, after) = (text(self.old, xs)?, text(self.new, ys)?);
        let named = |i: usize, j: usize| xs[i]["binder"]["name"] == ys[j]["binder"]["name"];
        // 先后不变的形参留在原处，连同它们之间的注释，能多留就多留，其次少改写。其余的删去或写到新的
        // 位置。
        let pairs = merge::aligned([ys.len(), xs.len()], |j, i| match named(i, j) {
            true => xs.len() as u32 + 1 + u32::from(before[i] == after[j]),
            false => 0,
        });
        let anchors = pairs.into_iter().enumerate();
        let anchors = anchors.filter_map(|(j, i)| Some((i?, j)));
        let anchors = anchors.collect::<Vec<_>>();
        for &(i, j) in &anchors {
            if !self.visit(&xs[i], &ys[j], Context::Normal)? {
                return Ok(false);
            }
        }
        let source = self.source;
        // 换了位置而没有改写的形参沿用作者的写法。
        let written = |j: usize| {
            let same = (0..xs.len()).find(|i| named(*i, j) && before[*i] == after[j]);
            same.map_or_else(
                || after[j].clone(),
                |i| source[ranges[i].clone()].replace('\r', ""),
            )
        };
        let kept = |i: usize| (0..ys.len()).any(|j| named(i, j));
        let (mut i, mut j) = (0, 0);
        for (to, end) in anchors.into_iter().chain([(xs.len(), ys.len())]) {
            let (old, new) = (i..to, j..end);
            let previous = i.checked_sub(1);
            let following = Some(to).filter(|to| *to < xs.len());
            (i, j) = (to + 1, end + 1);
            // 个数相同时逐个改写，它们之间的注释也留下。
            if old.len() == new.len() {
                for (x, y) in old.zip(new) {
                    self.edit(Some(&ranges[x]), Ok(written(y)))?;
                }
                continue;
            }
            let text = new.clone().map(written).collect::<Vec<_>>().join(", ");
            if old.is_empty() {
                match (previous, following) {
                    (Some(previous), _) => {
                        let end = ranges[previous].end;
                        self.edit(Some(&(end..end)), Ok(format!(", {text}")))?;
                    }
                    (None, Some(following)) => {
                        let start = ranges[following].start;
                        let text = format!("{text}, ");
                        // 后面的形参自己也要改写时，两处改动从同一处开始，合成一项。
                        let mut edits = self.edits.iter_mut();
                        match edits.find(|edit| edit.range.start == start) {
                            Some(edit) => edit.text.insert_str(0, &text),
                            None => self.edit(Some(&(start..start)), Ok(text))?,
                        }
                    }
                    (None, None) => match self.head(a)? {
                        Some(head) => self.edit(Some(&head.params), Ok(text))?,
                        None => return Ok(false),
                    },
                }
                continue;
            }
            // 依次是各个形参和它们后面的间隔，新写的形参放在第一个的位置。
            let mut cuts = Vec::<Edit>::new();
            let mut cut = |range: Range<usize>, text: &str| match cuts.last_mut() {
                Some(last) if last.range.end == range.start => {
                    last.range.end = range.end;
                    last.text.push_str(text);
                }
                _ => cuts.push(Edit {
                    range,
                    text: text.to_owned(),
                }),
            };
            if let (true, None, Some(previous)) = (new.is_empty(), following, previous) {
                let gap = ranges[previous].end..ranges[old.start].start;
                for range in self.gap(gap, [true, kept(old.start)])? {
                    cut(range, "");
                }
            }
            for at in old.clone() {
                let range = &ranges[at];
                cut(range.clone(), if at == old.start { &text } else { "" });
                let next = Some(at + 1).filter(|next| *next < to);
                let next = next.or(following.filter(|_| new.is_empty()));
                if let Some(next) = next {
                    let gap = range.end..ranges[next].start;
                    for range in self.gap(gap, [kept(at), kept(next)])? {
                        cut(range, "");
                    }
                } else if new.is_empty() && previous.is_none() {
                    // 全部删去时，末尾多写的逗号也不能留下。
                    let rest = &source[range.end..];
                    let mut tokens = faux::token_ranges(rest)?.into_iter();
                    let comma = tokens.find(|token| !rest[token.clone()].trim().is_empty());
                    if let Some(comma) = comma.filter(|token| &rest[token.clone()] == ",") {
                        cut(range.end..range.end + comma.end, "");
                    }
                }
            }
            self.edits.extend(cuts);
        }
        Ok(true)
    }

    // 两个形参之间的间隔要删去的部分。kept 说明前后两个形参是否还在新的形参表里。还在的形参后面的
    // 注释留在原处，只去掉逗号。不在的连同行尾的注释删去，另起一行的注释说明的是后一个形参。
    fn gap(&self, gap: Range<usize>, kept: [bool; 2]) -> Check<Vec<Range<usize>>> {
        let text = &self.source[gap.clone()];
        if !text.contains("//") {
            return Ok(vec![gap]);
        }
        let own = || {
            let line = text.find('\n')?;
            Some(line + text[line..].find("//")?)
        };
        let end = match kept {
            [true, _] => 0,
            [_, true] => own().unwrap_or(text.len()),
            _ => text.len(),
        };
        let commas = faux::token_ranges(text)?.into_iter();
        let commas = commas.filter(|token| token.start >= end && &text[token.clone()] == ",");
        let parts = std::iter::once(0..end).chain(commas);
        let parts = parts.filter(|part| !part.is_empty());
        Ok(parts
            .map(|part| gap.start + part.start..gap.start + part.end)
            .collect())
    }

    // 必填与有默认值之间切换，保留作者写下的字段名、类型和缩进。
    fn field_default(&mut self, field: &Range<usize>, a: &Value, b: &Value) -> Check<bool> {
        if a["default"].is_null() == b["default"].is_null() {
            return Ok(false);
        }
        let mut before = a.clone();
        let mut after = b.clone();
        before["default"] = Value::Null;
        after["default"] = Value::Null;
        if !self.visit(&before, &after, Context::Normal)? {
            return Ok(false);
        }
        if b["default"].is_null() {
            let id = read::<NodeId>(&a["default"]["id"])?;
            let start = self
                .ranges
                .nodes
                .get(&id)
                .ok_or("字段默认值缺少原文区间")?
                .start;
            let prefix = &self.source[field.start..start];
            // 表达式可能带括号，等号前后也可能有注释。只匹配语法记号。
            let equal = faux::token_ranges(prefix)?
                .into_iter()
                .rev()
                .find(|r| &prefix[r.clone()] == "=")
                .ok_or("字段默认值缺少等号")?;
            let trim = prefix[..equal.start].trim_end_matches([' ', '\t']).len();
            self.edit(Some(&(field.start + trim..field.end)), Ok(String::new()))?;
        } else {
            let value = render::expr(self.new, &read(&b["default"])?).map(|s| format!(" = {s}"));
            self.edit(Some(&(field.end..field.end)), value)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> File {
        faux::parse_with_ranges(source).unwrap().0
    }

    fn rewrite(source: &str, desired: &str) -> String {
        revise("rule.fox", source, &parse(source), &parse(desired)).unwrap()
    }

    #[test]
    fn literal_preserves_every_other_byte() {
        let source = "// 中文 4\r\nmodule rule : sim\r\n\r\nfn weight(value: i32) → i32 {\r\n\t  value  * ( // 权重\r\n  4 )\r\n}\r\n";
        let old = parse("module rule : sim\nfn weight(value: i32) -> i32 { value * 4 }");
        let mut next = old.clone();
        let block = faux::parse_replacement("{ value * 6 }", &mut next).unwrap();
        let DeclKind::Routine(routine) = &mut next.decls[0].kind else {
            unreachable!()
        };
        routine.body = Some(block);
        assert_eq!(
            revise("rule.fox", source, &old, &next).unwrap(),
            source.replace("4 )", "6 )")
        );
    }

    #[test]
    fn nested_argument_labels_do_not_replace_their_values_or_comments() {
        let source = "module bill : sim\r\nfn cost() { charge(总价 : ((fee(a:\t1))), // 总价\r\n\t币种: unit) }";
        let revised = source
            .replace("总价 :", "价格 :")
            .replace("a:\t1", "amount:\t3");
        assert_eq!(rewrite(source, &revised), revised);
    }

    #[test]
    fn deep_expression_can_be_replaced_as_a_whole_or_at_a_leaf() {
        let source = "module deep : sim\nfn f() -> i32 { 8 }";
        let expr = format!("8{}", " + 1".repeat(80));
        let expanded = source.replace('8', &expr);
        let revised = expanded.replace('8', "17");
        assert_eq!(rewrite(source, &expanded), expanded);
        assert_eq!(rewrite(&expanded, &revised), revised);
    }

    #[test]
    fn advice_and_selector_keep_surrounding_source() {
        let source = "module rule : sim\nfn weight(x:i32)->i32 { x*2 } // 原函数\n🩹 premium when vrai on rule.double at call weight {\n\tbefore { trace(3) }, // 前置\n\tmap(n) { n   +   (3) } // 加值\n}";
        let wanted = source
            .replace("at call weight", "at call weight[2]")
            .replace("(3) } //", "(9) } //");
        assert_eq!(rewrite(source, &wanted), wanted);
        let changed = source.replace("rule.double at call weight", "rule.single");
        assert_eq!(rewrite(&changed, source), source);
    }

    #[test]
    fn state_arguments_and_new_blocks_shift_later_numbers() {
        let source = "module rule : sim\r\nfn one() -> i32 { 10 } // 省略\r\nfn two(x:i32 = 4) -> i32 { (#hit s<i32>) + x * 2 }\r\n";
        let wanted = source
            .replace("{ 10 }", "{\r\n    let a = 5\r\n    a + 1\r\n}")
            .replace("= 4", "= 8")
            .replace("s<i32>", "s<u32>")
            .replace("x * 2", "x * (2 + 4)");
        assert_eq!(rewrite(source, &wanted), wanted);
        assert_eq!(
            rewrite(source, &source.replace("s<i32>", "s")),
            source.replace("s<i32>", "s")
        );
    }

    #[test]
    fn changes_stay_within_owned_field_state_or_form() {
        let source = "module data : sim\nstruct Data {\n\tfirst: i32 = ( 5 ), // 原先\n\tsecond: i32\n}\nvar  count: i32  = (1) // 初值\nform query for Items { amount: scale }\nquery extra amount (2)\n";
        let wanted = source
            .replace("first: i32 = ( 5 )", "first: i32")
            .replace("second: i32", "second: i32 = 12")
            .replace("(1)", "default")
            .replace("amount (2)", "amount (9)");
        assert_eq!(rewrite(source, &wanted), wanted);
        let from_default = wanted.replace("default", "8");
        assert_eq!(rewrite(&wanted, &from_default), from_default);
    }

    #[test]
    fn patch_insertions_preserve_the_old_module_and_line_endings() {
        let source = "module app : sim\r\nfn score() -> i32 { 2 } // 结尾";
        let wanted = format!(
            "{}\npatch a on app.score {{ add 9 }}",
            source.replace("fn score", "patch b on app.score { add 8 }\nfn score")
        );
        let text = rewrite(source, &wanted);
        assert!(text.contains("fn score() -> i32 { 2 } // 结尾\r\npatch a"));
        assert!(text.contains("patch b on app.score"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn generated_targets_and_numbered_sites_are_not_local_nodes() {
        let source =
            "module ext : sim\npatch fix on p.sum at node 5 { map(v) { v   + 1 } } // 修正";
        let wanted = source.replace(
            "p.sum at node 5",
            "p.#generated.\"$data.row\" at expr node 12",
        );
        assert_eq!(rewrite(source, &wanted), wanted);
        let moved = wanted.replace("node 12", "node 9");
        assert_eq!(rewrite(&wanted, &moved), moved);
    }

    #[test]
    fn moving_coordinates_and_ordinals_keeps_the_rest_of_the_selector() {
        for (before, after) in [
            ("at\t @ 5 \t: 0011", "at\t @ 16 \t: 0011"),
            ("at @0005 :\t11", "at @0005 :\t7"),
            ("at @16 : 7", "at @3 : 129"),
            ("at\t expr  node\t11", "at\t expr  node\t124"),
            ("at  clause\t2", "at  clause\t3"),
            ("at  call  a.b [ 3 ]", "at  call  a.b [ 11 ]"),
            ("at\t node 2", "at expr node 2"),
            ("at @5 : 11", "at node 10"),
        ] {
            let source = format!(
                "module fee : sim\r\npatch p on app.read {before} {{ add 5 }} // {before}\r\n"
            );
            let wanted = source.replacen(before, after, 1);
            assert_eq!(rewrite(&source, &wanted), wanted);
        }
    }

    #[test]
    fn protect_keywords_precedence_and_pattern_shape() {
        let cases = [
            ("fn f() { return\"a\" }", "fn f() { return x }"),
            (
                "fn f() { guard ready else { return } }",
                "fn f() { guard (if yes { true }) else { return } }",
            ),
            (
                "fn f() { guard ready // 检查\n else { return } }",
                "fn f() { guard (a and if yes { true }) // 检查\n else { return } }",
            ),
            (
                "fn f() { guard if a { 1 } else { 2 } else { return } }",
                "fn f() { guard (if a { 1 } else if b { 2 }) else { return } }",
            ),
            (
                "fn f() { match v { 1 => 2 } }",
                "fn f() { match v { -1 => 2 } }",
            ),
            ("fn f() { y? }", "fn f() { x? ? }"),
            (
                "fn f() { if x { 2 } else { 3 } }",
                "fn f() { if x { 2 } else if y { 3 } }",
            ),
            ("var x: i32 = default", "var x: i32 = (default.x)"),
            ("query call amount 1", "query call amount (optional(x))"),
            (
                "struct A { n  :   i32 = 5, x:  T }",
                "struct A { n  :   i32, x:  T = d }",
            ),
        ];
        for (a, b) in cases {
            let from = format!("module demo : sim\n{a}");
            let to = format!("module demo : sim\n{b}");
            assert_eq!(rewrite(&from, &to), to);
        }
    }

    #[test]
    fn refuses_invalid_ranges_and_unrepresentable_trees() {
        let edit = |range| Edit {
            range,
            text: "x".into(),
        };
        assert!(
            splice("abc", &mut [edit(1..3), edit(0..2)])
                .unwrap_err()
                .contains("重叠")
        );
        assert!(splice("文", &mut [edit(1..2)]).is_err());
        let source = "module app : sim\nconst value: i32 = 4";
        let old = parse(source);
        assert!(revise("rule.fox", &source.replace("4", "5"), &old, &old).is_err());
        let mut next = old.clone();
        let DeclKind::Const { value, .. } = &mut next.decls[0].kind else {
            unreachable!()
        };
        value.kind = ExprKind::Tuple(vec![value.clone()]);
        let err = revise("rule.fox", source, &old, &next).unwrap_err();
        assert!(
            err.contains(&format!("rule.fox:字节 {}", source.len() - 1)),
            "{err}"
        );
        let DeclKind::Const { value, .. } = &mut next.decls[0].kind else {
            unreachable!()
        };
        value.kind = ExprKind::Name("vrai".into());
        assert!(
            revise("rule.fox", source, &old, &next)
                .unwrap_err()
                .contains("重新解析")
        );
    }
}
