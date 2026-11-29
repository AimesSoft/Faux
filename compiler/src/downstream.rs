use crate::core::{Body, Condition, DownstreamCounts as Counts, Exit, Node, Op, Pattern};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Path { Normal, Returned, Broken(u64), Continued(u64) }

#[derive(Default)]
struct Flow(BTreeMap<Path, Counts>);

impl Flow {
    fn normal(counts: Counts) -> Self { Self(BTreeMap::from([(Path::Normal, counts)])) }

    fn add(&mut self, path: Path, counts: Counts) {
        self.0.entry(path).and_modify(|prior| {
            prior.min = prior.min.min(counts.min);
            prior.max = prior.max.zip(counts.max).map(|(left, right)| left.max(right));
        }).or_insert(counts);
    }

    fn join(&mut self, other: Self) {
        for (path, counts) in other.0 { self.add(path, counts); }
    }

    fn then(mut self, next: impl FnOnce() -> Self) -> Self {
        if let Some(prior) = self.0.remove(&Path::Normal) {
            for (path, counts) in next().0 { self.add(path, sum(prior, counts)); }
        }
        self
    }
}

fn sum(before: Counts, after: Counts) -> Counts {
    Counts { min: before.min + after.min, max: before.max.zip(after.max).map(|(left, right)| left + right) }
}

pub(crate) fn counts(body: &Body) -> Counts {
    let nodes = body.nodes.iter().map(|node| (node.key.as_str(), node)).collect();
    let mut flow = analyze(&nodes, &body.root);
    if let Some(counts) = flow.0.remove(&Path::Returned) { flow.add(Path::Normal, counts); }
    flow.0.remove(&Path::Normal).unwrap_or(Counts::exact(0))
}

fn analyze(nodes: &BTreeMap<&str, &Node>, key: &str) -> Flow {
    let node = nodes[key];
    let edge = |index: usize| node.edges[index].child.as_str();
    let child = |index| analyze(nodes, edge(index));
    let zero = || Flow::normal(Counts::exact(0));
    match &node.op {
        Op::Branch => child(0).then(|| {
            match &nodes[edge(0)].op {
                Op::Lit { v } if v.is_boolean() => child(if v.as_bool().unwrap() { 1 } else { 2 }),
                _ => { let mut result = child(1); result.join(child(2)); result }
            }
        }),
        Op::Conditions { checks } => {
            let mut taken = zero();
            let mut missed = Flow::default();
            for (index, check) in checks.iter().enumerate() {
                taken = taken.then(|| child(index));
                let known = match (check, &nodes[edge(index)].op) {
                    (Condition::Test, Op::Lit { v }) => v.as_bool(),
                    _ => None,
                };
                if known != Some(true) && let Some(counts) = taken.0.get(&Path::Normal) { missed.add(Path::Normal, *counts); }
                if known == Some(false) { taken.0.remove(&Path::Normal); }
            }
            let mut result = taken.then(|| child(checks.len()));
            result.join(missed.then(|| child(checks.len() + 1)));
            result
        }
        Op::MatchOn { patterns } => child(0).then(|| {
            let mut result = Flow::default();
            for (index, pattern) in patterns.iter().enumerate() {
                result.join(child(index + 1));
                if matches!(pattern, Pattern::Any | Pattern::Bind { .. }) { return result; }
            }
            result.join(child(patterns.len() + 1));
            result
        }),
        Op::AdvanceRow { pattern, .. } => child(0).then(|| {
            let mut result = child(1);
            result.join(child(2));
            if !matches!(pattern, Pattern::Any | Pattern::Bind { .. }) { result.join(zero()); }
            result
        }),
        Op::Loop => {
            let mut iteration = child(0);
            let repeat = [iteration.0.remove(&Path::Normal), iteration.0.remove(&Path::Continued(0))]
                .into_iter().flatten()
                .any(|counts| counts.max != Some(0));
            let mut result = Flow::default();
            for (path, mut counts) in iteration.0 {
                if repeat { counts.max = None; }
                result.add(match path {
                    Path::Broken(0) => Path::Normal,
                    Path::Broken(depth) => Path::Broken(depth - 1),
                    Path::Continued(depth) => Path::Continued(depth - 1),
                    path => path,
                }, counts);
            }
            result
        }
        Op::DeferScope { on_exit } | Op::WithScope { on_exit } => {
            let mut result = Flow::default();
            for (path, counts) in child(0).0 {
                let exit = match path {
                    Path::Normal => Exit::Normal,
                    Path::Returned => Exit::Returned,
                    Path::Broken(_) => Exit::Broken,
                    Path::Continued(_) => Exit::Continued,
                };
                if !on_exit.contains(&exit) { result.add(path, counts); continue; }
                for (cleanup, extra) in child(1).0 {
                    result.add(if cleanup == Path::Normal { path } else { cleanup }, sum(counts, extra));
                }
            }
            result
        }
        Op::Miss => Flow::default(),
        Op::Brk { depth } => Flow(BTreeMap::from([(Path::Broken(*depth), Counts::exact(0))])),
        Op::Cont { depth } => Flow(BTreeMap::from([(Path::Continued(*depth), Counts::exact(0))])),
        _ => {
            let mut flow = node.edges.iter().fold(zero(), |flow, edge| flow.then(|| analyze(nodes, &edge.child)));
            if matches!(node.op, Op::Next { .. }) { flow = flow.then(|| Flow::normal(Counts::exact(1))); }
            if matches!(node.op, Op::Ret) && let Some(counts) = flow.0.remove(&Path::Normal) { flow.add(Path::Returned, counts); }
            flow
        }
    }
}
