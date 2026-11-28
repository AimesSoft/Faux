//! 遍历一段代码里的每条语句和每个表达式。

use crate::ast::*;

pub fn block<'t>(block: &'t Block, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    for stmt in &block.stmts {
        self::stmt(stmt, on_stmt, on_expr);
    }
}

pub fn stmt<'t>(stmt: &'t Stmt, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
        on_stmt(stmt);
        let mut e = |e: &'t Expr| expr(e, on_stmt, on_expr);
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Return(value) => value.iter().for_each(&mut e),
            StmtKind::Alias { place, .. } => e(place),
            StmtKind::Assign { place, value, .. } => {
                e(place);
                e(value);
            }
            StmtKind::Guard { conds: cs, otherwise: body } | StmtKind::While { conds: cs, body } => {
                conds(cs, on_stmt, on_expr);
                self::block(body, on_stmt, on_expr);
            }
            StmtKind::Loop(body) | StmtKind::Defer(body) => self::block(body, on_stmt, on_expr),
            StmtKind::For { iter: source, body, .. } | StmtKind::With { source, body, .. } => {
                e(source);
                self::block(body, on_stmt, on_expr);
            }
            StmtKind::Emit(inner) | StmtKind::Start(inner) | StmtKind::Expr(inner) => e(inner),
            StmtKind::Break | StmtKind::Continue | StmtKind::Yield { .. } => {}
        }
}

fn conds<'t>(conds: &'t [Cond], on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    for cond in conds {
        match cond {
            Cond::Test(inner) | Cond::Let { value: inner, .. } | Cond::Alias { place: inner, .. } => {
                expr(inner, on_stmt, on_expr)
            }
        }
    }
}

pub fn expr<'t>(expr: &'t Expr, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    on_expr(expr);
    let mut e = |e: &'t Expr| self::expr(e, on_stmt, on_expr);
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Decimal(_) | ExprKind::Str(_) | ExprKind::Bool(_) | ExprKind::None => {}
        ExprKind::Name(_) => {}
        ExprKind::Tuple(items) | ExprKind::Array(items) => items.iter().for_each(e),
        ExprKind::Record { fields, .. } => fields.iter().for_each(|(_, value)| e(value)),
        ExprKind::Update { base, fields } => {
            e(base);
            fields.iter().for_each(|(_, value)| e(value));
        }
        ExprKind::Field { base, .. } => e(base),
        ExprKind::Index { base, index } => {
            e(base);
            e(index);
        }
        ExprKind::Call { callee, args, .. } => {
            e(callee);
            args.iter().for_each(|arg| e(&arg.value));
        }
        ExprKind::Unary { operand: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Force(inner)
        | ExprKind::Labeled { inner, .. }
        | ExprKind::Lambda { body: inner, .. } => e(inner),
        ExprKind::Binary { left, right, .. } => {
            e(left);
            e(right);
        }
        ExprKind::If { conds: cs, then, otherwise } => {
            conds(cs, on_stmt, on_expr);
            block(then, on_stmt, on_expr);
            if let Some(otherwise) = otherwise {
                self::expr(otherwise, on_stmt, on_expr);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            e(scrutinee);
            arms.iter().for_each(|arm| e(&arm.body));
        }
        ExprKind::Block(body) => block(body, on_stmt, on_expr),
        ExprKind::Define(define) => {
            e(&define.target);
            e(&define.value);
        }
    }
}
