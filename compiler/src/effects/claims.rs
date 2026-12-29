//! pure、touches 是源码断言。检查时还没有从宿主指向补丁的边，
//! 普通调用、实参默认值、字段初值以及递归边都已就绪。
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Accesses {
    roots: BTreeSet<usize>,
    unknown: bool,
}

impl Accesses {
    pub(super) fn visit(&mut self, analysis: &Analysis<'_>, file: usize, expr: &Expr) {
        let res = analysis.res;
        let checked = analysis.checked;
        if let Some(Target::Sym(id)) = res.refs.get(&(file, expr.id))
            && res.symbols[id.0].kind == SymKind::State
            && res.runner.store != Some(*id)
        {
            self.roots.insert(id.0);
        }
        if let Some((_, column)) = checked.column(file, expr) {
            self.roots.insert(column.0);
        }
        if let ExprKind::Index { index, .. } = &expr.kind
            && let Some(mut store) = checked.stores.get(&(file, index.id))
        {
            while let ExprKind::Field { base, .. } = &store.kind {
                store = base;
            }
            if let Some(Target::Sym(root)) = checked.store_roots.get(&(file, store.id)) {
                self.roots.insert(root.0);
            }
        }
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return;
        };
        if let Some(name) = res.intrinsic_name(file, callee) {
            if crate::framework::query(name).is_some() {
                for arg in crate::framework::arguments(expr) {
                    let term = match &arg.value.kind {
                        ExprKind::Unary { operand, .. } | ExprKind::Try(operand) => {
                            operand.as_ref()
                        }
                        _ => &arg.value,
                    };
                    if let Some(Target::Sym(column)) = res.refs.get(&(file, term.id)) {
                        self.roots.insert(column.0);
                    }
                }
            }
            self.unknown |= matches!(name.as_str(), "snapshot" | "destroy" | "spawn");
        } else if let ExprKind::Field { base, name } = &callee.kind
            && analysis.entity(file, base)
            && matches!(name.as_str(), "add" | "has" | "remove")
            && let [arg] = crate::framework::arguments(expr)
        {
            match (
                res.refs.get(&(file, arg.value.id)),
                checked.types.get(&(file, arg.value.id)),
            ) {
                (_, Some(Ty::Record(id))) | (Some(Target::Sym(id)), _) => {
                    self.roots.insert(id.0);
                }
                _ => self.unknown = true,
            }
        } else if matches!(
            checked.types.get(&(file, callee.id)),
            Some(Ty::Function { sim: true, .. })
        ) {
            self.unknown = true;
        }
    }
}

pub(super) fn check(
    analysis: &Analysis<'_>,
    graph: &HashMap<Key, Fragment>,
    accesses: &HashMap<Key, Accesses>,
) -> Vec<Diagnostic> {
    let res = analysis.res;
    let mut diagnostics = vec![];
    for (&owner, claim) in &res.claims {
        let symbol = &res.symbols[owner];
        let file = symbol.file;
        let decl = &analysis.program.files[file].1.decls[symbol.decl];
        let DeclKind::Routine(routine) = &decl.kind else {
            continue;
        };
        let mut error = |message| {
            diagnostics.push(Diagnostic {
                file,
                pos: decl.pos,
                message,
            })
        };
        if let Some(allowed) = &claim.touches {
            for &id in allowed {
                let root = &res.symbols[id.0];
                if !matches!(
                    analysis.declaration(id).1,
                    DeclKind::State { .. }
                        | DeclKind::Record {
                            flavor: Record::Component,
                            ..
                        }
                ) {
                    error(format!("`touches` 的 `{}` 不是状态", root.name));
                }
            }
        }
        // 外部函数只有宿主声明的契约，没有可在这里检查的函数体。
        if routine.body.is_none() {
            continue;
        }
        let mut seen = HashSet::new();
        let mut pending = vec![Key::Decl(SymId(owner))];
        pending.extend(
            routine
                .params
                .iter()
                .filter_map(|p| Some(Key::Expr(file, p.default.as_ref()?.id))),
        );
        let mut states = BTreeSet::new();
        let mut unknown = false;
        let mut effectful = false;
        while let Some(key) = pending.pop() {
            if !seen.insert(key) {
                continue;
            }
            let fragment = &graph[&key];
            let effect = fragment.direct.world;
            effectful |= effect.reads_world || effect.writes_world || effect.suspends;
            if let Some(access) = accesses.get(&key) {
                states.extend(access.roots.iter().copied());
                unknown |= access.unknown;
            }
            if let Key::Decl(id) = key
                && matches!(analysis.declaration(id).1, DeclKind::Routine(r) if r.body.is_none())
            {
                let external = res.claims.get(&id.0);
                if !external.is_some_and(|c| c.pure) {
                    effectful = true;
                    if let Some(roots) = external.and_then(|c| c.touches.as_ref()) {
                        states.extend(roots.iter().map(|root| root.0));
                    } else {
                        unknown = true;
                    }
                }
            }
            pending.extend(fragment.edges.iter().map(|e| e.key));
        }
        if claim.pure && (effectful || !states.is_empty() || unknown) {
            error(format!("函数 `{}` 的源码不满足 `pure` 断言", symbol.name));
        }
        if let Some(allowed) = &claim.touches {
            if unknown {
                error(format!(
                    "函数 `{}` 存在无法限定状态范围的调用，不能确认 `touches`",
                    symbol.name
                ));
            }
            for state in states {
                if allowed.contains(&SymId(state)) {
                    continue;
                }
                let root = &res.symbols[state];
                error(format!(
                    "函数 `{}` 接触了 `touches` 未列出的状态 `{}.{}`",
                    symbol.name, root.module, root.name
                ));
            }
        }
    }
    diagnostics
}
