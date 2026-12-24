//! 编译着色器。naga 默认往每个循环里塞一次 volatile 读，防止编译器拿“循环必会结束”做文章；
//! 代价是苹果 GPU 不敢优化这段代码，多重采样时还会改成逐采样点执行，慢上好几倍。
//! 所以先在中间表示上确认每个循环都是计数循环、必定结束，确认得了才去掉这层保护。
//! 着色器可能来自模组，写不出证明的循环一律照旧保护；数组越界检查始终保留。
use wgpu::naga;
use wgpu::naga::{BinaryOperator, Block, Expression, Function, Handle, Literal, LocalVariable, Module, Statement};
use wgpu::*;

pub(super) fn compile(device: &Device, label: &str, wgsl: &str) -> ShaderModule {
    let desc = ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(wgsl.into()) };
    if !naga::front::wgsl::parse_str(wgsl).is_ok_and(|module| terminates(&module)) {
        return device.create_shader_module(desc);
    }
    let checks = ShaderRuntimeChecks { force_loop_bounding: false, ..ShaderRuntimeChecks::checked() };
    // 安全性：去掉的只有循环保护，而每个循环刚刚都验证过必定结束。
    unsafe { device.create_shader_module_trusted(desc, checks) }
}

fn terminates(module: &Module) -> bool {
    let entries = module.entry_points.iter().map(|e| &e.function);
    module.functions.iter().map(|(_, f)| f).chain(entries).all(|f| Walk { module, f }.block(&f.body))
}

struct Walk<'a> {
    module: &'a Module,
    f: &'a Function,
}

impl Walk<'_> {
    fn block(&self, block: &Block) -> bool {
        block.iter().all(|s| match s {
            Statement::Block(b) => self.block(b),
            Statement::If { accept, reject, .. } => self.block(accept) && self.block(reject),
            Statement::Switch { cases, .. } => cases.iter().all(|c| self.block(&c.body)),
            Statement::Loop { body, continuing, .. } => {
                self.counted(body, continuing).is_some() && self.block(body) && self.block(continuing)
            }
            _ => true,
        })
    }

    /// `for (…; i < 常量; i += 常量)` 且循环体不改 i。
    fn counted(&self, body: &Block, continuing: &Block) -> Option<()> {
        let exprs = &self.f.expressions;
        // 条件必须每一轮重新求值。
        let mut fresh = vec![];
        let test = body.iter().find_map(|s| match s {
            Statement::Emit(range) => {
                fresh.extend(range.clone());
                None
            }
            other => Some(other),
        })?;
        let Statement::If { condition, accept, reject } = test else { return None };
        if !accept.is_empty() || !matches!(reject.first(), Some(Statement::Break)) || !fresh.contains(condition) {
            return None;
        }
        let Expression::Binary { op, left, right } = exprs[*condition] else { return None };
        let index = self.load(left, &fresh)?;
        let bound = self.literal(right)?;

        let mut fresh = vec![];
        let mut next = None;
        for s in continuing.iter() {
            match s {
                Statement::Emit(range) => fresh.extend(range.clone()),
                Statement::Store { pointer, value } if next.is_none() && self.local(*pointer) == Some(index) => {
                    next = Some(*value)
                }
                _ => return None,
            }
        }
        let next = next.filter(|v| fresh.contains(v))?;
        let Expression::Binary { op: step_op, left, right } = exprs[next] else { return None };
        if self.load(left, &fresh)? != index || self.writes(body, index) {
            return None;
        }
        let step = self.literal(right)?;
        let (low, high) = match self.kind(right)? {
            Literal::U32(_) => (0, u32::MAX as i64),
            _ => (i32::MIN as i64, i32::MAX as i64),
        };
        // 跨过边界之前不会绕回去。
        let sure = match (op, step_op) {
            (BinaryOperator::Less | BinaryOperator::LessEqual, BinaryOperator::Add) => bound <= high - step,
            (BinaryOperator::Greater | BinaryOperator::GreaterEqual, BinaryOperator::Subtract) => bound >= low + step,
            _ => false,
        };
        (sure && step > 0).then_some(())
    }

    fn local(&self, e: Handle<Expression>) -> Option<Handle<LocalVariable>> {
        match self.f.expressions[e] {
            Expression::LocalVariable(v) => Some(v),
            _ => None,
        }
    }

    fn load(&self, e: Handle<Expression>, fresh: &[Handle<Expression>]) -> Option<Handle<LocalVariable>> {
        match self.f.expressions[e] {
            Expression::Load { pointer } if fresh.contains(&e) => self.local(pointer),
            _ => None,
        }
    }

    fn kind(&self, e: Handle<Expression>) -> Option<Literal> {
        match self.f.expressions[e] {
            Expression::Literal(v) => Some(v),
            Expression::Constant(c) => match self.module.global_expressions[self.module.constants[c].init] {
                Expression::Literal(v) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }

    fn literal(&self, e: Handle<Expression>) -> Option<i64> {
        match self.kind(e)? {
            Literal::I32(v) => Some(v as i64),
            Literal::U32(v) => Some(v as i64),
            _ => None,
        }
    }

    /// 循环体里有没有可能改到这个变量：直接写，或者把指针交出去。
    fn writes(&self, block: &Block, v: Handle<LocalVariable>) -> bool {
        let is = |e: &Handle<Expression>| self.local(*e) == Some(v);
        block.iter().any(|s| match s {
            Statement::Store { pointer, .. } => is(pointer),
            Statement::Call { arguments, .. } => arguments.iter().any(is),
            Statement::Block(b) => self.writes(b, v),
            Statement::If { accept, reject, .. } => self.writes(accept, v) || self.writes(reject, v),
            Statement::Switch { cases, .. } => cases.iter().any(|c| self.writes(&c.body, v)),
            Statement::Loop { body, continuing, .. } => self.writes(body, v) || self.writes(continuing, v),
            _ => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sure(body: &str) -> bool {
        let text = format!("const N = 4; fn bump(p: ptr<function, i32>) {{ *p = 0; }} fn f(n: i32) -> i32 {{ var s = 0; {body} return s; }}");
        terminates(&naga::front::wgsl::parse_str(&text).expect(body))
    }

    #[test]
    fn only_plain_counting_loops_are_trusted() {
        for good in [
            "",
            "for (var i = 0; i < 12; i++) { s += i; }",
            "for (var i = 0u; i <= 12u; i += 2u) { if i == 3u { continue; } s += 1; }",
            "for (var i = 9; i > 0; i--) { for (var j = 0; j < N; j++) { s += j; } }",
        ] {
            assert!(sure(good), "{good}");
        }
        for bad in [
            "loop { s += 1; if s > 9 { break; } }",
            "while s < 9 { s += 1; }",
            "for (var i = 0; i < n; i++) { s += i; }",
            "for (var i = 0; i < 9; i--) { s += i; }",
            "for (var i = 0; i < 9; i += 0) { s += i; }",
            "for (var i = 0; i < 9; i++) { i = 0; }",
            "for (var i = 0; i < 9; i++) { let p = &i; *p = 0; }",
            "for (var i = 0; i < 9; i++) { bump(&i); }",
            "for (var i = 0; i < 2147483647; i += 2) { s += i; }",
            "for (var i = 4u; i >= 0u; i--) { s += 1; }",
            "for (var i = 0; s < 9; i++) { s = 0; }",
            "var i = 0; let go = i < 9; for (; go; i++) { s += i; }",
            "for (var i = 0; i < 9; i++) { loop { s += 1; } }",
        ] {
            assert!(!sure(bad), "{bad}");
        }
    }
}
