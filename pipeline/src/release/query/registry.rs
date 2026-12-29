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
        if let Some(body) = self.body(file, owner) {
            faux::walk::scope(body, &mut |_| {}, &mut visit);
        } else {
            faux::walk::expr(self.value_expression(file, owner)?, &mut |_| {}, &mut visit);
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
        checks
    }
}
