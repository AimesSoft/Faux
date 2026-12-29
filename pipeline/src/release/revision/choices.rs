//! 只读预检失败时列出可显式指定的对应位置。每次只改一组选择器，
//! 在原始版本上重新检查整批编辑。报告不能代替变更或自动选择位置。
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
        } else if matches!(op, Op::Field { .. } | Op::Resource { .. } | Op::Component { .. })
            && !labels.contains_key(&expr.id)
        {
            // 值的投影直接在表达式上求值，位置投影另有一个读取节点。
            result.push((format!("{key}$read"), expr.pos));
        }
        result.push((key, expr.pos));
    });
    result
}

impl Release {
    /// 有冲突时带回实际来源和重绑目标。简易接口 preview 仍只返回错误文字。
    pub fn preview_with_conflicts(&self, edits: &Value) -> Result<(Change, Self), Value> {
        self.preview(edits).map_err(|error| {
            let selectors = self.choices(edits).unwrap_or_default();
            json!({"error":error,"version":self.version(),"selectors":selectors})
        })
    }

    fn choices(&self, edits: &Value) -> Check<Vec<Value>> {
        let fields = self.fields();
        let mut positions = BTreeMap::new();
        let mut revisions = Vec::new();
        let mut removed = BTreeSet::new();
        for (at, value) in edits.as_array().ok_or("需要编辑数组")?.iter().enumerate() {
            match serde_json::from_value::<Edit>(value.clone()).map_err(|e| e.to_string())? {
                Edit::Revise(edit) => {
                    let owner = fields
                        .get(&edit.revise)
                        .and_then(fields::Field::body_owner)
                        .cloned()
                        .unwrap_or(edit.owner(&batch::target(&edit.revise)?));
                    positions.insert((owner, edit.parameter.clone(), edit.condition), at);
                    revisions.push(edit);
                }
                Edit::Remove { remove } => {
                    removed.insert(remove);
                }
                _ => (),
            }
        }
        if revisions.is_empty() {
            return Ok(vec![]);
        }
        let mut files = self
            .syntax()
            .iter()
            .filter(|(_, file)| !removed.contains(&file.module.join(".")))
            .cloned()
            .collect::<Vec<_>>();
        self.revise(&mut files, &removed, &[], revisions)?;
        let mut selectors = vec![];
        for (id, anchor) in self.selectors() {
            let parameter = self.parameter(anchor);
            let condition = self.in_condition(anchor);
            let Some(&at) =
                positions.get(&(anchor.decl.clone(), parameter.map(str::to_owned), condition))
            else {
                continue;
            };
            // 同一补丁的多个操作共用一个选择器。
            if removed.contains(&id.pkg) || anchor.key == "$entry" || clause(&id.name).1 != 0 {
                continue;
            }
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
            // 旧位置若从形参 b 移到 c，也列出 c 中相符的候选。
            for (_, dest, _) in positions
                .keys()
                .filter(|(owner, _, test)| owner == &anchor.decl && *test == condition)
            {
                let body = match dest {
                    Some(name) => parameters::body(file, &anchor.decl, name)?,
                    None if condition => condition::body(file, &anchor.decl)?,
                    None if let Some(field) = field => {
                        let Some(body) = field.editable_body(file)? else {
                            continue;
                        };
                        body
                    }
                    None => match self.editable_body(file, &anchor.decl)? {
                        Some(body) => body,
                        None => continue,
                    },
                };
                for (proposed, pos) in alternatives(&body.block, &old.op, whole) {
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
                    match self.edit(&batch) {
                        Ok(next) => {
                            item["valid"] = json!(true);
                            if let Some(patch) = next.patches().find(|p| &p.id == id) {
                                item["captures"] = json!(patch.api.captures);
                            }
                            let selected = Anchor {
                                decl: anchor.decl.clone(),
                                key: proposed,
                            };
                            if let Some(node) = operation(&next, &selected) {
                                item["node"] = json!(node);
                                let mut refs = query::references(node).0;
                                refs.extend(fields::projected(node, &next.nodes(&selected.decl)));
                                item["references"] = json!(refs);
                            }
                        }
                        Err(reason) => {
                            item["valid"] = json!(false);
                            item["error"] = json!(reason);
                        }
                    }
                    candidates.push(item);
                }
            }
            let captures = self
                .patches()
                .find(|p| &p.id == id)
                .map(|p| &p.api.captures);
            let owner = field.map(fields::Field::id);
            let target = key(owner.as_ref().unwrap_or(&anchor.decl));
            selectors.push(
                json!({"edit":at,"parameter":parameter,"condition":condition,"clause":key(id),"origin":self.origins[&key(id)],
                "target":target,"targetOrigin":self.origins[&target],
                "key":anchor.key,"node":old,"captures":captures,"candidates":candidates}),
            );
        }
        Ok(selectors)
    }
}
