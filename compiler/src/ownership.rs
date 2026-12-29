//! 按求值次序复核组合后的所有权。每次只跟踪一个槽，分支合流时
//! 取「可能已移交」。子句有自己的出口和捕获名。它的 next 在原来的
//! 词法环境中继续，复用同一槽的状态，不能复制外层的拥有权。
use crate::core::*;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

type Check<T> = Result<T, String>;
type Layers<'a> = BTreeMap<&'a Id, BTreeMap<&'a str, Vec<&'a Patch>>>;
type ContinueAt<'a> = dyn Fn(bool) -> Check<Outcomes> + 'a;

fn label(id: &Id) -> String {
    format!("{}::{}", id.pkg, id.key_name())
}

fn shadow(pattern: &Pattern, scope: &mut Visible) {
    match pattern {
        Pattern::Bind { slot } => {
            scope.remove(slot);
        }
        Pattern::Tag { payload, .. } | Pattern::Tuple { items: payload } => {
            for p in payload {
                shadow(p, scope);
            }
        }
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    Normal,
    Return(usize),
    Break(usize, u64),
    Continue(usize, u64),
}

type Outcomes = BTreeMap<Way, bool>;
type Visible = BTreeSet<String>;

fn join(to: &mut Outcomes, way: Way, moved: bool) {
    *to.entry(way).or_default() |= moved;
}

fn normal(moved: bool) -> Check<Outcomes> {
    Ok(Outcomes::from([(Way::Normal, moved)]))
}

fn then(mut result: Outcomes, step: &ContinueAt) -> Check<Outcomes> {
    if let Some(state) = result.remove(&Way::Normal) {
        for (way, moved) in step(state)? {
            join(&mut result, way, moved);
        }
    }
    Ok(result)
}

struct Window<'a> {
    body: &'a Body,
    owner: &'a Id,
    layers: &'a Layers<'a>,
    param: &'a str,
    implicit: bool,
    depth: usize,
    next: Option<&'a ContinueAt<'a>>,
    active: RefCell<Visible>,
}

impl Window<'_> {
    fn node(&self, key: &str) -> Check<&Node> {
        self.body
            .nodes
            .iter()
            .find(|n| n.key == key)
            .ok_or_else(|| format!("{}：缺少节点 {key}", label(self.owner)))
    }

    fn layers(&self, key: &str) -> &[&Patch] {
        self.layers
            .get(self.owner)
            .and_then(|l| l.get(key))
            .map_or(&[], Vec::as_slice)
    }

    fn entry(&self, moved: bool, visible: &Visible) -> Check<Outcomes> {
        self.weave(self.layers("$entry"), moved, visible, &|state| {
            let mut result = self.visit(&self.body.root, false, state, visible)?;
            if let Some(returned) = result.remove(&Way::Return(self.depth)) {
                join(&mut result, Way::Normal, returned);
            }
            Ok(result)
        })
    }

    fn weave(
        &self,
        layers: &[&Patch],
        moved: bool,
        visible: &Visible,
        base: &ContinueAt,
    ) -> Check<Outcomes> {
        let Some((&head, tail)) = layers.split_first() else {
            return base(moved);
        };
        if head.advice.is_adjustment() || matches!(head.advice, Advice::ExtraCase { .. }) {
            return self.weave(tail, moved, visible, base);
        }
        // 同一层可多次执行 next。状态只有「尚未移交、可能已移交」两种，
        // 各求一次，避免多层重复调用使静态检查指数展开。
        let cache = [OnceCell::new(), OnceCell::new()];
        let next = |state: bool| {
            cache[usize::from(state)]
                .get_or_init(|| self.weave(tail, state, visible, base))
                .clone()
        };
        self.advice(head, moved, visible, &next)
    }

    fn advice(
        &self,
        head: &Patch,
        moved: bool,
        visible: &Visible,
        next: &ContinueAt,
    ) -> Check<Outcomes> {
        let child = Window {
            body: head.body.as_ref().ok_or("通知缺少函数体")?,
            owner: &head.id,
            layers: self.layers,
            param: self.param,
            implicit: false,
            depth: self.depth + 1,
            next: Some(next),
            active: RefCell::default(),
        };
        let captures = visible.iter().map(|s| format!("host.{s}")).collect();
        let mut before = if let Some(test) = &head.when {
            child.visit(test, false, moved, &captures)?
        } else {
            normal(moved)?
        };
        let Some(moved) = before.remove(&Way::Normal) else {
            return Ok(before);
        };
        let entry = |state| child.entry(state, &captures);
        let mut result = match head.advice {
            Advice::Before => then(entry(moved)?, next)?,
            Advice::After | Advice::Map => then(next(moved)?, &entry)?,
            _ => entry(moved)?,
        };
        for (way, state) in before {
            join(&mut result, way, state);
        }
        if head.when.is_some() && !matches!(head.advice, Advice::ExtraCase { .. }) {
            for (way, moved) in next(moved)? {
                join(&mut result, way, moved);
            }
        }
        Ok(result)
    }

    fn visit(&self, id: &str, consumed: bool, moved: bool, visible: &Visible) -> Check<Outcomes> {
        if !self.active.borrow_mut().insert(id.into()) {
            return Err("拥有参数的通知节点有环".into());
        }
        let node = self.node(id)?;
        let layers = self.layers(id);
        let base = |state| self.plain(node, consumed, state, visible);
        let result = if layers.is_empty() {
            base(moved)?
        } else if matches!(
            node.op,
            Op::Apply { .. } | Op::Start { .. } | Op::Schedule { .. } | Op::CallFn
        ) {
            // 调用通知只包住施用，实参在进入它之前就完成移交。
            then(base(moved)?, &|state| {
                self.weave(layers, state, visible, &normal)
            })?
        } else if let Op::Bind { slot } | Op::Alias { slot } = &node.op
            && crate::lineage::temporary_projection(node, |id| self.node(id).ok()).is_none()
        {
            // 绑定通知不包含后面的作用域。
            let [init, scope] = node.edges.as_slice() else {
                return Err("绑定缺少初值或作用域".into());
            };
            let result = self.weave(layers, moved, visible, &|state| {
                self.visit(&init.child, init.r#use == Use::Consume, state, visible)
            })?;
            let mut bound = visible.clone();
            bound.remove(&slot.key);
            if matches!(node.op, Op::Alias { .. }) && self.aliases(&init.child, visible)? {
                bound.insert(slot.key.clone());
            }
            then(result, &|state| {
                self.visit(&scope.child, false, state, &bound)
            })?
        } else {
            self.weave(layers, moved, visible, &base)?
        };
        self.active.borrow_mut().remove(id);
        Ok(result)
    }
    fn aliases(&self, root: &str, visible: &Visible) -> Check<bool> {
        let mut node = self.node(root)?;
        let mut path = BTreeSet::new();
        while matches!(node.op, Op::Field { .. } | Op::Index | Op::Inside) {
            if !path.insert(&node.key) {
                return Err("别名投影有环".into());
            }
            node = self.node(&node.edges.first().ok_or("别名投影缺来源")?.child)?;
        }
        Ok(matches!(&node.op, Op::LocalPos { slot } if visible.contains(slot)))
    }

    fn plain(
        &self,
        node: &Node,
        consumed: bool,
        moved: bool,
        visible: &Visible,
    ) -> Check<Outcomes> {
        use Way::*;
        let id = &node.key;
        let child = |index: usize| {
            node.edges
                .get(index)
                .ok_or_else(|| format!("{id} 缺少第 {index} 条边"))
        };
        let mut exits = Outcomes::new();
        let edge = |index,
                    state: Option<bool>,
                    scope: &Visible,
                    exits: &mut Outcomes|
         -> Check<Option<bool>> {
            let Some(state) = state else { return Ok(None) };
            let child = child(index)?;
            let mut after = self.visit(&child.child, child.r#use == Use::Consume, state, scope)?;
            let normal = after.remove(&Normal);
            for (way, moved) in after {
                join(exits, way, moved);
            }
            Ok(normal)
        };
        let mut state = Some(moved);
        match &node.op {
            Op::Local { slot } | Op::LocalPos { slot } if visible.contains(slot) => {
                if moved {
                    return Err(format!("{}#{id}：拥有槽 {slot} 已移交", label(self.owner)));
                }
                if consumed && (slot != self.param || self.depth != 0) {
                    return Err(format!(
                        "{}#{id}：不能消耗借入的槽 {slot}",
                        label(self.owner)
                    ));
                }
                state = Some(consumed);
            }
            Op::Branch | Op::MatchOn { .. } | Op::Conditions { .. } | Op::AdvanceRow { .. } => {
                let prefix = if let Op::Conditions { checks } = &node.op {
                    checks.len()
                } else {
                    1
                };
                let mut matched = visible.clone();
                let mut failed = None;
                for index in 0..prefix {
                    state = edge(index, state, &matched, &mut exits)?;
                    failed = failed.max(state);
                    if let Op::Conditions { checks } = &node.op {
                        match &checks[index] {
                            Condition::Probe { slot } => {
                                let alias = self.aliases(&child(index)?.child, &matched)?;
                                matched.remove(&slot.key);
                                if alias {
                                    matched.insert(slot.key.clone());
                                }
                            }
                            Condition::Present { pattern } => {
                                shadow(pattern, &mut matched);
                            }
                            Condition::Test => (),
                        }
                    }
                }
                let mut normal = None;
                if matches!(node.op, Op::MatchOn { .. })
                    && let Some(state) = state
                {
                    // 新增分支在被检查值求完后参与匹配，不是包住整个 match 的通知。
                    for patch in self
                        .layers(id)
                        .iter()
                        .filter(|p| matches!(p.advice, Advice::ExtraCase { .. }))
                    {
                        let mut arm =
                            self.advice(patch, state, visible, &|_| Ok(Outcomes::new()))?;
                        normal = normal.max(arm.remove(&Normal));
                        for (way, moved) in arm {
                            join(&mut exits, way, moved);
                        }
                    }
                }
                for index in prefix..node.edges.len() {
                    let mut scope = visible.clone();
                    let mut entry = state;
                    match &node.op {
                        Op::Conditions { .. } if index == prefix => scope = matched.clone(),
                        Op::Conditions { .. } => entry = failed,
                        Op::MatchOn { patterns } => {
                            if let Some(pattern) = patterns.get(index - prefix) {
                                shadow(pattern, &mut scope);
                            }
                        }
                        Op::AdvanceRow { slots, .. } if index == prefix => {
                            scope.retain(|name| !slots.iter().any(|slot| slot.key == *name))
                        }
                        _ => (),
                    }
                    normal = normal.max(edge(index, entry, &scope, &mut exits)?);
                }
                if let Op::AdvanceRow { pattern, .. } = &node.op
                    && !matches!(pattern, Pattern::Any | Pattern::Bind { .. })
                {
                    normal = normal.max(state);
                }
                state = normal;
            }
            Op::Loop => {
                let mut header = moved;
                state = None;
                loop {
                    let mut body = Outcomes::new();
                    let normal = edge(0, Some(header), visible, &mut body)?;
                    let back = normal.max(body.remove(&Continue(self.depth, 0)));
                    state = state.max(body.remove(&Break(self.depth, 0)));
                    for (way, moved) in body {
                        join(
                            &mut exits,
                            match way {
                                Break(who, depth) if who == self.depth => Break(who, depth - 1),
                                Continue(who, depth) if who == self.depth => {
                                    Continue(who, depth - 1)
                                }
                                other => other,
                            },
                            moved,
                        );
                    }
                    if back != Some(true) || header {
                        break;
                    }
                    header = true;
                }
            }
            Op::WithScope { on_exit } | Op::DeferScope { on_exit } => {
                let mut body = Outcomes::new();
                if let Some(normal) = edge(0, state, visible, &mut body)? {
                    join(&mut body, Normal, normal);
                }
                state = None;
                for (way, moved) in body {
                    let reason = match way {
                        Normal => Exit::Normal,
                        Return(_) => Exit::Returned,
                        Break(..) => Exit::Broken,
                        Continue(..) => Exit::Continued,
                    };
                    let after = if on_exit.contains(&reason) {
                        edge(1, Some(moved), visible, &mut exits)?
                    } else {
                        Some(moved)
                    };
                    if let Some(after) = after {
                        join(&mut exits, way, after);
                    }
                }
            }
            _ => {
                for index in 0..node.edges.len() {
                    let mut scope = visible.clone();
                    if index == 1
                        && let Op::Bind { slot } | Op::Alias { slot } = &node.op
                    {
                        scope.remove(&slot.key);
                        if matches!(node.op, Op::Alias { .. })
                            && self.aliases(&child(0)?.child, visible)?
                        {
                            scope.insert(slot.key.clone());
                        }
                    }
                    state = edge(index, state, &scope, &mut exits)?;
                }
                if let Some(moved) = state {
                    match &node.op {
                        Op::Next { replace }
                            if self.implicit && !replace.iter().any(|name| name == self.param) =>
                        {
                            if moved {
                                return Err(format!(
                                    "{}#{id}：下层窗口重复移交 {}",
                                    label(self.owner),
                                    self.param
                                ));
                            }
                            state = Some(true);
                        }
                        Op::Next { .. } if self.next.is_some() => {
                            let mut lower = self.next.unwrap()(moved)?;
                            state = lower.remove(&Normal);
                            for (way, moved) in lower {
                                join(&mut exits, way, moved);
                            }
                        }
                        Op::Ret => {
                            join(&mut exits, Return(self.depth), moved);
                            state = None;
                        }
                        Op::Brk { depth } => {
                            join(&mut exits, Break(self.depth, *depth), moved);
                            state = None;
                        }
                        Op::Cont { depth } => {
                            join(&mut exits, Continue(self.depth, *depth), moved);
                            state = None;
                        }
                        _ => (),
                    }
                }
            }
        }
        if let Some(state) = state {
            join(&mut exits, Normal, state);
        }

        Ok(exits)
    }
}

impl Body {
    /// 该体移交的整槽，包括用 move 显式交出的普通值形参。
    pub fn transferred_slots(&self) -> BTreeSet<&str> {
        let consumed = self
            .nodes
            .iter()
            .flat_map(|n| &n.edges)
            .filter(|e| e.r#use == Use::Consume)
            .map(|e| e.child.as_str())
            .collect::<BTreeSet<_>>();
        self.nodes
            .iter()
            .filter_map(|node| match &node.op {
                Op::LocalPos { slot } if consumed.contains(node.key.as_str()) => {
                    Some(slot.as_str())
                }
                _ => None,
            })
            .collect()
    }
}

fn check_body(
    owner: &Id,
    api: &Interface,
    body: &Body,
    clause: Option<&Patch>,
    layers: &Layers,
) -> Check<()> {
    let used = body.transferred_slots();
    let tracked = |slot: &Slot| slot.mode == Mode::Own || used.contains(slot.key.as_str());
    for param in api.params.iter().filter(|s| tracked(s)) {
        let mut visible = Visible::from([param.key.clone()]);
        if clause.is_some_and(|p| p.target.key == "$entry") {
            visible.insert(format!("host.{}", param.key));
        }
        let window = Window {
            body,
            owner,
            layers,
            param: &param.key,
            implicit: param.mode == Mode::Own,
            depth: 0,
            next: None,
            active: RefCell::default(),
        };
        if let Some(patch) = clause {
            let result = window.entry(
                matches!(patch.advice, Advice::After | Advice::Map),
                &visible,
            )?;
            if result.get(&Way::Normal) == Some(&true) && patch.advice == Advice::Before {
                return Err(format!(
                    "{}：前置通知已消耗下层拥有槽 {}",
                    label(owner),
                    param.key
                ));
            }
        } else {
            // 函数边界每次进入都取得一组新的实参。其内部节点共享这组槽。
            window.visit(&body.root, false, false, &visible)?;
        }
    }
    for binding in &body.nodes {
        let Op::Bind { slot } = &binding.op else {
            continue;
        };
        if !tracked(slot) {
            continue;
        }
        let scope = binding.edges.get(1).ok_or("拥有槽绑定缺少作用域")?;
        let window = Window {
            body,
            owner,
            layers,
            param: &slot.key,
            implicit: false,
            depth: 0,
            next: None,
            active: RefCell::default(),
        };
        window.visit(
            &scope.child,
            false,
            false,
            &Visible::from([slot.key.clone()]),
        )?;
    }
    Ok(())
}

/// 由编译器或装载器传入已按偏序排好、去掉静态关闭层的通知。
pub fn check_ownership<'a>(
    decls: impl IntoIterator<Item = &'a Decl>,
    patches: impl IntoIterator<Item = &'a Patch>,
) -> Check<()> {
    let patches = patches.into_iter().collect::<Vec<_>>();
    if patches.is_empty() {
        return Ok(());
    }
    crate::core::patch_roots(patches.iter().copied())?;
    let mut layers = Layers::new();
    for patch in &patches {
        layers
            .entry(&patch.target.decl)
            .or_default()
            .entry(&patch.target.key)
            .or_default()
            .push(*patch);
    }
    for patch in patches {
        if let Some(body) = &patch.body {
            check_body(&patch.id, &patch.api, body, Some(patch), &layers)?
        }
    }
    for decl in decls {
        if layers
            .get(&decl.id)
            .is_some_and(|sites| sites.keys().any(|site| *site != "$entry"))
            && let Some(body) = &decl.body
        {
            check_body(&decl.id, &decl.api, body, None, &layers)?;
        }
    }
    Ok(())
}
