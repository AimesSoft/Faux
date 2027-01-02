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
    // 落在同一个节点上的标签，由外到内。
    let mut labels = BTreeMap::<_, Vec<&String>>::new();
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
        let mut names = labels.remove(&expr.id).unwrap_or_default();
        // 外面写得了标签的 move 自己另有一个节点，标签属于它，不往里传。
        let moves = matches!(expr.kind, ExprKind::Unary { op: ast::UnOp::Move, .. });
        if let Some(inner) = syntax::transparent(expr).filter(|_| !moves) {
            if let ExprKind::Labeled { label, .. } = &expr.kind { names.push(label); }
            labels.insert(inner.id, names);
            return;
        }
        if !resembles(op, expr) {
            return;
        }
        let own = || format!("e{}", expr.id.0);
        let outer = names.first().map_or_else(own, |label| label.to_string());
        let inner = names.last().map_or_else(own, |label| label.to_string());
        if resembles(&Op::CallFn, expr) {
            if !whole && is_call(op) {
                result.push((inner, expr.pos));
                return;
            }
            // 原来选中的是整个表达式。调用外面补出的一层带后缀，标签叠用时改以最外面的标签为键。
            let wrapped = names.len() <= 1;
            if wrapped { result.push((format!("{inner}$expr"), expr.pos)); }
            // 内建操作没有这一层。原来是块或其他操作时，新的位置也可能是内建操作。
            if !wrapped || !whole { result.push((outer, expr.pos)); }
            return;
        }
        if names.is_empty() && matches!(op, Op::Field { .. } | Op::Resource { .. } | Op::Component { .. }) {
            // 值的投影直接在表达式上求值，位置投影另有一个读取节点。
            result.push((format!("{outer}$read"), expr.pos));
        }
        result.push((outer, expr.pos));
    });
    result
}

impl Release {
    // 候选选中的是整个调用还是调用阶段，应当与原来相同。两者求被调值、实参和延迟的次序不同。调用
    // 以外的操作没有单独的阶段，总是整个表达式。
    fn keeps_stage(&self, next: &Release, id: &Id) -> Check<()> {
        let find = |release: &'_ Release| {
            let target = release.selectors().find(|(other, _)| *other == id)?.1;
            let (node, whole) = selected(release, target)?;
            Some(whole || !is_call(&node.op))
        };
        match (find(self), find(next)) {
            (Some(before), Some(after)) if before != after => {
                Err("选中的求值阶段与原来不同".into())
            }
            _ => Ok(()),
        }
    }
}

type Methods = BTreeMap<Id, faux::MethodOwner>;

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
        let (change, candidate) = self.structured_preview(edits).map_err(|error| {
            let uses = self.pinned_edits(edits).map(|edits| self.pending_uses(&edits, None));
            self.conflict_report(edits, error, None, &BTreeMap::new(), &uses.unwrap_or_default())
        })?;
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
        appended: &BTreeMap<String, Vec<Function>>,
        uses: &[StaleUse],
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
        // 旧用法和补丁目标可能都要确认。下面试验的各种对应先带上所需的确认，两者要一起提交。
        let mut proposed = edits.clone();
        if !uses.is_empty() {
            let operations = signature_uses::confirmations(uses);
            if let Some(edits) = proposed.as_array_mut() { edits.extend(operations.iter().cloned()); }
            report["signatures"] = json!({"uses":signature_uses::listed(uses),"operations":operations,
                "valid":check(&proposed).is_ok()});
        }
        let edits = &proposed;
        let methods = self.proposed_methods(edits, appended);
        if let Ok((mut selectors, mut groups)) = self.choices(edits, &methods, &check) {
            self.shadowed(edits, &methods, &mut selectors, &mut groups, &check);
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

    fn choices(
        &self,
        edits: &Value,
        methods: &Methods,
        check: &CheckChoice<'_>,
    ) -> Check<(Vec<Value>, Vec<Alternatives<'_>>)> {
        let fields = self.fields();
        let mut positions = BTreeMap::new();
        let mut revisions = Vec::new();
        let mut moves = Vec::new();
        let mut signatures = Vec::new();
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
                // 作者写的文本先固定成语法，与实际派生相同。
                Edit::Signature(edit) => {
                    let pinned = self.pinned_signature(edit, value.clone())?;
                    signatures.push((at, serde_json::from_value(pinned).map_err(|e| e.to_string())?));
                }
                _ => (),
            }
        }
        if revisions.is_empty() && removed.is_empty() && signatures.is_empty() {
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
        let (mut introductions, supplied) = self.revise(&mut files, &removed, &[], revisions, &moves, &BTreeSet::new())?;
        let mut resigned = BTreeMap::new();
        for (at, edit) in signatures {
            let signed = self.sign(&mut files, &mut introductions, &[edit])?;
            resigned.extend(signed.resigned.into_iter().map(|id| (id, at)));
        }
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
                    (&members, methods),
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
            if let Some((function, at)) = self.signature_target(anchor, &resigned) {
                let (item, group) = self.resigned_target(
                    edits, (at, function), &files, (&members, methods), id, anchor, check,
                );
                solved |= item["candidates"].as_array().unwrap().iter().any(|c| c["valid"] == true);
                groups.push(group);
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
            let Some((old, whole)) = selected(self, anchor) else {
                continue;
            };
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
                    let checked = check(&batch).and_then(|(_, next)| {
                        self.keeps_stage(&next, id)?;
                        Ok(next)
                    });
                    match checked {
                        Ok(next) => {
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

    // 本次编辑新写的方法。编辑本身不能解析时没有候选可列，也就不需要它们。
    fn proposed_methods(&self, edits: &Value, appended: &BTreeMap<String, Vec<Function>>) -> Methods {
        let mut files = self.syntax().to_vec();
        let mut added = vec![];
        for edit in self.pinned_edits(edits).iter().filter_map(Value::as_array).flatten() {
            match serde_json::from_value(edit.clone()) {
                Ok(Edit::Module { module, path, .. }) => added.push((path.unwrap_or_default(), *module)),
                Ok(Edit::Remove { remove }) => files.retain(|(_, file)| file.module.join(".") != remove),
                _ => (),
            }
        }
        for (_, file) in &mut files {
            for item in appended.get(&file.module.join(".")).into_iter().flatten() {
                if item.append(file).is_err() { return Methods::new(); }
            }
        }
        files.extend(added);
        self.added_methods(&files)
    }

    // 新方法与补丁选中的字段同名时，补丁目标原来的写法会改指方法。
    // 字段本身没有变化，列出用明确地址重选它的操作。
    fn shadowed<'a>(
        &'a self,
        edits: &Value,
        methods: &Methods,
        selectors: &mut Vec<Value>,
        groups: &mut Vec<Alternatives<'a>>,
        check: &CheckChoice<'_>,
    ) {
        if methods.is_empty() { return; }
        let mut moved = BTreeSet::new();
        let mut removed = BTreeSet::new();
        for edit in edits.as_array().into_iter().flatten() {
            match serde_json::from_value(edit.clone()) {
                Ok(Edit::Remove { remove }) => { removed.insert(remove); }
                Ok(Edit::Retarget(edit)) => { moved.insert(edit.retarget); }
                _ => (),
            }
        }
        let fields = self.fields();
        for (id, anchor) in self.selectors().filter(|(id, _)| clause(&id.name).1 == 0) {
            let Some((target, field)) = self.target_member(&anchor.decl)
                .and_then(|name| fields.get_key_value(&name)) else { continue };
            if removed.contains(&id.pkg) || removed.contains(&anchor.decl.pkg)
                || moved.contains(&key(id))
            {
                continue;
            }
            // 同批还改了默认值时，已有的候选只换键，沿用的写法会落到方法上。方法里若
            // 恰好有相同的标签，它们也能通过检查，仍须换成明确的字段地址。
            let mut keys = vec![anchor.key.clone()];
            let listed = selectors.iter().position(|item| item["clause"] == key(id));
            // 源码写法是否改指方法看类型，编辑地址是否被占用看声明所在的模块和名字。
            // 导入的同名类型上的方法只占用地址。
            let raw = format!("{}.{}", key(field.owner), field.member.name);
            let taken = methods.keys().any(|method| key(method) == raw);
            let shadowed = !self.names_member(id) && field.shadowed_by(methods, &id.pkg).is_some();
            if !shadowed && (!taken || listed.is_none()) { continue; }
            if let Some(at) = listed {
                let previous = &selectors[at]["candidates"];
                let previous = previous.as_array().map_or(&[][..], Vec::as_slice);
                keys = previous.iter().filter_map(|item| item["key"].as_str().map(str::to_owned)).collect();
                if keys.is_empty() { continue; }
                selectors.remove(at);
                groups.retain(|group| group.clause != id);
            }
            // 匿名函数仍用自己的地址，字段在有同名方法时要换用 #member。
            let owner = if anchor.decl.derivation().is_some() {
                key(&anchor.decl)
            } else if taken {
                format!("{}.#member.{}", key(field.owner), field.member.name)
            } else {
                target.clone()
            };
            let group = Alternatives {
                edit: edits.as_array().map_or(0, Vec::len),
                clause: id,
                choices: keys.into_iter().map(|key| Some(Destination { owner: Some(owner.clone()), key })).collect(),
            };
            let mut item = json!({"kind":"shadowed","clause":key(id),"origin":self.origins[&key(id)],
                "target":target,"targetOrigin":self.origins.get(target),"key":anchor.key});
            describe(self, id, &mut item);
            item["candidates"] = self.candidates(edits, &group, check);
            selectors.push(item);
            groups.push(group);
        }
    }

    // 同名重交也要明确确认。其他候选只沿实际目标链回溯到第一个仍在的目标，
    // 再列举其同一词法体内、同一求值阶段的调用。
    fn removed_target<'a>(
        &'a self,
        edits: &Value,
        (edit, reissued): (usize, Option<&File>),
        removed: &BTreeSet<String>,
        (members, methods): (&BTreeMap<String, String>, &Methods),
        id: &'a Id,
        original: &'a Anchor,
        check: &CheckChoice<'_>,
    ) -> (Value, Option<Alternatives<'a>>) {
        let owner = |target: &Anchor| {
            let raw = key(&target.decl);
            members.get(&raw).cloned().unwrap_or(raw)
        };
        // 列出的操作按候选版书写。同批新增了同名方法时，字段原来的地址已指方法。
        let address = |target: &Anchor| {
            let name = owner(target);
            match members.contains_key(&key(&target.decl)) && methods.keys().any(|method| key(method) == name) {
                true => qualified(&name).map_or(name, |id| key(&batch::explicit_member(id))),
                false => name,
            }
        };
        let target = owner(original);
        let mut item = json!({"edit":edit,"kind":"removed","clause":key(id),"origin":self.origins[&key(id)],
            "target":target,"targetOrigin":self.origins.get(&target),"key":original.key,"chain":[],"candidates":[]});
        describe(self, id, &mut item);
        let mut choices = vec![];
        if let Some(file) = reissued {
            choices.push(Some(Destination {
                owner: Some(address(original)),
                key: original.key.clone(),
            }));
            // 新包可能拆开了旧位置。只在新包的同名定义及原求值阶段找候选。
            // 语法只负责提出键，位置和来源仍以整批编译的结果为准。
            if original.key != "$entry"
                && let Some((old, whole)) = selected(self, original)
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
                for (key, _) in alternatives(&body.block, &old.op, whole)
                {
                    if seen.insert(key.clone()) {
                        choices.push(Some(Destination {
                            owner: Some(address(original)),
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
            let owner = address(current);
            choices.push(Some(Destination {
                owner: Some(owner.clone()),
                key: current.key.clone(),
            }));
            if let Some((_, whole)) = selected(self, original).filter(|(n, _)| is_call(&n.op)) {
                let nodes = self.nodes(&current.decl);
                for node in &nodes {
                    if !is_call(&node.op) {
                        continue;
                    }
                    let key = if whole {
                        // 标签叠用时，整个调用以最外面的标签为键。
                        let mut outer = nodes.iter().filter(|outer| outer.op == Op::Block);
                        let outer = outer.find(|outer| match &outer.edges[..] {
                            [edge] if edge.child == node.key => self.wraps_call(&current.decl, outer, node),
                            _ => false,
                        });
                        outer.map_or_else(|| format!("{}$expr", node.key), |outer| outer.key.clone())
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
        item["candidates"] = self.candidates(edits, &group, check);
        (item, Some(group))
    }

    // 目标函数改了签名，或选中的调用以它为被调者。原位置仍在，确认后沿用，函数体
    // 也改过时再列出体内相符的位置。
    fn resigned_target<'a>(
        &'a self,
        edits: &Value,
        (edit, function): (usize, &Id),
        files: &[Syntax],
        (members, methods): (&BTreeMap<String, String>, &Methods),
        id: &'a Id,
        anchor: &'a Anchor,
        check: &CheckChoice<'_>,
    ) -> (Value, Alternatives<'a>) {
        let raw = key(&anchor.decl);
        let target = members.get(&raw).cloned().unwrap_or(raw);
        let owner = match members.contains_key(&key(&anchor.decl)) && methods.keys().any(|m| key(m) == target) {
            true => qualified(&target).map_or(target.clone(), |id| key(&batch::explicit_member(id))),
            false => target.clone(),
        };
        let mut item = json!({"edit":edit,"kind":"signature","clause":key(id),"origin":self.origins[&key(id)],
            "function":key(function),"target":target,"targetOrigin":self.origins.get(&target),"key":anchor.key});
        describe(self, id, &mut item);
        let mut keys = vec![anchor.key.clone()];
        let file = files.iter().find(|(_, file)| file.module.join(".") == anchor.decl.pkg);
        if anchor.key != "$entry"
            && let Some((_, file)) = file
            && let Some(old) = operation(self, anchor)
            && let Ok(Some(body)) = self.candidate_body(
                file, &anchor.decl, self.parameter(anchor), self.in_condition(anchor),
                self.form_argument(anchor), self.fields().get(&target),
            )
        {
            let found = alternatives(&body.block, &old.op, anchor.key.ends_with("$expr"));
            keys.extend(found.into_iter().map(|(key, _)| key).filter(|key| *key != anchor.key));
        }
        let group = Alternatives {
            edit: edits.as_array().map_or(0, Vec::len),
            clause: id,
            choices: keys.into_iter().map(|key| Some(Destination { owner: Some(owner.clone()), key })).collect(),
        };
        item["candidates"] = self.candidates(edits, &group, check);
        (item, group)
    }

    fn candidates(&self, edits: &Value, group: &Alternatives<'_>, check: &CheckChoice<'_>) -> Value {
        let mut candidates = vec![];
        for dest in group.choices.iter().flatten() {
            let mut batch = edits.clone();
            group.apply(&mut batch, dest);
            let owner = dest.owner.as_ref().unwrap();
            let mut candidate = json!({"owner":owner,"key":dest.key,
                "operation":batch.as_array().unwrap().last()});
            let checked = check(&batch).and_then(|(change, next)| {
                self.keeps_stage(&next, group.clause)?;
                Ok((change, next))
            });
            match checked {
                Ok((change, next)) => {
                    candidate["targetOrigin"] = json!(next.origins.get(&self.reported_address(&next, owner.clone())));
                    candidate["valid"] = json!(true);
                    if let Some(change) = change {
                        candidate["change"] = json!(change);
                    }
                    candidate["version"] = json!(next.version());
                    describe(&next, group.clause, &mut candidate);
                }
                Err(error) => {
                    candidate["valid"] = json!(false);
                    candidate["error"] = json!(error);
                }
            }
            candidates.push(candidate);
        }
        Value::Array(candidates)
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
                    && selections.iter().all(|(g, _)| self.keeps_stage(&next, g.clause).is_ok())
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
                                item["targetOrigin"] = json!(next.origins.get(&self.reported_address(&next, owner.clone())));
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

pub(super) fn is_call(op: &Op) -> bool {
    matches!(
        op,
        Op::Apply { .. } | Op::CallFn | Op::Start { .. } | Op::Schedule { .. }
    )
}
