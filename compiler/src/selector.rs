use crate::ast::*;
use crate::lexer::Pos;
use crate::resolve::Selector;
use std::collections::{BTreeMap, HashMap};

pub(crate) struct Node<'a> {
    pub name: String,
    pub expr: Option<&'a Expr>,
    pub stmt: Option<&'a Stmt>,
    pub block: Option<&'a Block>,
    pub pos: Option<Pos>,
    pub children: Vec<Node<'a>>,
    pub identity: Option<Selector>,
}

fn branch(name: impl Into<String>, children: Vec<Node<'_>>) -> Node<'_> {
    Node { name: name.into(), expr: None, stmt: None, block: None, pos: None, children, identity: None }
}

fn block_node<'a>(name: &str, body: &'a Block, matched: &impl Fn(&Expr) -> String) -> Node<'a> {
    let mut node = branch(name, block(body, matched));
    node.block = Some(body);
    node.pos = Some(body.pos);
    node
}

fn edge<'a>(name: impl Into<String>, value: &'a Expr, matched: &impl Fn(&Expr) -> String) -> Node<'a> {
    let mut node = branch(name, vec![expr(value, matched)]);
    node.expr = Some(value);
    node
}

fn routine_nodes<'a>(routine: &'a Routine, matched: &impl Fn(&Expr) -> String) -> Vec<Node<'a>> {
    let mut nodes = routine.body.iter().map(|body| block_node("body", body, matched)).collect::<Vec<_>>();
    nodes.extend(routine.params.iter().filter_map(|param| param.default.as_ref()).map(|value| edge("default", value, matched)));
    nodes
}

pub(crate) fn tree<'a>(decl: &'a Decl, fallback: Option<&'a Expr>, matched: &impl Fn(&Expr) -> String) -> Vec<Node<'a>> {
    match &decl.kind {
        DeclKind::Extend { .. } | DeclKind::Enum { .. } => fallback.into_iter().map(|value| expr(value, matched)).collect(),
        DeclKind::Routine(routine) => routine_nodes(routine, matched),
        DeclKind::Const { value, .. } | DeclKind::State { value: Some(value), .. } => vec![expr(value, matched)],
        DeclKind::Generate { body, .. } => vec![block_node("body", body, matched)],
        DeclKind::Patch(patch) => patch.advice.iter().filter_map(Advice::body)
            .map(|body| block_node("body", body, matched))
            .chain(patch.when.iter().map(|test| edge("when", crate::check::peel(test), matched))).collect(),
        _ => vec![],
    }
}

/// 未展开源码里各节点供 `at @行:列` 使用的起点。多个节点可共用坐标，
/// 只能从已检查的目标查位置，不能用这张表反向决定绑定。
pub fn selector_positions(file: &File) -> BTreeMap<NodeId, Pos> {
    fn collect(node: &Node<'_>, positions: &mut BTreeMap<NodeId, Pos>) {
        if let Some(pos) = node.pos
            && let Some(id) = node.expr.map(|e| e.id)
                .or_else(|| node.stmt.map(|s| s.id))
                .or_else(|| node.block.map(|b| b.id))
        {
            positions.insert(id, pos);
        }
        for child in &node.children {
            collect(child, positions);
        }
    }
    let mut positions = BTreeMap::new();
    let matched = |_: &Expr| String::new();
    for decl in &file.decls {
        for node in tree(decl, None, &matched) {
            collect(&node, &mut positions);
        }
        // 这些表达式在展开后进入生成的声明或成员作用域。
        if let DeclKind::Record { fields, .. } | DeclKind::Extend { fields, .. } = &decl.kind {
            for value in fields.iter().filter_map(|f| f.default.as_ref()) {
                collect(&expr(value, &matched), &mut positions);
            }
        }
        if let DeclKind::Enum { variants, .. } | DeclKind::Extend { variants, .. } = &decl.kind {
            for value in variants.iter().filter_map(|v| v.fallback.as_ref()) {
                collect(&expr(value, &matched), &mut positions);
            }
        }
        if let DeclKind::Define(entry) = &decl.kind {
            collect(&expr(&entry.value, &matched), &mut positions);
        }
    }
    for (_, app) in &file.applications {
        for node in routine_nodes(&app.routine, &matched) {
            collect(&node, &mut positions);
        }
        for (_, value) in app.clauses.iter().flat_map(|(_, args)| args) {
            collect(&expr(value, &matched), &mut positions);
        }
    }
    positions
}

fn conds<'a>(items: &'a [Cond], matched: &impl Fn(&Expr) -> String) -> Vec<Node<'a>> {
    items.iter().map(|item| edge("cond", match item {
        Cond::Test(value) | Cond::Let { value, .. } | Cond::Alias { place: value, .. } => value,
    }, matched)).collect()
}

fn block<'a>(body: &'a Block, matched: &impl Fn(&Expr) -> String) -> Vec<Node<'a>> {
    body.stmts.iter().map(|stmt| {
        let value = |value: &'a Expr| expr(value, matched);
        let body = |body: &'a Block| block_node("body", body, matched);
        let (name, children) = match &stmt.kind {
            StmtKind::Expr(inner) => return value(inner),
            StmtKind::Let { pattern, value: init, .. } => {
                let name = match pattern { Pattern::Bind(binder) => binder.name.as_str(), _ => "_" };
                (format!("let {name}"), init.iter().map(|init| edge(format!("init {name}"), init, matched)).collect())
            }
            StmtKind::Return(inner) => ("return".into(), inner.iter().map(value).collect()),
            StmtKind::Alias { place, .. } => ("alias".into(), vec![value(place)]),
            StmtKind::Assign { place, value: rhs, .. } => ("assign".into(), vec![value(place), value(rhs)]),
            StmtKind::Guard { conds: items, otherwise } => {
                let mut children = conds(items, matched);
                children.push(block_node("else", otherwise, matched));
                ("guard".into(), children)
            }
            StmtKind::While { conds: items, body: inner } => {
                let mut children = conds(items, matched);
                children.push(body(inner));
                ("loop".into(), children)
            }
            StmtKind::Loop(inner) => ("loop".into(), vec![body(inner)]),
            StmtKind::For { iter, body: inner, .. } => ("loop".into(), vec![value(iter), body(inner)]),
            StmtKind::With { source, body: inner, .. } => ("with".into(), vec![value(source), body(inner)]),
            StmtKind::Defer(inner) => ("defer".into(), vec![body(inner)]),
            StmtKind::Start(inner) => ("start".into(), vec![value(inner)]),
            StmtKind::Break => ("break".into(), vec![]),
            StmtKind::Continue => ("continue".into(), vec![]),
            StmtKind::Yield { .. } => ("yield".into(), vec![]),
        };
        let mut node = branch(name, children);
        node.stmt = Some(stmt);
        node.pos = Some(stmt.pos);
        node
    }).collect()
}

fn path(value: &Expr) -> String {
    match &value.kind {
        ExprKind::Name(name) => name.clone(),
        ExprKind::Field { base, name } if matches!(base.kind, ExprKind::Name(_) | ExprKind::Field { .. }) => format!("{}.{}", path(base), name),
        ExprKind::Field { name, .. } => name.clone(),
        _ => "_".into(),
    }
}

fn start(value: &Expr) -> Pos {
    match &value.kind {
        ExprKind::Binary { left, .. } => start(left),
        ExprKind::Call { callee, .. } => start(callee),
        ExprKind::Field { base, .. } | ExprKind::Index { base, .. } | ExprKind::Update { base, .. } => start(base),
        ExprKind::Try(inner) | ExprKind::Force(inner) => start(inner),
        _ => value.pos,
    }
}

fn expr<'a>(value: &'a Expr, matched: &impl Fn(&Expr) -> String) -> Node<'a> {
    use ExprKind::*;
    let child = |inner: &'a Expr| expr(inner, matched);
    let edge = |name: String, inner: &'a Expr| edge(name, inner, matched);
    let (name, children) = match &value.kind {
        Labeled { inner, .. } => return child(inner),
        Int(text) | Decimal(text) => (format!("lit {text}"), vec![]),
        Str(text) => (format!("lit {text:?}"), vec![]),
        Bool(flag) => (format!("lit {flag}"), vec![]),
        None => ("lit none".into(), vec![]),
        Name(name) => (format!("name {name}"), vec![]),
        Call { callee, args, const_args } => {
            let mut children = vec![child(callee)];
            children.extend(args.iter().enumerate().map(|(index, arg)| edge(format!("arg {}", index + 1), &arg.value)));
            children.extend(const_args.iter().flatten().map(|arg| child(&arg.value)));
            (format!("call {}", path(callee)), children)
        }
        If { conds: items, then, otherwise } => {
            let mut children = conds(items, matched);
            children.push(block_node("then", then, matched));
            if let Some(otherwise) = otherwise {
                let alternative = match &otherwise.kind {
                    Block(body) => block_node("else", body, matched),
                    _ => edge("else".into(), otherwise),
                };
                children.push(alternative);
            }
            ("if".into(), children)
        }
        Match { scrutinee, arms } => {
            let mut children = vec![edge("cond".into(), scrutinee)];
            children.extend(arms.iter().map(|arm| edge("body".into(), &arm.body)));
            (format!("match {}", matched(scrutinee)), children)
        }
        Array(items) | Tuple(items) => (
            if matches!(value.kind, Array(_)) { "array" } else { "tuple" }.into(),
            items.iter().map(child).collect(),
        ),
        Record { fields, .. } => ("record".into(), fields.iter().map(|(name, inner)| edge(format!("field {name}"), inner)).collect()),
        Update { base, fields } => {
            let mut children = vec![child(base)];
            children.extend(fields.iter().map(|(name, inner)| edge(format!("field {name}"), inner)));
            ("update".into(), children)
        }
        Field { base, name } => (format!("field {name}"), vec![child(base)]),
        Index { base, index } => ("index".into(), vec![child(base), child(index)]),
        Binary { op, left, right } => (format!("binary {}", binary(*op)), vec![child(left), child(right)]),
        Unary { op: UnOp::Neg, operand } if matches!(operand.kind, Int(_) | Decimal(_)) => {
            let (Int(text) | Decimal(text)) = &operand.kind else { unreachable!() };
            (format!("lit -{text}"), vec![])
        }
        Unary { operand, .. } => ("unary".into(), vec![child(operand)]),
        Try(inner) => ("try".into(), vec![child(inner)]),
        Force(inner) => ("force".into(), vec![child(inner)]),
        Block(body) => return block_node("block", body, matched),
        Lambda { body, .. } => ("fn".into(), vec![block_node("body", body, matched)]),
        Define(define) => ("define".into(), vec![child(&define.target), child(&define.value)]),
    };
    Node { name, pos: Some(start(value)), expr: Some(value), stmt: Option::None, block: Option::None, children, identity: Option::None }
}

fn binary(op: BinOp) -> &'static str {
    use BinOp::*;
    match op {
        Or => "or", And => "and", Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=",
        Else => "??", Range => "..", Add => "+", Sub => "-", Mul => "*", Div => "/", Rem => "%", Shl => "<<", Shr => ">>",
    }
}

pub(crate) fn identify(nodes: &mut [Node<'_>], identity: &impl Fn(&Expr) -> Option<Selector>) {
    for node in nodes {
        if node.name.starts_with("call ") || node.name.starts_with("match ") {
            node.identity = node.expr.and_then(identity);
        }
        identify(&mut node.children, identity);
    }
}

fn visit<'a, 'n>(nodes: &'n [Node<'a>], steps: &[SelectorStep], named: &HashMap<String, Selector>, at: Option<Pos>, prefix: &str, hits: &mut Vec<(&'n Node<'a>, String)>) {
    if matches!(steps.first(), Some(step) if step.name == "..") {
        visit(nodes, &steps[1..], named, at, prefix, hits);
    }
    let group = |node: &'n Node<'a>| match &node.identity {
        Some(identity) => Ok((node.name.split_once(' ').unwrap().0, identity)),
        None => Err(node.name.as_str()),
    };
    let mut totals = HashMap::new();
    for node in nodes {
        *totals.entry(group(node)).or_insert(0) += 1;
    }
    let mut counts = HashMap::new();
    for node in nodes {
        let count = counts.entry(group(node)).or_insert(0);
        *count += 1;
        let suffix = if totals[&group(node)] > 1 { format!(" #{count}") } else { String::new() };
        let path = format!("{prefix}{}{suffix}", node.name);
        match steps.first() {
            Some(step) if step.name == ".." => visit(&node.children, steps, named, at, &format!("{path} > "), hits),
            Some(step) if named.get(&step.name).map_or(step.name == node.name, |identity| node.identity.as_ref() == Some(identity)
                && step.name.split_once(' ').unwrap().0 == node.name.split_once(' ').unwrap().0)
                && step.nth.is_none_or(|nth| nth == *count) => {
                if steps.len() == 1 { hits.push((node, path)); }
                else { visit(&node.children, &steps[1..], named, at, &format!("{path} > "), hits); }
            }
            None => {
                if at.is_none() || node.pos == at { hits.push((node, path.clone())); }
                visit(&node.children, steps, named, at, &format!("{path} > "), hits);
            }
            _ => {}
        }
    }
}

pub(crate) fn select<'a, 'n>(nodes: &'n [Node<'a>], site: &Site, named: &HashMap<String, Selector>) -> Vec<(&'n Node<'a>, String)> {
    let mut hits = vec![];
    match site {
        Site::Structure(steps) => {
            visit(nodes, steps, named, None, "", &mut hits);
            if !matches!(steps.first(), Some(step) if matches!(step.name.as_str(), "body" | ".."))
                && let Some(body) = nodes.first().filter(|node| node.block.is_some())
            {
                visit(&body.children, steps, named, None, "body > ", &mut hits);
            }
        }
        Site::Position(pos) => visit(nodes, &[], named, Some(*pos), "", &mut hits),
        Site::Node { id, whole: true } => {
            visit(nodes, &[], named, None, "", &mut hits);
            hits.retain(|(node, _)| node.block.is_some_and(|block| block.id == *id)
                || node.stmt.is_some_and(|stmt| stmt.id == *id));
        }
        _ => unreachable!(),
    }
    let mut seen = std::collections::HashSet::new();
    hits.retain(|(node, _)| seen.insert(std::ptr::from_ref(*node)));
    hits
}

pub(crate) fn paths(nodes: &[Node<'_>], ids: &[NodeId]) -> String {
    let mut hits = vec![];
    visit(nodes, &[], &HashMap::new(), None, "", &mut hits);
    hits.into_iter().filter_map(|(node, path)| {
        (node.pos.is_some() && node.expr.is_some_and(|expr| ids.contains(&expr.id))).then_some(path)
    }).collect::<Vec<_>>().join("；")
}
