//! 可选条目在类型化图中可能已成为空值。只有原语法为条目探测且类型
//! 确认注册表身份时，才把这一处识别成缺失前提，不能把普通 none 算入。
use super::*;
use ast::ExprKind;

impl Release {
    pub(in crate::release) fn registry_lookup(
        &self,
        owner: &Id,
        node: &Node,
    ) -> Option<(String, String, bool)> {
        let present = match &node.op {
            Op::Construct { form, .. } if form == "none" => false,
            Op::Lift => true,
            _ => return None,
        };
        let Ty::App { head, arg } = &node.ty else {
            return None;
        };
        if !matches!(head.as_ref(),Ty::Prim{name} if name=="optional") {
            return None;
        }
        let Ty::App { head, arg } = arg.as_ref() else {
            return None;
        };
        if !matches!(head.as_ref(),Ty::Prim{name} if name=="Id") {
            return None;
        }
        let Ty::Named { id } = arg.as_ref() else {
            return None;
        };
        let index = self
            .modules()
            .iter()
            .position(|module| module.pkg == owner.pkg)?;
        let file = &self.syntax()[index].1;
        let mut result = None;
        let mut visit = |expr: &ast::Expr| {
            let value = match &expr.kind {
                ExprKind::Labeled { label, inner } if node.named && label == &node.key => {
                    inner.as_ref()
                }
                _ if !node.named && node.key == format!("e{}", expr.id.0) => expr,
                _ => return,
            };
            if let ExprKind::Try(lookup) = &value.kind
                && let ExprKind::Field { name, .. } = &lookup.kind
            {
                result = Some((key(id), name.clone(), present));
            }
        };
        // 默认参数和登记实参也能写 R.key?。只看本声明的词法范围，
        // 避免内层匿名函数中同名的标签遮住外层的探测。
        if let Some(i) = self.form_index(owner) {
            let app = &file.applications[i].1;
            for (_, args) in &app.clauses {
                for (_, expr) in args {
                    faux::walk::expression_scope(expr, &mut visit);
                }
            }
        } else if let Some(body) = self.body(file, owner) {
            if let Some(routine) = syntax::routine(file, owner) {
                for expr in routine.params.iter().filter_map(|p| p.default.as_ref()) {
                    faux::walk::expression_scope(expr, &mut visit);
                }
            }
            faux::walk::scope(body, &mut |_| {}, &mut visit);
        } else {
            faux::walk::expression_scope(self.value_expression(file, owner)?, &mut visit);
        }
        let (_, entry, _) = result.as_ref()?;
        if present {
            let child = &node.edges.first()?.child;
            let source = self
                .nodes(owner)
                .into_iter()
                .find(|item| &item.key == child)?;
            if !matches!(&source.op, Op::EntryId { registry, key } if registry == id && key == entry)
            {
                return None;
            }
        }
        result
    }

    pub(super) fn registrations(&self, target: &Id) -> Vec<Value> {
        let mut items = vec![];
        for scope in self.definitions_by_module().flat_map(faux::lineage::scopes) {
            for node in scope.nodes() {
                let (registry, entry) = match &node.op {
                    Op::Register { registry, key } => (registry, Some(key.as_str())),
                    Op::RegisterValue { registry } => {
                        let name = node
                            .edges
                            .first()
                            .and_then(|edge| scope.nodes().find(|child| child.key == edge.child))
                            .and_then(|key| match &key.op {
                                Op::Lit { v } => v.as_str(),
                                _ => None,
                            });
                        (registry, name)
                    }
                    _ => continue,
                };
                let value = self
                    .entries
                    .get(scope.id)
                    .map_or(scope.id, |source| &source.value);
                if scope.id == target || registry == target || value == target {
                    let owner = key(scope.id);
                    items.push(json!({"owner":owner,"valueOwner":key(value),"registry":key(registry),"entry":entry,
                        "unknown":entry.is_none(),"key":node.key,"site":node.site,"origin":self.origins.get(&owner)}));
                }
            }
        }
        items
    }

    // 只有实际生成了该声明的应用才是它的来源。调度器接管的阶段
    // 没有独立登记或函数体，其余无体登记不占用同名函数。
    pub(super) fn declaration_form(&self, index: usize, id: &Id) -> Option<&str> {
        if id.derivation().is_some() { return None; }
        self.forms.applications.iter()
            .find(|app| app.file == index && app.name == id.name && (app.callback ||
                !self.entries.iter().any(|(owner, e)| owner.pkg == id.pkg && e.target == app.target)))
            .map(|app| app.form.name.as_str())
    }

    pub(super) fn registry_checks(&self, target: &Id) -> Vec<Value> {
        let name = key(target);
        let mut checks = vec![];
        for module in self.definitions_by_module() {
            for scope in faux::lineage::scopes(module) {
                for node in scope.nodes() {
                    if let Some((registry, entry, present)) = self.registry_lookup(scope.id, node)
                        && (scope.id == target || registry == name)
                    {
                        checks.push(json!({"owner":key(scope.id),"key":node.key,"registry":registry,"entry":entry,"present":present}));
                    }
                }
            }
        }
        self.visit_forms(|form, declared, owner, value| {
            let callback = form.callback.then(|| key(declared));
            let file = &self.syntax()[form.file].0;
            for check in &form.checks {
                if target != owner && target != value && target != &form.registry
                    && target != &check.registry && !(form.callback && target == declared)
                {
                    continue;
                }
                let owner = key(owner);
                checks.push(json!({
                    "owner":owner,"valueOwner":key(value),"callback":callback,
                    "form":key(&form.form),"clause":check.clause,"field":check.field,
                    "registration":{"registry":key(&form.registry),"entry":form.name},
                    "registry":key(&check.registry),"entry":check.entry,"present":check.present,
                    "key":format!("form/{}",check.argument.0),"origin":self.origins.get(&owner),
                    "argument":check.argument.0,"reference":check.reference,
                    "site":{"pkg":declared.pkg,"file":file,"line":check.pos.line,"column":check.pos.col}
                }));
            }
        });
        checks
    }

    fn visit_forms(&self, mut visit: impl FnMut(&faux::emit::FormRegistration, &Id, &Id, &Id)) {
        if self.forms.applications.is_empty() { return; }
        // 登记与声明形式用同一模块内的目标节点对应。标准调度器会将登记
        // 降级到阶段或函数，这时可以按该声明反查，无需构造虚拟的值函数。
        let entries: std::collections::HashMap<_, _> = self.entries.iter()
            .map(|(id, record)| ((id.pkg.as_str(), record.target), (id, &record.value)))
            .collect();
        for form in &self.forms.applications {
            let declared = Id::named(self.modules()[form.file].pkg.clone(), form.name.clone());
            let (owner, value) = entries.get(&(declared.pkg.as_str(), form.target))
                .copied().unwrap_or((&declared, &declared));
            visit(form, &declared, owner, value);
        }
    }

    pub(super) fn form_bindings(&self, index: usize) -> (Vec<Value>, Vec<Value>) {
        let pkg = &self.modules()[index].pkg;
        let (path, file) = &self.syntax()[index];
        let mut uses = BTreeMap::<_, Vec<Value>>::new();
        let mut applications = vec![];
        self.visit_forms(|form, declared, owner, value| {
            if form.file != index && &form.form.pkg != pkg { return; }
            let callback = form.callback.then(|| key(declared));
            let item = json!({"form":key(&form.form),"registry":key(&form.registry),"entry":form.name,
                "owner":key(owner),"valueOwner":key(value),"callback":callback,
                "site":{"pkg":declared.pkg,"file":self.syntax()[form.file].0,
                    "line":form.pos.line,"column":form.pos.col}});
            if form.file == index { applications.push(item.clone()); }
            if &form.form.pkg == pkg { uses.entry(form.form.clone()).or_default().push(item); }
        });
        let declarations = file.forms.iter().map(|form| {
            let id = Id::named(pkg.clone(), form.name.clone());
            let definition = &self.forms.declarations[&id];
            let fields = form.fields.iter().map(|(clause, field)| json!({
                "clause":clause,"field":field,
                "provider":definition.field_providers.get(field).unwrap_or(&definition.record.pkg),
                "registry":definition.field_registries.get(field).map(key)
            })).collect::<Vec<_>>();
            json!({"id":key(&id),"registry":key(&definition.registry),"record":key(&definition.record),
                "fields":fields,"uses":uses.remove(&id).unwrap_or_default(),
                "site":{"pkg":pkg,"file":path,"line":form.pos.line,"column":form.pos.col}})
        }).collect();
        (declarations, applications)
    }
}
