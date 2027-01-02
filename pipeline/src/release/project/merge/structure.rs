//! 双方都改过的文件按记号合并，文字重复时可以对错位置。合并结果再按语法树核对一次：实参以落到的
//! 形参对应，字段以名字、分支以模式对应，与它们的次序无关。一处只有一侧改过时，结果须与那一侧
//! 相同。两侧都改写、按结构对应不上的部分留给 labels 按位置核对。
use super::{SourceFile, declared, labels};
use faux::ast::{DeclKind, NodeId, Type};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

/// 归一后的语法树。比较时不看它在原文中的位置。
struct Tree {
    span: Option<Range<usize>>,
    /// 里面各项的名字属于谁：调用写被调者，`#` 标签写标签。换了以后各项不能再按名字对应。
    owner: Option<String>,
    shape: Shape,
}

impl From<Shape> for Tree {
    fn from(shape: Shape) -> Self {
        Self {
            span: None,
            owner: None,
            shape,
        }
    }
}

#[derive(PartialEq)]
enum Shape {
    Leaf(Value),
    Node(BTreeMap<String, Tree>),
    /// 各项按名字对应。实参和字段按写下的次序求值，分支按次序匹配，次序也要比较。
    Named(BTreeMap<String, Tree>, Vec<String>),
    List(Vec<Tree>),
    /// 合并结果中的调用，不知道实参落到哪些形参。
    Unknown,
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.shape == other.shape
    }
}

impl Tree {
    fn known(&self) -> bool {
        match &self.shape {
            Shape::Leaf(_) => true,
            Shape::Unknown => false,
            Shape::Node(items) | Shape::Named(items, _) => items.values().all(Tree::known),
            Shape::List(items) => items.iter().all(Tree::known),
        }
    }
}

/// 双方怎样理解同样的写法。合并结果没有检查过，它的调用和模式按写法在这里查。
#[derive(Default)]
struct Meanings {
    /// 被调者的写法 → 按位置接收的形参。双方不同时不再使用。
    callees: BTreeMap<(String, String), Option<Vec<String>>>,
    patterns: BTreeMap<(String, String), Option<String>>,
}

struct Builder<'a> {
    ranges: &'a faux::SourceRanges,
    state: &'a HashMap<NodeId, Type>,
    /// 检查过的一侧。
    known: Option<labels::Known>,
    meanings: &'a mut Meanings,
    /// 正在处理的声明。同样的写法在别的声明里可以指别的函数。
    scope: String,
}

fn plain(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields = fields
                .iter()
                .filter(|(key, _)| *key != "id" && *key != "pos");
            fields
                .map(|(key, value)| (key.clone(), plain(value)))
                .collect()
        }
        Value::Array(items) => items.iter().map(plain).collect(),
        value => value.clone(),
    }
}

impl Builder<'_> {
    fn tree(&mut self, value: &Value, owner: Option<NodeId>) -> Tree {
        let id = labels::id::<NodeId>(value);
        let span = id.and_then(|id| self.ranges.nodes.get(&id).cloned());
        let owner = id.or(owner);
        // 表达式和语句的 `#` 标签。
        let mark = value.get("label").and_then(Value::as_str);
        let shape = match value {
            Value::Object(fields) => {
                let mut items = BTreeMap::new();
                for (key, item) in fields {
                    let tree = match key.as_str() {
                        "id" | "pos" | "name_pos" => continue,
                        "Call" => self.call(item, owner),
                        "Int" | "Decimal" => number(item),
                        // 记下的是 `linear` 所在的行列。
                        "linear" => Shape::Leaf(json!(!item.is_null())).into(),
                        "fields" => self.pairs(item, owner),
                        "arms" => self.arms(item, owner),
                        "params" => self.params(item, owner),
                        _ => self.tree(item, owner),
                    };
                    items.insert(key.clone(), tree);
                }
                if let Some(ty) = id.and_then(|id| self.state.get(&id)) {
                    let ty = self.tree(&json!(ty), None);
                    items.insert("state".into(), ty);
                }
                Shape::Node(items)
            }
            Value::Array(items) => {
                Shape::List(items.iter().map(|item| self.tree(item, owner)).collect())
            }
            value => Shape::Leaf(value.clone()),
        };
        Tree {
            span,
            owner: mark.map(str::to_owned),
            shape,
        }
    }

    fn call(&mut self, call: &Value, owner: Option<NodeId>) -> Tree {
        let written = (self.scope.clone(), plain(&call["callee"]).to_string());
        let args = labels::array(&call["args"]);
        let mut target = None;
        let taken = if let Some(known) = &self.known {
            let info = owner.and_then(|call| known.calls.get(&call));
            target = info.map(|info| info.callee.clone());
            let params = info.map(|info| info.params.clone()).unwrap_or_default();
            let known = self.meanings.callees.entry(written);
            let known = known.or_insert_with(|| Some(params.clone()));
            // 末尾新增的形参不改变原有各位。
            *known = known.take().and_then(|known| {
                let longer = if known.len() < params.len() {
                    &params
                } else {
                    &known
                };
                let same = longer.starts_with(&known) && longer.starts_with(&params);
                same.then(|| longer.clone())
            });
            info.map(|info| info.taken.clone()).unwrap_or_default()
        } else {
            match self.meanings.callees.get(&written) {
                Some(Some(params)) => params.iter().cloned().map(Some).collect(),
                _ => {
                    return Shape::Unknown.into();
                }
            }
        };
        // 检查过的一侧按实参逐个给出形参。合并结果只知道形参的先后，写了名字的实参不占位置。
        let mut position = 0;
        let names = args.iter().enumerate().map(|(at, arg)| {
            let written = arg["label"].as_str().map(str::to_owned);
            let at = if self.known.is_some() { at } else { position };
            position += usize::from(written.is_none());
            written.or_else(|| taken.get(at).cloned().flatten())
        });
        let names = names.collect::<Option<Vec<_>>>();
        let values = args.iter().map(|arg| self.tree(&arg["value"], owner));
        let values = values.collect::<Vec<_>>();
        // 间接调用和内建操作没有形参名，只有先后。
        let args = match names {
            Some(names) => named(names.into_iter().zip(values).collect()),
            None => Shape::List(values).into(),
        };
        let items = [
            ("callee".to_owned(), self.tree(&call["callee"], owner)),
            (
                "const_args".to_owned(),
                self.tree(&call["const_args"], owner),
            ),
            ("args".to_owned(), args),
        ];
        Tree {
            owner: target,
            ..Shape::Node(items.into()).into()
        }
    }

    // 构造和 `with` 的字段写作名字和值。声明中的字段也有名字。
    fn pairs(&mut self, items: &Value, owner: Option<NodeId>) -> Tree {
        let pairs = labels::array(items).iter().map(|item| match item {
            Value::Array(pair) if pair.len() == 2 => (
                pair[0].as_str().unwrap_or_default().to_owned(),
                self.tree(&pair[1], owner),
            ),
            item => (
                item["name"].as_str().unwrap_or_default().to_owned(),
                self.tree(item, owner),
            ),
        });
        named(pairs.collect())
    }

    fn params(&mut self, items: &Value, owner: Option<NodeId>) -> Tree {
        let params = labels::array(items).iter().map(|item| {
            let name = item["binder"]["name"].as_str().or(item["name"].as_str());
            (name.unwrap_or_default().to_owned(), self.tree(item, owner))
        });
        named(params.collect())
    }

    fn arms(&mut self, items: &Value, owner: Option<NodeId>) -> Tree {
        let mut arms = vec![];
        for arm in labels::array(items) {
            let written = (self.scope.clone(), plain(&arm["pattern"]).to_string());
            let pattern = if let Some(known) = &self.known {
                let pattern = known.pattern(&arm["pattern"]).to_string();
                let known = self.meanings.patterns.entry(written);
                let known = known.or_insert_with(|| Some(pattern.clone()));
                if known.as_ref() != Some(&pattern) {
                    *known = None;
                }
                pattern
            } else if let Some(Some(pattern)) = self.meanings.patterns.get(&written) {
                pattern.clone()
            } else {
                return Shape::Unknown.into();
            };
            arms.push((pattern, self.tree(arm, owner)));
        }
        named(arms)
    }
}

// 同一个数可以有几种写法。
fn number(value: &Value) -> Tree {
    let digits = value.as_str().unwrap_or_default().replace('_', "");
    Shape::Leaf(json!(digits)).into()
}

// 名字重复时只能按先后比较。
fn named(items: Vec<(String, Tree)>) -> Tree {
    let order = items
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let shape = match order.iter().collect::<BTreeSet<_>>().len() == items.len() {
        true => Shape::Named(items.into_iter().collect(), order),
        false => Shape::List(items.into_iter().map(|(_, item)| item).collect()),
    };
    shape.into()
}

// 两项是不是同一种写法，例如都是赋值。
fn alike(a: &Tree, b: &Tree) -> bool {
    match (&a.shape, &b.shape) {
        (Shape::Node(a), Shape::Node(b)) => {
            let form = |items: &BTreeMap<String, Tree>| match items.get("kind") {
                Some(Tree {
                    shape: Shape::Node(kind),
                    ..
                }) => kind.keys().cloned().collect(),
                _ => items.keys().cloned().collect::<Vec<_>>(),
            };
            form(a) == form(b)
        }
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

// a 的各项在 b 中的对应，先后不变。优先取逐项相同的，其次是同一种写法的改写。
fn paired(a: &[Tree], b: &[Tree]) -> Vec<Option<usize>> {
    aligned([a.len(), b.len()], |i, j| {
        match (a[i] == b[j], alike(&a[i], &b[j])) {
            (true, _) => 3,
            (_, true) => 1,
            _ => 0,
        }
    })
}

// 改写一份重复语句，与插入一条再删去另一份，可能得到相同的原文。逐个检查保留了同样多份的
// 对应方式。只需找到两个不同的落点，不必存下每种对应的整张表。
fn alternatives(
    a: &[Tree],
    b: &[Tree],
    first: &[Option<usize>],
    mut check: impl FnMut(&[Option<usize>]) -> Option<usize>,
) -> Option<usize> {
    let (n, m) = (a.len(), b.len());
    for (at, item) in a.iter().enumerate() {
        let places = |items: &[Tree]| {
            let places = items.iter().enumerate().filter(|(_, other)| *other == item);
            places.map(|(at, _)| at).collect::<Vec<_>>()
        };
        let (from, to) = (places(a), places(b));
        let kept = from.iter().map(|i| first[*i]);
        // 每种语句只看一次。各份都没有动过时不会有别的读法。
        if from[0] != at
            || to.is_empty()
            || from.len().max(to.len()) < 2
            || kept.eq(to.iter().copied().map(Some))
        {
            continue;
        }
        let score = |i: usize, j: usize| match a[i] == b[j] {
            true => 3,
            false => u32::from(a[i] != *item && alike(&a[i], &b[j])),
        };
        let back = |i: usize, j: usize| score(n - 1 - i, m - 1 - j);
        let (after, before) = (totals([n, m], score), totals([n, m], back));
        for (i, j) in from.iter().flat_map(|i| to.iter().map(move |j| (*i, *j))) {
            let total = before[n - i][m - j] + 3 + after[i + 1][j + 1];
            if first[i] == Some(j) || total < after[0][0] {
                continue;
            }
            let mut reading = vec![None; n];
            reading[i] = Some(j);
            for (i, j) in follow(&before, [n - i, m - j], back) {
                reading[n - 1 - i] = Some(m - 1 - j);
            }
            for (i, j) in follow(&after, [i + 1, j + 1], score) {
                reading[i] = Some(j);
            }
            if let Some(at) = check(&reading) {
                return Some(at);
            }
        }
    }
    None
}

// own 的改动在 other 中是否有不同的落点。若另一侧删掉改写的那一份、或双方在同处插入，
// 这种对应本来就冲突，不参与比较。
fn unsettled(
    a: &[Tree],
    own: &[Tree],
    other: &[Tree],
    mine: &[Option<usize>],
    theirs: &[Option<usize>],
) -> Option<usize> {
    let mut changes = Vec::new();
    let mut inserts = Vec::new();
    for (i, old) in a.iter().enumerate() {
        let Some(new) = mine[i].map(|to| &own[to]).filter(|new| *new != old) else {
            continue;
        };
        if !theirs[i].is_some_and(|to| other[to] == *new) {
            changes.push((i, theirs[i]));
        }
    }
    let gap = |reading: &[Option<usize>], start: usize, end: usize| {
        let left = reading[..start].iter().rev().flatten().next();
        let right = reading[end..].iter().flatten().next();
        let to = right.copied().unwrap_or(other.len());
        (left.map_or(0, |at| at + 1) == to).then_some(to)
    };
    for (x, new) in own.iter().enumerate() {
        if mine.contains(&Some(x)) {
            continue;
        }
        let before = mine.iter().rposition(|to| to.is_some_and(|to| to < x));
        let after = mine.iter().position(|to| to.is_some_and(|to| to > x));
        let Some(at) = before.or(after) else { continue };
        // 多写一份相同的语句，写在哪一份旁边没有区别。
        if before.into_iter().chain(after).any(|i| a[i] == *new) {
            continue;
        }
        // 连续的相同语句旁边多了一条同类语句。也可能是多写了一份原句，再改了首尾的一份。
        // 另一侧改过这段中的某一份时，两种解释会改变改动的位置。
        for i in before.into_iter().chain(after) {
            let item = &a[i];
            if !alike(item, new) {
                continue;
            }
            let lo = a[..i].iter().rposition(|s| s != item).map_or(0, |j| j + 1);
            let hi = i + a[i..].iter().take_while(|s| *s == item).count();
            if hi - lo > 1
                && (lo..hi).all(|j| mine[j].is_some_and(|at| own[at] == *item))
                && let Some(j) = (lo..hi).find(|&j| theirs[j].is_some_and(|at| other[at] != *item))
            {
                return Some(j);
            }
        }
        let start = before.map_or(0, |i| i + 1);
        let end = after.unwrap_or(a.len());
        inserts.push((at, start, end, gap(theirs, start, end)));
    }
    if changes.is_empty() && inserts.is_empty() {
        return None;
    }
    alternatives(a, other, theirs, |reading| {
        for (at, first) in &mut changes {
            if let Some(to) = reading[*at]
                && *first.get_or_insert(to) != to
            {
                return Some(*at);
            }
        }
        for (at, start, end, first) in &mut inserts {
            if let Some(to) = gap(reading, *start, *end)
                && *first.get_or_insert(to) != to
            {
                return Some(*at);
            }
        }
        None
    })
}

/// 两个列表中先后不变、总分最高的对应，0 分的两项不能对应。同分时先略去前一个列表中靠前的项。
pub(in crate::release::project) fn aligned(
    [a, b]: [usize; 2],
    score: impl Fn(usize, usize) -> u32,
) -> Vec<Option<usize>> {
    let mut result = vec![None; a];
    for (i, j) in follow(&totals([a, b], &score), [0, 0], &score) {
        result[i] = Some(j);
    }
    result
}

// 从各处起到两个列表末尾的最高总分。
fn totals([a, b]: [usize; 2], score: impl Fn(usize, usize) -> u32) -> Vec<Vec<u32>> {
    let mut best = vec![vec![0u32; b + 1]; a + 1];
    for i in (0..a).rev() {
        for j in (0..b).rev() {
            let paired = match score(i, j) {
                0 => 0,
                score => best[i + 1][j + 1] + score,
            };
            best[i][j] = paired.max(best[i + 1][j]).max(best[i][j + 1]);
        }
    }
    best
}

// 从一处起取得最高总分的各对。
fn follow(
    best: &[Vec<u32>],
    [mut i, mut j]: [usize; 2],
    score: impl Fn(usize, usize) -> u32,
) -> Vec<(usize, usize)> {
    let mut pairs = vec![];
    while i + 1 < best.len() && j + 1 < best[i].len() {
        let score = score(i, j);
        if score > 0 && best[i][j] == best[i + 1][j + 1] + score {
            pairs.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[i][j] == best[i + 1][j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// 合并结果中与双方写下的不同的一处。
pub(super) struct Wrong {
    /// 在基础原文中的位置。
    pub(super) at: usize,
    /// 所在的声明和依次经过的各项。
    pub(super) path: String,
    /// 整条声明已被一侧删去。另一侧只是挪动了它时，文字可以合到一起，但它要么成为新的声明，要么
    /// 抹掉对方的删除。
    pub(super) withdrawn: bool,
    /// 这里有几份相同的语句，看不出双方的改动各在哪一份上。
    pub(super) repeated: bool,
}

struct Walk {
    path: Vec<String>,
    at: usize,
    /// 两侧都改写、按结构对应不上的部分在基础原文中的区间。
    unclear: Vec<Range<usize>>,
    /// 外层最近的有区间的节点。
    outer: Range<usize>,
}

impl Walk {
    fn wrong(&self) -> Wrong {
        let path = self.path.iter().map(|name| match name.as_bytes() {
            // 归一后的模式不是作者的写法。
            [b'[' | b'"' | b'{', ..] => "一个分支",
            _ => name.as_str(),
        });
        let path = path.collect::<Vec<_>>().join(" 中的 ");
        Wrong {
            at: self.at,
            path,
            withdrawn: false,
            repeated: false,
        }
    }

    // 只有一侧改过，结果须与那一侧相同。有不知道含义的写法时没有定论，由位置规则核对。
    fn expect(&mut self, merged: &Tree, side: &Tree) -> Result<(), Wrong> {
        if merged == side {
            return Ok(());
        }
        if merged.known() {
            return Err(self.wrong());
        }
        self.unclear.push(self.outer.clone());
        Ok(())
    }

    fn compare(
        &mut self,
        old: &Tree,
        left: &Tree,
        right: &Tree,
        merged: &Tree,
    ) -> Result<(), Wrong> {
        let outer = self.outer.clone();
        if let Some(span) = &old.span {
            (self.at, self.outer) = (span.start, span.clone());
        }
        let result = self.shape(old, left, right, merged);
        self.outer = outer;
        result
    }

    fn shape(&mut self, old: &Tree, left: &Tree, right: &Tree, merged: &Tree) -> Result<(), Wrong> {
        if left == old || left == right {
            return self.expect(merged, right);
        }
        if right == old {
            return self.expect(merged, left);
        }
        // 一侧换了被调者或标签，里面的各项不能再按名字对应。
        if left.owner != old.owner || right.owner != old.owner {
            self.unclear.push(self.outer.clone());
            return Ok(());
        }
        use Shape::{List, Named, Node};
        match [&old.shape, &left.shape, &right.shape, &merged.shape] {
            [Node(a), Node(b), Node(c), Node(d)]
                if [b, c, d].iter().all(|items| items.keys().eq(a.keys())) =>
            {
                for (key, old) in a {
                    if key == "stmts" {
                        self.settled(old, &b[key], &c[key], &d[key])?;
                    }
                    self.compare(old, &b[key], &c[key], &d[key])?;
                }
            }
            [Named(a, first), Named(b, x), Named(c, y), Named(d, last)] => {
                // 次序只能由一侧决定。
                let order = match (x == first || x == y, y == first) {
                    (true, _) => Some(y),
                    (_, true) => Some(x),
                    _ => None,
                };
                match order {
                    Some(order) if order != last => return Err(self.wrong()),
                    Some(_) => (),
                    None => self.unclear.push(self.outer.clone()),
                }
                let names = [a, b, c, d].into_iter().flat_map(BTreeMap::keys);
                for name in names.collect::<BTreeSet<_>>() {
                    self.path.push(name.clone());
                    self.item([a, b, c, d].map(|items| items.get(name)))?;
                    self.path.pop();
                }
            }
            [List(a), List(b), List(c), List(d)] => {
                // 一侧改过的一项，另一侧即使挪了位置也没有改它，结果里就应有改过的那一份，原来的
                // 不再留下。别处可以有同样的写法，所以按份数比较。
                let count = |items: &[Tree], item: &Tree| {
                    items.iter().filter(|other| *other == item).count()
                };
                for (own, other) in [(b, c), (c, b)] {
                    let pairs = a.iter().zip(paired(a, own));
                    let pairs = pairs.map(|(old, now)| (old, now.map(|at| &own[at])));
                    let pairs = pairs.collect::<Vec<_>>();
                    let untouched = |old: &Tree| count(other, old) >= count(a, old);
                    for &(old, now) in pairs.iter().filter(|(old, _)| untouched(old)) {
                        let kept = count(own, old);
                        let left = kept + count(other, old) - count(a, old);
                        let stays = kept < count(a, old) && count(d, old) > left;
                        let lost = now.filter(|now| *now != old).is_some_and(|now| {
                            let to = pairs.iter().filter(|(_, other)| *other == Some(now));
                            let (same, changed) = to.partition::<Vec<_>, _>(|(old, _)| *old == now);
                            let changed = changed.iter().filter(|(old, _)| untouched(old)).count();
                            // 原来就有的各份，另一侧可能删改了几份。
                            let removed = count(a, now).saturating_sub(count(other, now));
                            count(d, now) < changed + same.len().saturating_sub(removed)
                        });
                        if stays || lost && merged.known() {
                            self.at = old.span.as_ref().map_or(self.at, |span| span.start);
                            return Err(self.wrong());
                        }
                    }
                }
                let (left, right) = (paired(a, b), paired(a, c));
                let (by_left, by_right) = (paired(b, d), paired(c, d));
                for (at, old) in a.iter().enumerate() {
                    let found = left[at].zip(right[at]).and_then(|(x, y)| {
                        let to = by_left[x].filter(|to| by_right[y] == Some(*to))?;
                        Some((&b[x], &c[y], &d[to]))
                    });
                    match found {
                        Some((left, right, merged)) => self.compare(old, left, right, merged)?,
                        None => self
                            .unclear
                            .push(old.span.clone().unwrap_or(self.outer.clone())),
                    }
                }
            }
            _ => self.unclear.push(self.outer.clone()),
        }
        Ok(())
    }

    // 双方都改过的一段语句里有几份相同时，各自的改动须有唯一的去处。
    fn settled(
        &mut self,
        old: &Tree,
        left: &Tree,
        right: &Tree,
        merged: &Tree,
    ) -> Result<(), Wrong> {
        let [
            Shape::List(a),
            Shape::List(b),
            Shape::List(c),
            Shape::List(d),
        ] = [old, left, right, merged].map(|tree| &tree.shape)
        else {
            return Ok(());
        };
        if left == old || right == old || left == right {
            return Ok(());
        }
        // 换位和首尾增删可能让一份语句消失，即使两边都没有减少它的份数。
        if merged.known() {
            for (i, item) in a.iter().enumerate() {
                if a[..i].contains(item) {
                    continue;
                }
                let count = |items: &[Tree]| items.iter().filter(|x| *x == item).count();
                let n = count(a);
                if count(d) < n && count(b) >= n && count(c) >= n {
                    self.at = item.span.as_ref().map_or(self.at, |span| span.start);
                    return Err(self.wrong());
                }
            }
        }
        let (x, y) = (paired(a, b), paired(a, c));
        let Some(at) = unsettled(a, b, c, &x, &y).or_else(|| unsettled(a, c, b, &y, &x)) else {
            return Ok(());
        };
        self.at = a[at].span.as_ref().map_or(self.at, |span| span.start);
        Err(Wrong {
            repeated: true,
            ..self.wrong()
        })
    }

    // 有名字的一项，可以只在其中几份里出现。
    fn item(&mut self, [old, left, right, merged]: [Option<&Tree>; 4]) -> Result<(), Wrong> {
        let same = |a: Option<&Tree>, b: Option<&Tree>| match (a, b) {
            (Some(a), Some(b)) => a == b,
            (a, b) => a.is_none() && b.is_none(),
        };
        if let (Some(old), Some(left), Some(right), Some(merged)) = (old, left, right, merged) {
            return self.compare(old, left, right, merged);
        }
        // 一侧增删的项，另一侧没有动过。
        let side = match (same(left, old) || same(left, right), same(right, old)) {
            (true, _) => right,
            (_, true) => left,
            _ => return Err(self.wrong()),
        };
        match (side, merged) {
            (Some(side), Some(merged)) => self.expect(merged, side),
            (None, None) => Ok(()),
            _ => Err(self.wrong()),
        }
    }
}

// 顶层声明的名字和语法树。重名的声明各有几份，不能对应。renamed 把改过的名字换回基础版的。
fn trees(
    source: &SourceFile,
    known: Option<labels::Known>,
    meanings: &mut Meanings,
    renamed: &[&BTreeMap<String, String>],
) -> Result<BTreeMap<String, Vec<Tree>>, String> {
    let (file, ranges) = faux::parse_with_ranges(&source.text)?;
    let named = |decl: &faux::ast::Decl, range| declared(decl, &ranges, &source.text, range);
    let mut headers = BTreeMap::new();
    for (decl, range) in file.decls.iter().zip(&ranges.decls) {
        if let DeclKind::Impl { name, .. } = &decl.kind {
            headers.extend(named(decl, range).map(|header| (name.clone(), header)));
        }
    }
    let decls = file
        .decls
        .iter()
        .zip(&ranges.decls)
        .filter_map(|(decl, range)| {
            let mut value = json!(decl);
            let name = match &decl.kind {
                DeclKind::Impl { methods, .. } => {
                    // 未命名的实现按位置取名，前面多一条声明就会变。
                    let item = &mut value["kind"]["Impl"];
                    let methods = methods.iter().map(|(name, _)| name);
                    item["name"] = Value::Null;
                    item["methods"] = json!(methods.collect::<Vec<_>>());
                    named(decl, range)?
                }
                DeclKind::Routine(routine) if routine.implementation.is_some() => {
                    // 符号写作 `实现名.方法`，换成实现的声明头。
                    let owner = routine.implementation.as_ref()?;
                    let name = routine.name.join(".");
                    let method = name.strip_prefix(owner.as_str())?;
                    let item = &mut value["kind"]["Routine"];
                    (item["name"], item["implementation"]) = (json!(method), json!(true));
                    format!("{}{method}", headers.get(owner)?)
                }
                _ => named(decl, range)?,
            };
            Some((name, range.clone(), value))
        });
    let apps = file.applications.iter().zip(&ranges.applications);
    let apps = apps.map(|((_, app), range)| {
        let name = format!("{} {}", app.form, app.routine.name.join("."));
        (name, range.clone(), json!(app))
    });
    let mut result = BTreeMap::<String, Vec<Tree>>::new();
    let mut builder = Builder {
        ranges: &ranges,
        state: &file.state_args,
        known,
        meanings,
        scope: String::new(),
    };
    for (name, range, value) in decls.chain(apps) {
        let mut renamed = renamed.iter().filter_map(|names| names.get(&name));
        let name = renamed.next().cloned().unwrap_or(name);
        builder.scope.clone_from(&name);
        let tree = builder.tree(&value, None);
        let tree = Tree {
            span: Some(range),
            ..tree
        };
        result.entry(name).or_default().push(tree);
    }
    Ok(result)
}

/// 核对一个双方都改过的文件。files 依次为基础版、当前版和草稿。返回按结构对应不上、还要按位置核对
/// 的区间，或者合并结果中与双方写下的不同的一处。renamed 依次是当前版和草稿改过的函数名，从现在的
/// 名字到基础版的名字。
pub(super) fn check(
    files: [&SourceFile; 3],
    known: [labels::Known; 3],
    merged: &SourceFile,
    renamed: &[BTreeMap<String, String>; 2],
) -> Result<Result<Vec<Range<usize>>, Wrong>, String> {
    let mut meanings = Meanings::default();
    let [a, b, c] = known;
    // 合并结果中的写法来自当前版和草稿。
    let [x, y] = renamed;
    let old = trees(files[0], Some(a), &mut Meanings::default(), &[])?;
    let left = trees(files[1], Some(b), &mut meanings, &[x])?;
    let right = trees(files[2], Some(c), &mut meanings, &[y])?;
    let result = trees(merged, None, &mut meanings, &[x, y])?;
    let all = [&old, &left, &right, &result];
    let names = all.into_iter().flat_map(BTreeMap::keys);
    let mut walk = Walk {
        path: vec![],
        at: 0,
        unclear: vec![],
        outer: 0..0,
    };
    for name in names.collect::<BTreeSet<_>>() {
        let found = all.map(|trees| trees.get(name).map_or(&[][..], Vec::as_slice));
        if found.iter().any(|trees| trees.len() > 1) {
            walk.unclear
                .extend(found[0].iter().filter_map(|tree| tree.span.clone()));
            continue;
        }
        let trees = found.map(<[Tree]>::first);
        let span = trees[0].and_then(|tree| tree.span.clone());
        (walk.at, walk.outer) = span.map_or((0, 0..0), |span| (span.start, span));
        walk.path = vec![name.clone()];
        if let Err(mut wrong) = walk.item(trees) {
            wrong.withdrawn = matches!(
                trees,
                [Some(_), None, _, Some(_)] | [Some(_), _, None, Some(_)]
            );
            return Ok(Err(wrong));
        }
    }
    Ok(Ok(walk.unclear))
}
