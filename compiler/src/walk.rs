//! 遍历一段代码里的每条语句和每个表达式。

use crate::ast::*;

pub fn block<'t>(block: &'t Block, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    block_in(block, on_stmt, on_expr, true);
}

/// 当前定义里的语句和表达式。匿名函数节点仍属于外层，它的函数体单独遍历。
pub fn scope<'t>(block: &'t Block, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    block_in(block, on_stmt, on_expr, false);
}

pub(crate) fn block_in<'t>(block: &'t Block, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr), lambdas: bool) {
    for stmt in &block.stmts {
        stmt_in(stmt, on_stmt, on_expr, lambdas);
    }
}

pub fn stmt<'t>(stmt: &'t Stmt, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    stmt_in(stmt, on_stmt, on_expr, true);
}

fn stmt_in<'t>(stmt: &'t Stmt, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr), lambdas: bool) {
        on_stmt(stmt);
        let mut e = |e: &'t Expr| expr_in(e, on_stmt, on_expr, lambdas);
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Return(value) => value.iter().for_each(&mut e),
            StmtKind::Alias { place, .. } => e(place),
            StmtKind::Assign { place, value, .. } => {
                e(place);
                e(value);
            }
            StmtKind::Guard { conds: cs, otherwise: body } | StmtKind::While { conds: cs, body } => {
                conds(cs, on_stmt, on_expr, lambdas);
                block_in(body, on_stmt, on_expr, lambdas);
            }
            StmtKind::Loop(body) | StmtKind::Defer(body) => block_in(body, on_stmt, on_expr, lambdas),
            StmtKind::For { iter: source, body, .. } | StmtKind::With { source, body, .. } => {
                e(source);
                block_in(body, on_stmt, on_expr, lambdas);
            }
            StmtKind::Start(inner) | StmtKind::Expr(inner) => e(inner),
            StmtKind::Break | StmtKind::Continue | StmtKind::Yield { .. } => {}
        }
}

fn conds<'t>(conds: &'t [Cond], on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr), lambdas: bool) {
    for cond in conds {
        match cond {
            Cond::Test(inner) | Cond::Let { value: inner, .. } | Cond::Alias { place: inner, .. } => {
                expr_in(inner, on_stmt, on_expr, lambdas)
            }
        }
    }
}

pub fn expr<'t>(expr: &'t Expr, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    expr_in(expr, on_stmt, on_expr, true);
}

/// 遍历单个表达式，跳过各自拥有声明身份的匿名函数体。
pub fn expression_scope<'t>(expr: &'t Expr, on_expr: &mut dyn FnMut(&'t Expr)) {
    expr_in(expr, &mut |_| {}, on_expr, false);
}

/// 表达式所属的整个词法作用域，包含条件块等内部语句，跳过匿名函数体。
pub fn expression_scope_with_statements<'t>(expr: &'t Expr, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr)) {
    expr_in(expr, on_stmt, on_expr, false);
}

pub(crate) fn expr_in<'t>(expr: &'t Expr, on_stmt: &mut dyn FnMut(&'t Stmt), on_expr: &mut dyn FnMut(&'t Expr), lambdas: bool) {
    on_expr(expr);
    let mut e = |e: &'t Expr| expr_in(e, on_stmt, on_expr, lambdas);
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
        | ExprKind::Labeled { inner, .. } => e(inner),
        ExprKind::Binary { left, right, .. } => {
            e(left);
            e(right);
        }
        ExprKind::If { conds: cs, then, otherwise } => {
            conds(cs, on_stmt, on_expr, lambdas);
            block_in(then, on_stmt, on_expr, lambdas);
            if let Some(otherwise) = otherwise {
                expr_in(otherwise, on_stmt, on_expr, lambdas);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            e(scrutinee);
            arms.iter().for_each(|arm| e(&arm.body));
        }
        ExprKind::Block(body) => block_in(body, on_stmt, on_expr, lambdas),
        ExprKind::Lambda { body, .. } if lambdas => block_in(body, on_stmt, on_expr, lambdas),
        ExprKind::Lambda { .. } => {}
        ExprKind::Define(define) => {
            e(&define.target);
            e(&define.value);
        }
    }
}
