//! 只读预检失败时列出可显式指定的对应位置。单独改一组无解时，
//! 也在原始版本上试验多组同时对应。只交回检查通过的组合，不自动采用。
use super::*;
use ast::{Expr, ExprKind};

fn resembles(op: &Op, expr: &Expr) -> bool {
    match op {
        Op::Apply { .. } | Op::Start { .. } | Op::Schedule { .. } | Op::CallFn => {
            matches!(&expr.kind,ExprKind::Call{callee,..} if !matches!(&callee.kind,ExprKind::Name(n) if n=="next"))
        }
        Op::Next { .. } => {
            matches!(&expr.kind,ExprKind::Call{callee,..} if matches!(&callee.kind,ExprKind::Name(n) if n=="next"))
        }
        Op::MatchOn { .. } => matches!(expr.kind, ExprKind::Match { .. }),
        Op::Field { .. } => matches!(expr.kind, ExprKind::Field { .. }),
        Op::Resource { .. } => matches!(expr.kind, ExprKind::Name(_) | ExprKind::Field { .. }),
        Op::Component { .. } => matches!(expr.kind, ExprKind::Index { .. }),
        Op::Binary { .. } => matches!(expr.kind, ExprKind::Binary { .. }),
        Op::Lit { .. } => matches!(
            expr.kind,
            ExprKind::Int(_)
                | ExprKind::Decimal(_)
                | ExprKind::Bool(_)
                | ExprKind::Str(_)
                | ExprKind::None
        ),
        Op::Branch => matches!(expr.kind, ExprKind::If { .. }),
        _ => true,
    }
}

fn alternatives(body: &Block, op: &Op, whole: bool) -> Vec<(String, Pos)> {
    use ast::StmtKind;
    let is_block = matches!(op, Op::Block);
    let statement = matches!(op, Op::Mark { .. } | Op::Bind { .. } | Op::Alias { .. });
    let block = |b: &Block| (format!("b{}", b.id.0), b.pos);
    let mut result = Vec::new();
    if is_block {
        result.push(block(body));
    }
    let mut labels = BTreeMap::new();
    faux::walk::scope(
        body,
        &mut |stmt| {
            if statement && (stmt.label.is_some() || !matches!(stmt.kind, StmtKind::Expr(_))) {
                let key = stmt
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("s{}$stmt", stmt.id.0));
                result.push((key, stmt.pos));
            }
            if is_block {
                match &stmt.kind {
                    StmtKind::Guard {
                        otherwise: body, ..
                    }
                    | StmtKind::While { body, .. }
                    | StmtKind::Loop(body)
                    | StmtKind::For { body, .. }
                    | StmtKind::With { body, .. }
                    | StmtKind::Defer(body) => result.push(block(body)),
                    _ => (),
                }
            }
        },
        &mut |_| {},
    );
    if statement {
        return result;
    }
    faux::walk::scope(body, &mut |_| {}, &mut |expr| {
        if is_block && let ExprKind::Block(child) | ExprKind::If { then: child, .. } = &expr.kind {
            result.push(block(child));
        }
        if let ExprKind::Labeled { label, inner } = &expr.kind {
            labels.insert(inner.id, label);
            return;
        }
        if !resembles(op, expr) {
            return;
        }
        let mut key = labels
            .get(&expr.id)
            .map_or_else(|| format!("e{}", expr.id.0), |s| s.to_string());
        if whole {
            key.push_str("$expr");
        } else if matches!(
            op,
            Op::Field { .. } | Op::Resource { .. } | Op::Component { .. }
        ) && !labels.contains_key(&expr.id)
        {
            // 值的投影直接在表达式上求值，位置投影另有一个读取节点。
            result.push((format!("{key}$read"), expr.pos));
        }
        result.push((key, expr.pos));
    });
    result
}

struct Destination {
    // 撤销原目标时要追加显式 retarget。修订体内的位置只改已有编辑的 targets。
    owner: Option<String>,
    key: String,
}

struct Alternatives<'a> {
    edit: usize,
    clause: &'a Id,
    // 原键仍存在时也可保留原选择器，不把有效位置强行改成手工对应。
    choices: Vec<Option<Destination>>,
}

impl Alternatives<'_> {
    fn apply(&self, batch: &mut Value, anchor: &Destination) {
        if let Some(target) = &anchor.owner {
            batch.as_array_mut().unwrap().push(json!({
                "retarget":key(self.clause),"target":target,"key":anchor.key
            }));
        } else {
            batch[self.edit]["targets"][key(self.clause)] = json!(anchor.key);
        }
    }
}

fn describe(next: &Release, id: &Id, item: &mut Value) {
    if let Some(patch) = next.patches().find(|p| &p.id == id) {
        if next.project_revision().is_some() {
            next.stamp(item);
            item["version"] = json!(next.version());
            let raw = key(&patch.target.decl);
            let names = fields::member_names(&next.fields());
            if let Some(source) = next.project_site(names.get(&raw).unwrap_or(&raw), &patch.target.key) {
                item["projectSource"] = source;
            }
        }
        item["captures"] = json!(patch.api.captures);
        if let Some(node) = operation(next, &patch.target) {
            item["node"] = json!(node);
            let mut refs = query::references(node).0;
            let nodes = next.nodes(&patch.target.decl);
            refs.extend(fields::projected(node, &nodes).map(|name| next.member_address(name)));
            query::describe_callee(next, &patch.target.decl, node, item);
            item["references"] = json!(refs);
        }
    }
}

type CheckChoice<'a> = dyn Fn(&Value) -> Check<(Option<Change>, Release)> + 'a;

impl Release {
    /// 有冲突时带回实际来源和重绑目标。简易接口 preview 仍只返回错误文字。
    pub fn preview_with_conflicts(&self, edits: &Value) -> Result<(Change, Self), Value> {
        let (change, candidate) = self.structured_preview(edits)
            .map_err(|error| self.conflict_report(edits, error, None))?;
        if self.project_revision().is_none() {
            return Ok((change, candidate));
        }
        // 未找到可用的文本表示时保留已检查的结构候选，调用者可以修正
        // 草稿或另存。它没有配对的工程，不作为本次预检成功的结果交付。
        match self.write_project(candidate.clone(), change.edits()) {
            Ok(next) => Ok((change, next)),
            Err(error) => {
                let mut report = json!({
                    "version": self.version(),
                    "projectRevision": self.project_revision(),
                    "error": error, "selectors": [],
                    "writeback": {"version":candidate.version(), "edits":change.edits()},
                });
                if let Ok(archive) = candidate.encode() {
                    report["writeback"]["structuredCandidate"] = Value::String(archive);
                }
                Err(report)
            }
        }
    }

    pub(in crate::release) fn conflict_report(
        &self,
        edits: &Value,
        error: String,
        draft: Option<&dyn Fn(&Value) -> Check<Release>>,
    ) -> Value {
        // 文件草稿中的模块顺序和角色也参与核对。缺少该清单的独立 Change
        // 不能重现这种候选，因此只列出可在原草稿上提交的对应。
        let check = |batch: &Value| -> Check<_> {
            let (change, next) = if let Some(verify) = draft {
                (None, verify(batch)?)
            } else {
                let (change, next) = self.preview(batch)?;
                (Some(change), next)
            };
            crate::evolution::Revision::from_release(&next).map_err(|e| e.to_string())?;
            Ok((change, next))
        };
        let mut report = json!({"error":error,"version":self.version(),"selectors":[]});
        self.stamp(&mut report);
        if let Ok((selectors, groups)) = self.choices(edits, &check) {
            if groups.len() > 1 {
                self.combinations(edits, groups, &mut report, &check);
            }
            report["selectors"] = Value::Array(selectors);
        }
        report
    }

    fn candidate_body(
        &self,
        file: &File,
        owner: &Id,
        parameter: Option<&str>,
        condition: bool,
        form_argument: Option<usize>,
        field: Option<&fields::Field<'_>>,
    ) -> Check<Option<syntax::EditableBody>> {
        if let Some(index) = form_argument {
            self.form_body(file, owner, index).map(Some)
        } else if let Some(name) = parameter {
            parameters::body(file, owner, name).map(Some)
        } else if condition {
            condition::body(file, owner).map(Some)
        } else if let Some(field) = field {
            field.editable_body(file)
        } else {
            self.editable_body(file, owner)
        }
    }

    fn choices(&self, edits: &Value, check: &CheckChoice<'_>) -> Check<(Vec<Value>, Vec<Alternatives<'_>>)> {
        let fields = self.fields();
        let mut positions = BTreeMap::new();
        let mut revisions = Vec::new();
        let mut moves = Vec::new();
        let mut removed = BTreeSet::new();
        let mut removal = BTreeMap::new();
        for (at, value) in edits.as_array().ok_or("需要编辑数组")?.iter().enumerate() {
            match serde_json::from_value::<Edit>(value.clone()).map_err(|e| e.to_string())? {
                Edit::Revise(edit) => {
                    let owner = fields
                        .get(&edit.revise)
                        .and_then(fields::Field::body_owner)
                        .cloned()
                        .unwrap_or(edit.owner(&batch::target(&edit.revise)?));
                    positions.insert((owner, edit.parameter.clone(), edit.condition, edit.form_argument), at);
                    revisions.push(edit);
                }
                Edit::Remove { remove } => {
                    removal.insert(remove.clone(), (at, None));
                    removed.insert(remove);
                }
                Edit::Retarget(edit) => moves.push(edit),
                _ => (),
            }
        }
        if revisions.is_empty() && removed.is_empty() {
            return Ok((vec![], vec![]));
        }
        if !removed.is_empty() {
            for entry in self.pinned_edits(edits)?.as_array().ok_or("需要编辑数组")? {
                let (package, source) = match serde_json::from_value::<Edit>(entry.clone())
                    .map_err(|e| e.to_string())?
                {
                    Edit::Module { module, .. } => (module.module.join("."), Some(module)),
                    Edit::Patch { patch, .. } => (qualified(&patch)?.pkg, None),
                    _ => continue,
                };
                if let Some((_, replaces)) = removal.get_mut(&package) {
                    if let Some(module) = source {
                        *replaces = Some(module);
                    } else {
                        replaces.get_or_insert_with(|| Box::new(syntax::empty(&package)));
                    }
                }
            }
        }
        let mut files = self
            .syntax()
            .iter()
            .filter(|(_, file)| !removed.contains(&file.module.join(".")))
            .cloned()
            .collect::<Vec<_>>();
        let (_, supplied) = self.revise(&mut files, &removed, &[], revisions, &moves, &BTreeSet::new())?;
        let moved = moves
            .into_iter()
            .map(|m| qualified(&m.retarget))
            .collect::<Check<Vec<_>>>()?;
        let mut selectors = vec![];
        let mut groups = vec![];
        let mut solved = false;
        let members = fields::member_names(&fields);
        for (id, anchor) in self.selectors() {
            // 同一补丁的多个操作共用一个选择器。
            if removed.contains(&id.pkg) || clause(&id.name).1 != 0 {
                continue;
            }
            if moved
                .iter()
                .any(|p| p.pkg == id.pkg && clause(&p.name).0 == id.name)
            {
                continue;
            }
            if let Some((at, replacement)) = removal.get(&anchor.decl.pkg) {
                let (item, group) = self.removed_target(
                    edits,
                    (*at, replacement.as_deref()),
                    &removed,
                    &members,
                    id,
                    anchor,
                    check,
                );
                if let Some(group) = group {
                    solved |= item["candidates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["valid"] == true);
                    groups.push(group);
                }
                selectors.push(item);
                continue;
            }
            if anchor.key == "$entry" {
                continue;
            }
            let parameter = self.parameter(anchor);
            let condition = self.in_condition(anchor);
            let form_argument = self.form_argument(anchor);
            let Some(&at) =
                positions.get(&(anchor.decl.clone(), parameter.map(str::to_owned), condition, form_argument))
            else {
                continue;
            };
            let Some((_, file)) = files
                .iter()
                .find(|(_, file)| file.module.join(".") == anchor.decl.pkg)
            else {
                continue;
            };
            let Some(old) = operation(self, anchor) else {
                continue;
            };
            let whole = anchor.key.ends_with("$expr");
            let field = fields
                .values()
                .find(|f| f.body_owner() == Some(&anchor.decl));
            let mut candidates = vec![];
            let mut keys = Vec::new();
            // 旧位置若从形参 b 移到 c，也列出 c 中相符的候选。
            for (_, dest, _, position) in positions
                .keys()
                .filter(|(owner, _, test, _)| owner == &anchor.decl && *test == condition)
            {
                let Some(body) =
                    self.candidate_body(file, &anchor.decl, dest.as_deref(), condition, *position, field)?
                else {
                    continue;
                };
                for (proposed, pos) in alternatives(&body.block, &old.op, whole) {
                    keys.push(Some(proposed.clone()));
                    let mut batch = edits.clone();
                    let targets = &mut batch[at]["targets"];
                    for (related, _) in self
                        .selectors()
                        .filter(|(peer, _)| peer.pkg == id.pkg && clause(&peer.name).0 == id.name)
                    {
                        if related == id || targets.get(key(related)).is_some() {
                            targets[key(related)] = json!(proposed);
                        }
                    }
                    let mut item =
                        json!({"key":proposed,"position":pos,"parameter":dest,"targets":targets});
                    if position.is_some() { item["formArgument"] = json!(position); }
                    match check(&batch) {
                        Ok((_, next)) => {
                            solved |= !supplied.contains_key(id);
                            item["valid"] = json!(true);
                            describe(&next, id, &mut item);
                        }
                        Err(reason) => {
                            item["valid"] = json!(false);
                            item["error"] = json!(reason);
                        }
                    }
                    candidates.push(item);
                }
            }
            // 保持本次输入已经确认的对应。只对未决选择器搜索共同解。
            if !supplied.contains_key(id) && !keys.is_empty() {
                if keys.iter().any(|k| k.as_ref() == Some(&anchor.key)) {
                    keys.insert(0, None);
                }
                groups.push(Alternatives {
                    edit: at,
                    clause: id,
                    choices: keys
                        .into_iter()
                        .map(|s| s.map(|key| Destination { owner: None, key }))
                        .collect(),
                });
            }
            let captures = self
                .patches()
                .find(|p| &p.id == id)
                .map(|p| &p.api.captures);
            let owner = field.map(fields::Field::id);
            let target = key(owner.as_ref().unwrap_or(&anchor.decl));
            let mut item = json!({"edit":at,"parameter":parameter,"condition":condition,"clause":key(id),"origin":self.origins[&key(id)],
                "target":target,"targetOrigin":self.origins[&target],
                "key":anchor.key,"node":old,"captures":captures,"candidates":candidates});
            if form_argument.is_some() { item["formArgument"] = json!(form_argument); }
            query::describe_callee(self, &anchor.decl, old, &mut item);
            selectors.push(item);
        }
        if solved {
            groups.clear();
        }
        Ok((selectors, groups))
    }

    // 同名重交也要明确确认。其他候选只沿实际目标链回溯到第一个仍在的目标，
    // 再列举其同一词法体内、同一求值阶段的调用。
    fn removed_target<'a>(
        &'a self,
        edits: &Value,
        (edit, reissued): (usize, Option<&File>),
        removed: &BTreeSet<String>,
        members: &BTreeMap<String, String>,
        id: &'a Id,
        original: &'a Anchor,
        check: &CheckChoice<'_>,
    ) -> (Value, Option<Alternatives<'a>>) {
        let owner = |target: &Anchor| {
            let raw = key(&target.decl);
            members.get(&raw).cloned().unwrap_or(raw)
        };
        let target = owner(original);
        let mut item = json!({"edit":edit,"kind":"removed","clause":key(id),"origin":self.origins[&key(id)],
            "target":target,"targetOrigin":self.origins.get(&target),"key":original.key,"chain":[],"candidates":[]});
        describe(self, id, &mut item);
        let mut choices = vec![];
        if let Some(file) = reissued {
            choices.push(Some(Destination {
                owner: Some(target.clone()),
                key: original.key.clone(),
            }));
            // 新包可能拆开了旧位置。只在新包的同名定义及原求值阶段找候选。
            // 语法只负责提出键，位置和来源仍以整批编译的结果为准。
            if original.key != "$entry"
                && let Some(old) = operation(self, original)
                && let Ok(Some(body)) = self.candidate_body(
                    file,
                    &original.decl,
                    self.parameter(original),
                    self.in_condition(original),
                    self.form_argument(original),
                    self.fields().get(&target),
                )
            {
                let mut seen = BTreeSet::from([original.key.clone()]);
                for (key, _) in alternatives(&body.block, &old.op, original.key.ends_with("$expr"))
                {
                    if seen.insert(key.clone()) {
                        choices.push(Some(Destination {
                            owner: Some(target.clone()),
                            key,
                        }));
                    }
                }
            }
        }
        let mut current = original;
        let mut seen = BTreeSet::new();
        while removed.contains(&current.decl.pkg) {
            if !seen.insert(&current.decl) {
                return (item, None);
            }
            let name = owner(current);
            item["chain"].as_array_mut().unwrap().push(json!({
                "owner":name,"key":current.key,"origin":self.origins.get(&name)
            }));
            let Some((_, next)) = self.selectors().find(|(peer, _)| **peer == current.decl) else {
                break;
            };
            current = next;
        }
        if !removed.contains(&current.decl.pkg) {
            let owner = owner(current);
            choices.push(Some(Destination {
                owner: Some(owner.clone()),
                key: current.key.clone(),
            }));
            if operation(self, original).is_some_and(|n| is_call(&n.op)) {
                let whole = original.key.ends_with("$expr");
                for node in self.nodes(&current.decl) {
                    if !is_call(&node.op) {
                        continue;
                    }
                    let key = if whole {
                        format!("{}$expr", node.key)
                    } else {
                        node.key.clone()
                    };
                    let candidate = Anchor {
                        decl: current.decl.clone(),
                        key,
                    };
                    if candidate.key != current.key
                        && self.parameter(current) == self.parameter(&candidate)
                        && self.in_condition(current) == self.in_condition(&candidate)
                        && self.form_argument(current) == self.form_argument(&candidate)
                    {
                        choices.push(Some(Destination {
                            owner: Some(owner.clone()),
                            key: candidate.key,
                        }));
                    }
                }
            }
        }
        if choices.is_empty() {
            return (item, None);
        }
        let group = Alternatives {
            edit,
            clause: id,
            choices,
        };
        let mut candidates = vec![];
        for dest in group.choices.iter().flatten() {
            let mut batch = edits.clone();
            group.apply(&mut batch, dest);
            let owner = dest.owner.as_ref().unwrap();
            let mut candidate = json!({"owner":owner,"key":dest.key,
                "operation":batch.as_array().unwrap().last()});
            match check(&batch) {
                Ok((change, next)) => {
                    candidate["targetOrigin"] = json!(next.origins.get(owner));
                    candidate["valid"] = json!(true);
                    if let Some(change) = change {
                        candidate["change"] = json!(change);
                    }
                    candidate["version"] = json!(next.version());
                    describe(&next, id, &mut candidate);
                }
                Err(error) => {
                    candidate["valid"] = json!(false);
                    candidate["error"] = json!(error);
                }
            }
            candidates.push(candidate);
        }
        item["candidates"] = Value::Array(candidates);
        (item, Some(group))
    }

    fn combinations(&self, edits: &Value, mut groups: Vec<Alternatives<'_>>, report: &mut Value, check: &CheckChoice<'_>) {
        // 只限制自动建议的工作量。作者可先明确某些对应后继续预检，
        // 也可直接提交完整 targets，正常派生没有这个枚举上限。
        const LIMIT: usize = 64;
        // 优先保留原键还在的选择器。只列出已检查的方案中需要最少确认的那些。
        groups.sort_by_key(|g| g.choices[0].is_some());
        let required = groups.iter().filter(|g| g.choices[0].is_some()).count();
        let mut best = groups.len();
        let mut indices = vec![0; groups.len()];
        let mut choices = vec![];
        let mut checked = 0;
        let truncated = loop {
            let selections = groups
                .iter()
                .zip(&indices)
                .filter_map(|(g, &i)| Some((g, g.choices[i].as_ref()?)))
                .collect::<Vec<_>>();
            if selections.len() > 1 {
                if best == required && selections.len() > best {
                    break false;
                }
                if checked == LIMIT {
                    break true;
                }
                checked += 1;
                let mut batch = edits.clone();
                for (g, anchor) in &selections {
                    g.apply(&mut batch, anchor);
                }
                if let Ok((change, next)) = check(&batch)
                    && selections.len() <= best
                {
                    if selections.len() < best {
                        best = selections.len();
                        choices.clear();
                    }
                    let selected = selections
                        .into_iter()
                        .map(|(g, anchor)| {
                            let mut item =
                                json!({"edit":g.edit,"clause":key(g.clause),"key":anchor.key});
                            if let Some(owner) = &anchor.owner {
                                item["owner"] = json!(owner);
                                item["targetOrigin"] = json!(next.origins.get(owner));
                            }
                            describe(&next, g.clause, &mut item);
                            item
                        })
                        .collect::<Vec<_>>();
                    let mut item = json!({"target":next.version(),"choices":selected});
                    next.stamp(&mut item);
                    if let Some(change) = change {
                        item["change"] = json!(change);
                    }
                    choices.push(item);
                }
            }
            // 迭代推进位置组合，不预先分配整个笛卡尔积。
            if !indices.iter_mut().zip(&groups).rev().any(|(i, g)| {
                *i += 1;
                if *i < g.choices.len() {
                    return true;
                }
                *i = 0;
                false
            }) {
                break false;
            }
        };
        report["combinations"] = Value::Array(choices);
        report["combinationSearch"] = json!({"checked":checked,"truncated":truncated});
    }
}

fn is_call(op: &Op) -> bool {
    matches!(
        op,
        Op::Apply { .. } | Op::CallFn | Op::Start { .. } | Op::Schedule { .. }
    )
}
