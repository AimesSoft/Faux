use crate::ast::*;
mod composed;
pub use composed::check_linear;

const ZERO: u8 = 1;
const ONE: u8 = 2;

#[derive(Clone, Copy, Default)]
struct Flow {
    normal: u8,
    returned: u8,
    broke: u8,
    continued: u8,
}

impl Flow {
    fn normal(counts: u8) -> Self {
        Self { normal: counts, ..Self::default() }
    }

    fn join(self, other: Self) -> Self {
        Self {
            normal: self.normal | other.normal,
            returned: self.returned | other.returned,
            broke: self.broke | other.broke,
            continued: self.continued | other.continued,
        }
    }

    fn then(mut self, next: impl FnOnce(u8) -> Self) -> Self {
        let counts = std::mem::take(&mut self.normal);
        if counts == 0 { self } else { self.join(next(counts)) }
    }
}

pub fn verify(body: &Block, is_next: impl Fn(&Expr) -> bool, propagates: impl Fn(&Expr) -> bool) -> bool {
    let mut analysis = Analysis { is_next, propagates, invalid: false };
    let flow = analysis.block(body, ZERO);
    !analysis.invalid && (flow.normal | flow.returned) & ZERO == 0
}

struct Analysis<F, P> {
    is_next: F,
    propagates: P,
    invalid: bool,
}

impl<F: Fn(&Expr) -> bool, P: Fn(&Expr) -> bool> Analysis<F, P> {
    fn block(&mut self, block: &Block, counts: u8) -> Flow {
        block.stmts.iter().fold(Flow::normal(counts), |flow, stmt| {
            flow.then(|counts| self.stmt(stmt, counts))
        })
    }

    fn conds(&mut self, conds: &[Cond], counts: u8) -> (Flow, u8) {
        let mut flow = Flow::normal(counts);
        let mut failed = 0;
        for cond in conds {
            let expr = match cond {
                Cond::Test(expr) | Cond::Let { value: expr, .. } | Cond::Alias { place: expr, .. } => expr,
            };
            flow = flow.then(|counts| self.expr(expr, counts));
            if !matches!(cond, Cond::Test(expr) if matches!(expr.kind, ExprKind::Bool(true))) {
                failed |= flow.normal;
            }
            if matches!(cond, Cond::Test(expr) if matches!(expr.kind, ExprKind::Bool(false))) {
                flow.normal = 0;
            }
        }
        (flow, failed)
    }

    fn repeat(&mut self, counts: u8, conds: &[Cond], body: &Block, may_end: bool) -> Flow {
        let mut pending = counts;
        let mut seen = 0;
        let mut result = Flow::default();
        while pending != 0 {
            seen |= pending;
            let (flow, failed) = self.conds(conds, pending);
            let iteration = flow.then(|counts| self.block(body, counts));
            result.normal |= failed | iteration.broke | if may_end { pending } else { 0 };
            result.returned |= iteration.returned;
            pending = (iteration.normal | iteration.continued) & !seen;
        }
        result
    }

    fn stmt(&mut self, stmt: &Stmt, counts: u8) -> Flow {
        match &stmt.kind {
            StmtKind::Let { value, .. } => Flow::normal(counts).then(|counts| {
                value.as_ref().map_or(Flow::normal(counts), |expr| self.expr(expr, counts))
            }),
            StmtKind::Alias { place, .. } => self.expr(place, counts),
            StmtKind::Assign { place, value, .. } => {
                self.expr(place, counts).then(|counts| self.expr(value, counts))
            }
            StmtKind::Guard { conds, otherwise } => {
                let (flow, failed) = self.conds(conds, counts);
                flow.join(Flow::normal(failed).then(|counts| self.block(otherwise, counts)))
            }
            StmtKind::While { conds, body } => self.repeat(counts, conds, body, false),
            StmtKind::Loop(body) => self.repeat(counts, &[], body, false),
            StmtKind::For { iter, body, .. } => {
                self.expr(iter, counts).then(|counts| self.repeat(counts, &[], body, true))
            }
            StmtKind::With { source, body, .. } => {
                self.expr(source, counts).then(|counts| self.block(body, counts))
            }
            StmtKind::Return(value) => {
                let mut flow = value.as_ref().map_or(Flow::normal(counts), |expr| self.expr(expr, counts));
                flow.returned |= std::mem::take(&mut flow.normal);
                flow
            }
            StmtKind::Break => Flow { broke: counts, ..Flow::default() },
            StmtKind::Continue => Flow { continued: counts, ..Flow::default() },
            StmtKind::Defer(body) => {
                crate::walk::block(body, &mut |_| {}, &mut |expr| {
                    self.invalid |= (self.is_next)(expr);
                });
                Flow::normal(counts)
            }
            StmtKind::Start(expr) | StmtKind::Expr(expr) => self.expr(expr, counts),
            StmtKind::Yield { .. } => Flow::normal(counts),
        }
    }

    fn seq<'e>(&mut self, counts: u8, items: impl IntoIterator<Item = &'e Expr>) -> Flow {
        items.into_iter().fold(Flow::normal(counts), |flow, expr| {
            flow.then(|counts| self.expr(expr, counts))
        })
    }

    fn expr(&mut self, expr: &Expr, counts: u8) -> Flow {
        match &expr.kind {
            ExprKind::Int(_) | ExprKind::Decimal(_) | ExprKind::Str(_) | ExprKind::Bool(_)
            | ExprKind::None | ExprKind::Name(_) => Flow::normal(counts),
            ExprKind::Tuple(items) | ExprKind::Array(items) => self.seq(counts, items),
            ExprKind::Record { fields, .. } => self.seq(counts, fields.iter().map(|(_, expr)| expr)),
            ExprKind::Update { base, fields } => self.expr(base, counts).then(|counts| {
                self.seq(counts, fields.iter().map(|(_, expr)| expr))
            }),
            ExprKind::Field { base, .. } => self.expr(base, counts),
            ExprKind::Index { base, index } => self.expr(base, counts).then(|counts| self.expr(index, counts)),
            ExprKind::Call { callee, args, .. } => {
                let flow = self.expr(callee, counts).then(|counts| self.seq(counts, args.iter().map(|arg| &arg.value)));
                if (self.is_next)(callee) {
                    flow.then(|counts| {
                        self.invalid |= counts & ONE != 0;
                        Flow::normal((counts & ZERO) << 1)
                    })
                } else {
                    flow
                }
            }
            ExprKind::Try(inner) if (self.propagates)(expr) => {
                let mut flow = self.expr(inner, counts);
                flow.returned |= flow.normal;
                flow
            }
            ExprKind::Unary { operand: inner, .. } | ExprKind::Try(inner) | ExprKind::Force(inner)
            | ExprKind::Labeled { inner, .. } => self.expr(inner, counts),
            ExprKind::Binary { left, op, right } => self.expr(left, counts).then(|counts| {
                match (op, &left.kind) {
                    (BinOp::And, ExprKind::Bool(false)) | (BinOp::Or, ExprKind::Bool(true)) => Flow::normal(counts),
                    (BinOp::And, ExprKind::Bool(true)) | (BinOp::Or, ExprKind::Bool(false))
                    | (BinOp::Else, ExprKind::None) => self.expr(right, counts),
                    (BinOp::And | BinOp::Or | BinOp::Else, _) => self.expr(right, counts).join(Flow::normal(counts)),
                    _ => self.expr(right, counts),
                }
            }),
            ExprKind::If { conds, then, otherwise } => {
                let (taken, failed) = self.conds(conds, counts);
                taken.then(|counts| self.block(then, counts)).join(Flow::normal(failed).then(|counts| {
                    otherwise.as_ref().map_or(Flow::normal(counts), |expr| self.expr(expr, counts))
                }))
            }
            ExprKind::Match { scrutinee, arms } => self.expr(scrutinee, counts).then(|counts| {
                arms.iter().fold(Flow::default(), |flow, arm| flow.join(self.expr(&arm.body, counts)))
            }),
            ExprKind::Block(block) => self.block(block, counts),
            ExprKind::Lambda { body, .. } => {
                crate::walk::block(body, &mut |_| {}, &mut |expr| {
                    self.invalid |= (self.is_next)(expr);
                });
                Flow::normal(counts)
            }
            ExprKind::Define(define) => self.seq(counts, [&define.target, &define.value]),
        }
    }
}
