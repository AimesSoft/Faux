//! 按记号对齐不知道一段文字写在哪一项下面。一侧调换 `f(a: 1, b: 1)` 的两项时，差异会落在名字
//! 上，另一侧改写的值随后接到别的名字后面，类型检查也发现不了。因此一侧改动的那段基础原文，在
//! 另一侧里须仍属于同一项：具名或按位置的实参、构造和 `with` 的字段、形参、匹配的分支，以及
//! `#` 标签。两份原文中的列表以左括号对应，不按名字猜。调换接口方法或登记子句的次序会重新引入
//! 整个模块，由来源检查拒绝。
use super::{Edit, Release, SourceFile};
use faux::ast::NodeId;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Argument,
    Field,
    Parameter,
    Arm,
    Mark,
}

struct Item {
    kind: Kind,
    /// 所在列表的左括号，`#` 标签取 `#` 的位置。
    open: usize,
    /// 左括号前面的记号，例如被调者的名字。
    head: usize,
    /// 实参取它落到的形参，写不写名字都一样。
    label: String,
    /// 按位置写出的实参的序号。
    position: Option<usize>,
    /// 标签之后的部分。改动标签自己不算改动这一项。
    range: Range<usize>,
    /// 同一列表中其他各项的标签。
    others: BTreeSet<String>,
    /// 报告中的写法。
    shown: String,
}

impl Item {
    // 两个对应的列表中，这两项是否为同一项。模式和 `#` 标签可以单独改写，只在落到原来的另一项时
    // 才算错位。
    fn kept(&self, other: &Item) -> bool {
        let renamed = matches!(self.kind, Kind::Arm | Kind::Mark);
        self.kind == other.kind
            && match (self.position, other.position) {
                // 都按位置写时，换一个被调者仍是原来的写法。
                (Some(a), Some(b)) => a == b,
                _ => self.label == other.label || renamed && !self.others.contains(&other.label),
            }
    }
}

/// 一侧原文中的各项。
pub(super) struct Items {
    text: String,
    items: Vec<Item>,
    /// 各个列表的左括号，包括没有内容的。
    opens: BTreeSet<usize>,
    /// 记号的区间，不含换行和注释。
    tokens: Vec<Range<usize>>,
}

/// 检查后才知道的含义，以一侧原文的节点为键。
pub(super) struct Known {
    pub(super) calls: BTreeMap<NodeId, faux::Arguments>,
    /// 模式中写到的变体。没有负载的变体与绑定写法相同，要靠它区分。
    variants: BTreeMap<NodeId, String>,
    /// 数值字面量的值，与写法无关。
    literals: BTreeMap<NodeId, String>,
}

struct Reader<'a> {
    source: &'a SourceFile,
    ranges: faux::SourceRanges,
    tokens: Vec<Range<usize>>,
    known: Known,
    opens: BTreeSet<usize>,
    items: Vec<Item>,
    /// 当前声明中的 `#` 标签。它们在整条声明里区分位置。
    marks: Vec<Item>,
}

pub(super) fn id<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.get("id")?.clone()).ok()
}

pub(super) fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

impl Known {
    /// source 是 release 第 at 个模块的原文，checked 是这一版检查后的引用。
    pub(super) fn new(
        release: &Release,
        at: usize,
        source: &SourceFile,
        checked: &faux::CheckedUses,
    ) -> Result<Self, String> {
        // 归档语法和原文各自编号。
        let ids = release.written_nodes_in(at, source)?;
        let written =
            |(file, node): &(usize, NodeId)| ids.get(node).copied().filter(|_| *file == at);
        let calls = checked.arguments.iter();
        let calls = calls.filter_map(|(at, call)| Some((written(at)?, call.clone())));
        let variants = checked.variants.iter();
        let variants = variants
            .filter_map(|(at, (owner, name))| Some((written(at)?, format!("{owner}.{name}"))));
        let literals = checked.literals.iter();
        let literals = literals.filter_map(|(at, value)| Some((written(at)?, value.clone())));
        Ok(Self {
            calls: calls.collect(),
            variants: variants.collect(),
            literals: literals.collect(),
        })
    }

    /// 模式只看结构和变体，不看编号和行列。绑定与通配符接受的值相同，绑定的名字也不看。
    pub(super) fn pattern(&self, value: &Value) -> Value {
        let variant = |value: &Value| id(value).and_then(|id| self.variants.get(&id));
        match value {
            Value::String(name) if name == "Wildcard" => json!("绑定"),
            Value::Object(fields) => {
                if let Some(literal) = id(value).and_then(|id| self.literals.get(&id)) {
                    return json!(literal);
                }
                if let Some(variant) = variant(value) {
                    let args = array(&value["args"]).iter().map(|item| self.pattern(item));
                    return json!([variant, args.collect::<Vec<_>>()]);
                }
                if let Some(binder) = fields.get("Bind") {
                    return variant(binder).map_or(json!("绑定"), |name| json!([name, []]));
                }
                let fields = fields
                    .iter()
                    .filter(|(key, _)| *key != "id" && *key != "pos");
                let fields = fields.map(|(key, value)| (key.clone(), self.pattern(value)));
                fields.collect()
            }
            Value::Array(items) => items.iter().map(|item| self.pattern(item)).collect(),
            value => value.clone(),
        }
    }
}

fn named(kind: Kind, open: usize, label: &str, range: Range<usize>) -> Item {
    Item {
        kind,
        open,
        head: open,
        label: label.to_owned(),
        position: None,
        range,
        others: BTreeSet::new(),
        shown: label.to_owned(),
    }
}

// 单项括号不产生语法节点，括号也算里面那一项的内容。只向外扩到 from 之后。
fn parenthesized(
    mut range: Range<usize>,
    from: usize,
    text: &str,
    tokens: &[Range<usize>],
) -> Range<usize> {
    loop {
        let before = tokens.partition_point(|token| token.end <= range.start);
        let after = tokens.partition_point(|token| token.start < range.end);
        let (Some(left), Some(right)) = (before.checked_sub(1), tokens.get(after)) else {
            return range;
        };
        let left = &tokens[left];
        if left.start < from || &text[left.clone()] != "(" || &text[right.clone()] != ")" {
            return range;
        }
        range = left.start..right.end;
    }
}

// 同一列表的各项互相记下标签。
fn siblings(mut items: Vec<Item>, text: &str, tokens: &[Range<usize>]) -> Vec<Item> {
    let labels = items.iter().map(|item| item.label.clone());
    let labels = labels.collect::<BTreeSet<_>>();
    for item in &mut items {
        item.range = parenthesized(item.range.clone(), item.open + 1, text, tokens);
        let previous = tokens.partition_point(|token| token.end <= item.open);
        if item.kind != Kind::Mark && item.head == item.open && previous > 0 {
            item.head = tokens[previous - 1].start;
        }
        item.others.clone_from(&labels);
        item.others.remove(&item.label);
    }
    items
}

impl Reader<'_> {
    fn node(&self, value: &Value) -> Option<Range<usize>> {
        self.ranges.nodes.get(&id(value)?).cloned()
    }

    // from 之后的第一个 bracket。
    fn open(&mut self, from: usize, bracket: &str) -> Option<usize> {
        let next = self.tokens.partition_point(|token| token.start < from);
        let mut tokens = self.tokens[next..].iter();
        let open = tokens.find(|token| &self.source.text[(*token).clone()] == bracket)?;
        self.opens.insert(open.start);
        Some(open.start)
    }

    fn arguments(&mut self, call: &Value, owner: Option<NodeId>) -> Option<Vec<Item>> {
        let callee = self.node(&call["callee"])?;
        let open = self.open(callee.end, "(")?;
        // 被调者和左括号之间还可以有常量实参。
        let previous = self.tokens.partition_point(|token| token.end <= callee.end);
        let head = self.tokens.get(previous.checked_sub(1)?)?.start;
        let known = owner.and_then(|call| self.known.calls.get(&call));
        let args = array(&call["args"]).iter().enumerate();
        let args = args.filter_map(|(at, arg)| {
            let written = arg["label"].as_str();
            let taken = known.and_then(|call| call.taken.get(at)?.as_deref());
            let label = written.or(taken).unwrap_or_default();
            Some(Item {
                head,
                position: written.is_none().then_some(at),
                shown: match (label, known) {
                    ("", _) => format!("第 {} 个实参", at + 1),
                    (label, Some(call)) => format!("{} 的实参 {label}", call.callee),
                    (label, None) => format!("实参 {label}"),
                },
                ..named(Kind::Argument, open, label, self.node(&arg["value"])?)
            })
        });
        Some(args.collect())
    }

    fn arms(&mut self, matched: &Value) -> Option<Vec<Item>> {
        let mut start = self.node(&matched["scrutinee"])?.end;
        let open = self.open(start, "{")?;
        let arms = array(&matched["arms"]).iter().filter_map(|arm| {
            let range = self.node(&arm["body"])?;
            let before = self.source.text.get(start..range.start)?.trim_end();
            let pattern = before.strip_suffix("=>").unwrap_or(before);
            let pattern = pattern.rsplit('\n').next()?;
            let pattern = pattern.trim_matches([' ', '\t', ',', '{']);
            start = range.end;
            let label = self.known.pattern(&arm["pattern"]).to_string();
            Some(Item {
                shown: format!("分支 {pattern}"),
                ..named(Kind::Arm, open, &label, range)
            })
        });
        Some(arms.collect())
    }

    // 构造从类型名开始，`with` 从原来的值之后开始。
    fn fields(&mut self, record: &Value, owner: Option<NodeId>) -> Option<Vec<Item>> {
        let start = match record.get("base") {
            Some(base) => self.node(base)?.end,
            None => self.ranges.nodes.get(&owner?)?.start,
        };
        let open = self.open(start, "{")?;
        let fields = array(&record["fields"]).iter();
        let fields = fields.filter_map(|field| {
            let range = self.node(&field[1])?;
            Some(named(Kind::Field, open, field[0].as_str()?, range))
        });
        Some(fields.collect())
    }

    fn parameters(&mut self, params: &Value) -> Option<Vec<Item>> {
        let params = array(params).iter().filter_map(|param| {
            let binder = &param["binder"];
            let range = self.ranges.params.get(&id(binder)?)?;
            Some((
                binder["name"].as_str()?,
                range.start,
                self.node(binder)?.end..range.end,
            ))
        });
        let params = params.collect::<Vec<_>>();
        let (_, first, _) = params.first()?;
        let previous = self.tokens.partition_point(|token| token.start < *first);
        let open = self.tokens.get(previous.checked_sub(1)?)?.start;
        self.opens.insert(open);
        let params = params.into_iter();
        let params = params.map(|(name, _, range)| named(Kind::Parameter, open, name, range));
        Some(params.collect())
    }

    fn declaration(&mut self, value: &Value) {
        self.visit(value, None);
        let marks = std::mem::take(&mut self.marks);
        self.items
            .extend(siblings(marks, &self.source.text, &self.tokens));
    }

    fn visit(&mut self, value: &Value, owner: Option<NodeId>) {
        let fields = match value {
            Value::Array(items) => return items.iter().for_each(|item| self.visit(item, owner)),
            Value::Object(fields) => fields,
            _ => return,
        };
        let owner = id(value).or(owner);
        for (key, item) in fields {
            let items = match key.as_str() {
                "Call" => self.arguments(item, owner),
                "Record" | "Update" => self.fields(item, owner),
                "Match" => self.arms(item),
                "params" => self.parameters(item),
                _ => None,
            };
            self.items.extend(siblings(
                items.unwrap_or_default(),
                &self.source.text,
                &self.tokens,
            ));
        }
        // 表达式的标签写在外层，语句的标签写在语句自己的区间里。
        let mark = match fields.get("Labeled") {
            Some(item) => owner.and_then(|owner| {
                let whole = self.ranges.nodes.get(&owner)?;
                Some((&item["label"], whole.start, self.node(&item["inner"])?))
            }),
            None => fields.get("label").and_then(|label| {
                let range = self.node(value)?;
                Some((label, range.start, range))
            }),
        };
        if let Some((Value::String(label), open, range)) = mark {
            self.opens.insert(open);
            self.marks
                .push(named(Kind::Mark, open, &format!("#{label}"), range));
        }
        fields.values().for_each(|value| self.visit(value, owner));
    }
}

impl Items {
    pub(super) fn new(source: &SourceFile, known: Known) -> Result<Self, String> {
        let (file, ranges) = faux::parse_with_ranges(&source.text)?;
        let tokens = faux::token_ranges(&source.text)?.into_iter();
        let tokens = tokens.filter(|token| !source.text[token.clone()].trim().is_empty());
        let mut reader = Reader {
            source,
            ranges,
            tokens: tokens.collect(),
            known,
            opens: BTreeSet::new(),
            items: vec![],
            marks: vec![],
        };
        for decl in &file.decls {
            reader.declaration(&json!(decl));
        }
        for (_, application) in &file.applications {
            reader.declaration(&json!(application));
        }
        Ok(Self {
            text: source.text.clone(),
            items: reader.items,
            opens: reader.opens,
            tokens: reader.tokens,
        })
    }

    // at 起的第一个记号。
    fn token(&self, at: usize) -> usize {
        let next = self.tokens.partition_point(|token| token.start < at);
        self.tokens
            .get(next)
            .map_or(self.text.len(), |token| token.start)
    }

    // 由外到内包住 at 的各项。touching 时 at 在两个记号之间，紧挨着的项也算。
    fn around(&self, at: usize, touching: bool) -> Vec<&Item> {
        let previous = self.tokens.partition_point(|token| token.end <= at);
        let previous = previous
            .checked_sub(1)
            .map_or(0, |last| self.tokens[last].end);
        let around = self.items.iter().filter(|item| match touching {
            true => item.range.start <= self.token(at) && previous <= item.range.end,
            false => item.range.contains(&at),
        });
        let mut around = around.collect::<Vec<_>>();
        around.sort_by_key(|item| (item.range.start, std::cmp::Reverse(item.range.end)));
        around
    }
}

/// 一侧的改动在另一侧里换了归属。
pub(super) struct Misplaced {
    /// 在基础原文中的位置。
    pub(super) at: usize,
    pub(super) before: String,
    pub(super) after: String,
}

// 另一侧原文中对应基础原文 at 处的位置。在 at 结束的改动已经计入。
fn image(edits: &[Edit<'_>], at: usize) -> usize {
    let before = edits.iter().take_while(|edit| edit.span.end <= at);
    let shift = before.fold(0, |shift, edit| {
        shift + edit.replacement.len() as isize - edit.span.len() as isize
    });
    at.strict_add_signed(shift)
}

// 两条由外到内的路径。左括号仍保留的列表在另一侧须是同一项。其余各层若只有一侧有，说明多包或拆去了
// 几层，可以接受。两侧都有就要逐层相同。既多包又拆去，或层数变了又换了左括号前面的名字时，重复的
// 文字已经分辨不出是哪一层。
fn moved(
    before: &[&Item],
    after: &[&Item],
    theirs: &Items,
    edits: &[Edit<'_>],
) -> Option<(String, String)> {
    let found = |old: &Item, new: &Item| Some((old.shown.clone(), new.shown.clone()));
    let (mut i, mut j) = (0, 0);
    let (mut lost, mut added) = (None, None);
    let mut renamed = None;
    for x in 0..=before.len() {
        let mut y = after.len();
        if let Some(item) = before.get(x) {
            let removed = edits.iter().any(|edit| edit.span.contains(&item.open));
            let open = image(edits, item.open);
            if removed || !theirs.opens.contains(&open) {
                continue;
            }
            let Some(at) = after.iter().position(|other| other.open == open) else {
                return Some((item.shown.clone(), "别处".into()));
            };
            // 左括号前面的记号也保留时，两者须对到同一个列表。否则它其实是外面多包的那一层。
            let kept = !edits.iter().any(|edit| edit.span.contains(&item.head));
            let torn = kept && image(edits, item.head) != after[at].head;
            if torn || !item.kept(after[at]) {
                return found(item, after[at]);
            }
            renamed = renamed.or((!kept).then_some((*item, after[at])));
            y = at;
        }
        // 两处保留的列表之间，其余各层逐层比较。
        let (old, new) = (&before[i..x], after.get(j..y)?);
        if old.len() != new.len() || !old.iter().zip(new).all(|(a, b)| a.kept(b)) {
            lost = lost.or(old.first().copied());
            added = added.or(new.first().copied());
        }
        (i, j) = (x + 1, y + 1);
    }
    match (lost, added, renamed) {
        (Some(lost), Some(added), _) => found(lost, added),
        (Some(_), None, Some((old, new))) | (None, Some(_), Some((old, new))) => found(old, new),
        _ => None,
    }
}

fn edited(token: &Range<usize>, edits: &[Edit<'_>]) -> bool {
    let mut edits = edits.iter();
    edits.any(|edit| edit.span.start < token.end && token.start < edit.span.end)
}

// item 中紧挨着 at 的记号，在另一侧已经换掉的那些。
fn replaced(base: &Items, item: &Item, edits: &[Edit<'_>], at: usize) -> Vec<usize> {
    let next = base.tokens.partition_point(|token| token.start < at);
    let neighbors = next.checked_sub(1).into_iter().chain([next]);
    let inside = neighbors.filter(|at| {
        base.tokens.get(*at).is_some_and(|token| {
            item.range.start <= token.start && token.end <= item.range.end && edited(token, edits)
        })
    });
    inside.collect()
}

fn beside_edited(base: &Items, item: &Item, edits: &[Edit<'_>], at: usize) -> bool {
    !replaced(base, item, edits, at).is_empty()
}

// 一侧在 at 插入内容，另一侧是否也改写了同一处：在同样的两个记号之间写入别的记号，或者把 item 中
// 紧挨着的记号换成了不止一个记号。这时插入的内容该接在哪一个后面，按位置看不出来。
fn both_edited(base: &Items, theirs: &Items, item: &Item, edits: &[Edit<'_>], at: usize) -> bool {
    // 向两边找到仍留在另一侧的记号，比较它们之间各有几个记号。
    let around = |from: usize| {
        let left = (0..from).rfind(|at| !edited(&base.tokens[*at], edits))?;
        let right = (from..base.tokens.len()).find(|at| !edited(&base.tokens[*at], edits))?;
        let start = image(edits, base.tokens[left].start) + base.tokens[left].len();
        let end = image(edits, base.tokens[right].start);
        let between = theirs.tokens.iter();
        let between = between.filter(|token| start <= token.start && token.end <= end);
        Some((right - left - 1, between.count()))
    };
    let replaced = replaced(base, item, edits, at);
    if replaced.is_empty() {
        let next = base.tokens.partition_point(|token| token.start < at);
        return around(next).is_some_and(|(old, new)| old == 0 && new > 0);
    }
    let mut counts = replaced.into_iter().filter_map(around);
    counts.any(|counts| counts != (1, 1))
}

/// own 是一侧相对基础版的改动，other 是另一侧的改动。三份原文依次为基础版、这一侧和另一侧。只查
/// unclear 中的部分，其余已按语法树核对过。
pub(super) fn misplaced(
    [base, mine, theirs]: [&Items; 3],
    own: &[Edit<'_>],
    other: &[Edit<'_>],
    unclear: &[Range<usize>],
) -> Option<Misplaced> {
    let unclear = unclear
        .iter()
        .map(|range| parenthesized(range.clone(), 0, &base.text, &base.tokens));
    let unclear = unclear.collect::<Vec<_>>();
    for edit in own {
        let span = &edit.span;
        let mut unclear = unclear.iter();
        if !unclear.any(|range| span.start <= range.end && range.start <= span.end) {
            continue;
        }
        let tokens = base
            .tokens
            .iter()
            .filter(|token| span.start <= token.start && token.end <= span.end);
        let tokens = tokens.map(|token| token.start).collect::<Vec<_>>();
        // 删去或替换的记号在两端各查一次。没有去掉记号时，改动插在两个记号之间。
        let inserted = tokens.is_empty();
        let points = match tokens.as_slice() {
            [] => vec![span.start],
            [only] => vec![*only],
            [first, .., last] => vec![*first, *last],
        };
        let start = image(own, span.start);
        let start = if span.is_empty() {
            start - edit.replacement.len()
        } else {
            start
        };
        let written = mine.token(start);
        // 只改了注释和空白。
        if inserted && written >= start + edit.replacement.len() {
            continue;
        }
        for at in points {
            let mut before = base.around(at, inserted);
            if inserted {
                // 插在两项之间的新内容不属于相邻的那一项，要看它写进了哪一项。
                let inside = mine.around(written, false);
                before.retain(|item| inside.iter().any(|now| item.kept(now)));
            } else {
                // 连标签一起改写的项，以改写后的为准。
                before.retain(|item| item.range.start <= tokens[0]);
            }
            let shared = other
                .iter()
                .find(|edit| edit.span == *span && !span.is_empty());
            let (place, touching) = match shared {
                Some(shared) if shared.replacement.trim().is_empty() => {
                    (image(other, span.start), true)
                }
                Some(_) => (theirs.token(image(other, span.start)), false),
                None => (image(other, span.start) + at - span.start, inserted),
            };
            if let Some(item) = before.last().filter(|_| inserted)
                && both_edited(base, theirs, item, other, at)
            {
                let (before, after) = (item.shown.clone(), "另外写入的内容".into());
                return Some(Misplaced { at, before, after });
            }
            let after = theirs.around(place, touching);
            // 这一项在另一侧原样保留，改动却对到了它里面的另一处，说明对齐错了位置。
            let shifted = || {
                let (old, new) = (before.last()?, after.last()?);
                let same = old.kept(new)
                    && base.text[old.range.clone()] == theirs.text[new.range.clone()]
                    && at.wrapping_sub(old.range.start) != place.wrapping_sub(new.range.start);
                let found = (old.shown.clone(), format!("{} 的另一处", new.shown));
                (same && shared.is_none()).then_some(found)
            };
            // 多包或拆去几层的同时，又换掉了紧挨着的记号，看不出插入的内容该接在哪一个后面。
            let wrapped = || {
                let item = before.last().filter(|_| before.len() != after.len())?;
                let found = (item.shown.clone(), "另外写入的内容".into());
                (inserted && beside_edited(base, item, other, at)).then_some(found)
            };
            let found = moved(&before, &after, theirs, other);
            if let Some((before, after)) = found.or_else(shifted).or_else(wrapped) {
                return Some(Misplaced { at, before, after });
            }
        }
    }
    None
}
