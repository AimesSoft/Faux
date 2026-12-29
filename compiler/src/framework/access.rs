//! 运行器调用对状态的访问。源码断言与组合效果使用同一份绑定和参数解释。
use super::{arguments, query};
use crate::{
    ast::{Expr, ExprKind},
    check::Checked,
    resolve::{Resolution, SymId, Target},
    types::Ty,
};

pub(crate) enum Access {
    Read,
    Write,
}

/// 只有在没有常规调用计划时才查询运行器。无法枚举的状态集合用 None 表示。
pub(crate) fn call_access(
    res: &Resolution,
    checked: &Checked,
    file: usize,
    call: &Expr,
    mut record: impl FnMut(Option<SymId>),
) -> Option<Access> {
    if res.runner.primitives.is_empty() {
        return None;
    }
    let ExprKind::Call { callee, .. } = &call.kind else {
        return None;
    };
    let column = |expr: &Expr| match res.refs.get(&(file, expr.id)) {
        Some(Target::Sym(id)) => Some(*id),
        _ => None,
    };
    if let Some(name) = res.intrinsic_name(file, callee) {
        return Some(match name.as_str() {
            "snapshot" => {
                record(None);
                Access::Read
            }
            "spawn" | "destroy" => {
                record(None);
                Access::Write
            }
            "emit" => Access::Write,
            "events" | "inputs" | "pairs" => Access::Read,
            _ if query(name).is_some() => {
                for arg in arguments(call) {
                    let term = match &arg.value.kind {
                        ExprKind::Unary { operand, .. } | ExprKind::Try(operand) => {
                            operand.as_ref()
                        }
                        _ => &arg.value,
                    };
                    record(column(term));
                }
                Access::Read
            }
            _ => return None,
        });
    }
    let ExprKind::Field { base, name } = &callee.kind else {
        return None;
    };
    if checked.types.get(&(file, base.id)) != Some(&Ty::Entity) {
        return None;
    }
    let [arg] = arguments(call) else { return None };
    match name.as_str() {
        "has" | "remove" => {
            record(column(&arg.value));
            Some(if name == "has" {
                Access::Read
            } else {
                Access::Write
            })
        }
        "add" => {
            record(match checked.types.get(&(file, arg.value.id)) {
                Some(Ty::Record(id)) => Some(*id),
                _ => None,
            });
            Some(Access::Write)
        }
        _ => None,
    }
}
