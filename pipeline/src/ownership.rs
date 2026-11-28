use crate::composition::names;
use crate::link::{Check, key};
use faux::core::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way { Normal, Return, Break(u64), Continue(u64) }

type Outcomes = BTreeMap<Way, bool>;
type Visible = BTreeSet<String>;

fn join(to: &mut Outcomes, way: Way, moved: bool) {
    *to.entry(way).or_default() |= moved;
}

struct Window<'a> { body: &'a Body, patch: &'a Patch, param: &'a str, implicit: bool }

impl Window<'_> {
    fn aliases(&self, root: &str, visible: &Visible) -> Check<bool> {
        let mut node = crate::stage::node(&self.body.nodes, root)?;
        let mut path = BTreeSet::new();
        while matches!(node.op, Op::Field { .. } | Op::Index | Op::Inside) {
            if !path.insert(&node.key) { return Err("别名投影有环".into()); }
            node = crate::stage::node(&self.body.nodes, &node.edges.first().ok_or("别名投影缺来源")?.child)?;
        }
        Ok(matches!(&node.op, Op::LocalPos { slot } if visible.contains(slot)))
    }

    fn visit(&self, id: &str, consumed: bool, moved: bool, visible: &Visible, path: &mut Visible) -> Check<Outcomes> {
        use Way::*;
        if !path.insert(id.into()) { return Err("拥有参数的通知节点有环".into()); }
        let node = crate::stage::node(&self.body.nodes, id)?;
        let child = |index: usize| node.edges.get(index).ok_or_else(|| format!("{id} 缺少第 {index} 条边"));
        let mut exits = Outcomes::new();
        let mut edge = |index, state: Option<bool>, scope: &Visible, exits: &mut Outcomes| -> Check<Option<bool>> {
            let Some(state) = state else { return Ok(None) };
            let child = child(index)?;
            let mut after = self.visit(&child.child, child.r#use == Use::Consume, state, scope, path)?;
            let normal = after.remove(&Normal);
            for (way, moved) in after { join(exits, way, moved); }
            Ok(normal)
        };
        let mut state = Some(moved);
        match &node.op {
            Op::Local { slot } | Op::LocalPos { slot } if visible.contains(slot) => {
                if moved { return Err(format!("{}#{id}：拥有槽 {slot} 已移交", key(&self.patch.id))); }
                if consumed && slot != self.param { return Err(format!("{}#{id}：不能消耗借入的槽 {slot}", key(&self.patch.id))); }
                state = Some(consumed);
            }
            Op::Branch | Op::MatchOn { .. } | Op::Conditions { .. } | Op::AdvanceRow { .. } => {
                let prefix = if let Op::Conditions { checks } = &node.op { checks.len() } else { 1 };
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
                                if alias { matched.insert(slot.key.clone()); }
                            }
                            Condition::Present { pattern } => {
                                let mut bound = Visible::new(); names(pattern, &mut bound)?;
                                matched.retain(|name| !bound.contains(name));
                            }
                            Condition::Test => (),
                        }
                    }
                }
                let mut normal = None;
                for index in prefix..node.edges.len() {
                    let mut scope = visible.clone();
                    let mut entry = state;
                    match &node.op {
                        Op::Conditions { .. } if index == prefix => scope = matched.clone(),
                        Op::Conditions { .. } => entry = failed,
                        Op::MatchOn { patterns } => if let Some(pattern) = patterns.get(index-prefix) {
                            let mut bound = Visible::new(); names(pattern, &mut bound)?;
                            scope.retain(|name| !bound.contains(name));
                        },
                        Op::AdvanceRow { slots, .. } if index == prefix => scope.retain(|name| !slots.iter().any(|slot| slot.key == *name)),
                        _ => (),
                    }
                    normal = normal.max(edge(index, entry, &scope, &mut exits)?);
                }
                if let Op::AdvanceRow { pattern, .. } = &node.op && !matches!(pattern, Pattern::Any | Pattern::Bind { .. }) { normal = normal.max(state); }
                state = normal;
            }
            Op::Loop => {
                let mut header = moved;
                state = None;
                loop {
                    let mut body = Outcomes::new();
                    let normal = edge(0, Some(header), visible, &mut body)?;
                    let back = normal.max(body.remove(&Continue(0)));
                    state = state.max(body.remove(&Break(0)));
                    for (way, moved) in body {
                        join(&mut exits, match way { Break(depth) => Break(depth-1), Continue(depth) => Continue(depth-1), other => other }, moved);
                    }
                    if back != Some(true) || header { break; }
                    header = true;
                }
            }
            Op::WithScope { on_exit } | Op::DeferScope { on_exit } => {
                let mut body = Outcomes::new();
                if let Some(normal) = edge(0, state, visible, &mut body)? { join(&mut body, Normal, normal); }
                state = None;
                for (way, moved) in body {
                    let reason = match way { Normal => Exit::Normal, Return => Exit::Returned, Break(_) => Exit::Broken, Continue(_) => Exit::Continued };
                    let after = if on_exit.contains(&reason) { edge(1, Some(moved), visible, &mut exits)? } else { Some(moved) };
                    if let Some(after) = after { join(&mut exits, way, after); }
                }
            }
            _ => {
                for index in 0..node.edges.len() {
                    let mut scope = visible.clone();
                    if index == 1 && let Op::Bind { slot } | Op::Alias { slot } = &node.op {
                        scope.remove(&slot.key);
                        if matches!(node.op, Op::Alias { .. }) && self.aliases(&child(0)?.child, visible)? { scope.insert(slot.key.clone()); }
                    }
                    state = edge(index, state, &scope, &mut exits)?;
                }
                if let Some(moved) = state {
                    match &node.op {
                        Op::Next { replace } if self.implicit && !replace.iter().any(|name| name == self.param) => {
                            if moved { return Err(format!("{}#{id}：下层窗口重复移交 {}", key(&self.patch.id), self.param)); }
                            state = Some(true);
                        }
                        Op::Ret => { join(&mut exits, Return, moved); state = None; }
                        Op::Brk { depth } => { join(&mut exits, Break(*depth), moved); state = None; }
                        Op::Cont { depth } => { join(&mut exits, Continue(*depth), moved); state = None; }
                        _ => (),
                    }
                }
            }
        }
        if let Some(state) = state { join(&mut exits, Normal, state); }
        path.remove(id);
        Ok(exits)
    }
}

pub(crate) fn check(patch: &Patch, body: &Body, param: &Slot) -> Check<()> {
    let mut visible = Visible::from([param.key.clone()]);
    if patch.target.key == "$entry" { visible.insert(format!("host.{}", param.key)); }
    let window = Window { body, patch, param: &param.key, implicit: true };
    let result = window.visit(&body.root, false, matches!(patch.advice, Advice::After | Advice::Map), &visible, &mut Visible::new())?;
    if result.get(&Way::Normal) == Some(&true) && patch.advice == Advice::Before { return Err(format!("{}：前置通知已消耗下层拥有槽 {}", key(&patch.id), param.key)); }
    Ok(())
}

pub(crate) fn check_locals(patch: &Patch, body: &Body) -> Check<()> {
    for binding in &body.nodes {
        let Op::Bind { slot } = &binding.op else { continue };
        if slot.mode != Mode::Own { continue; }
        let scope = binding.edges.get(1).ok_or("拥有槽绑定缺少作用域")?;
        let window = Window { body, patch, param: &slot.key, implicit: false };
        window.visit(&scope.child, false, false, &Visible::from([slot.key.clone()]), &mut Visible::new())?;
    }
    Ok(())
}
