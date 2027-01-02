//! 字段默认值和变体回退沿用同一个块编辑接口。保留原声明、负载绑定和类型，
//! 将新表达式送回声明所在包进行纯度、类型、出口和依赖检查。
use super::*;
use ast::{DeclKind, Expr, ExprKind, NodeId, StmtKind};
use fields::Field;

enum Slot {
    Field(usize, usize),
    Variant(usize, usize),
}

impl Field<'_> {
    fn slot(&self, file: &File) -> Option<Slot> {
        let mut extension = 0;
        for (index, decl) in file.decls.iter().enumerate() {
            let field = |items: &[ast::Field]| {
                items
                    .iter()
                    .position(|f| f.name == self.member.name)
                    .map(|i| Slot::Field(index, i))
            };
            let variant = |items: &[ast::Variant]| {
                items
                    .iter()
                    .position(|v| v.name == self.member.name)
                    .map(|i| Slot::Variant(index, i))
            };
            match &decl.kind {
                DeclKind::Extend {
                    fields, variants, ..
                } if self.extension => {
                    if extension == self.ordinal.0 {
                        return field(fields).or_else(|| variant(variants));
                    }
                    extension += 1;
                }
                DeclKind::Record { name, fields, .. }
                    if !self.extension && *name == self.owner.name =>
                {
                    return field(fields);
                }
                DeclKind::Enum { name, variants, .. }
                    if !self.extension && *name == self.owner.name =>
                {
                    return variant(variants);
                }
                _ => {}
            }
        }
        None
    }

    /// 字段所在声明的下标和它在声明中的位置。
    pub(super) fn position(&self, file: &File) -> Option<(usize, usize)> {
        match self.slot(file)? {
            Slot::Field(decl, at) => Some((decl, at)),
            Slot::Variant(..) => None,
        }
    }

    /// 写下这个成员的原文，不含同一声明中相邻的成员。
    pub(super) fn written(&self, file: &File) -> Option<Value> {
        let (Slot::Field(index, at) | Slot::Variant(index, at)) = self.slot(file)?;
        match &file.decls[index].kind {
            DeclKind::Record { fields, .. } => Some(json!(fields[at])),
            DeclKind::Enum { variants, .. } => Some(json!(variants[at])),
            DeclKind::Extend { fields, variants, .. } => match self.slot(file)? {
                Slot::Field(..) => Some(json!(fields[at])),
                Slot::Variant(..) => Some(json!(variants[at])),
            },
            _ => None,
        }
    }

    pub(in crate::release) fn expression<'a>(&self, file: &'a File) -> Option<&'a Expr> {
        match self.slot(file)? {
            Slot::Field(index, at) => match &file.decls[index].kind {
                DeclKind::Extend { fields, .. } | DeclKind::Record { fields, .. } => {
                    fields[at].default.as_ref()
                }
                _ => None,
            },
            Slot::Variant(index, at) => match &file.decls[index].kind {
                DeclKind::Extend { variants, .. } | DeclKind::Enum { variants, .. } => {
                    variants[at].fallback.as_ref()
                }
                _ => None,
            },
        }
    }

    fn block(&self, file: &File) -> Check<Option<Block>> {
        let Some(expr) = self.expression(file) else {
            return Ok(None);
        };
        syntax::expression_block(file, expr).map(Some)
    }

    pub(in crate::release) fn editable_body(
        &self,
        file: &File,
    ) -> Check<Option<syntax::EditableBody>> {
        Ok(self.block(file)?.map(|body| syntax::extract(file, &body)))
    }

    pub(in crate::release) fn published_body(&self, file: &File) -> Check<Value> {
        if let Some(body) = self.editable_body(file)? {
            Ok(json!(body))
        } else if matches!(self.slot(file), Some(Slot::Field(..))) {
            Ok(json!({"required":true}))
        } else {
            Ok(Value::Null)
        }
    }

    pub(super) fn replace(&self, file: &mut File, edit: &BodyEdit) -> Check<()> {
        let missing = || format!("成员没有可修订的默认值或回退：{}", edit.revise);
        let previous = self.block(file)?;
        match self.slot(file).ok_or_else(missing)? {
            Slot::Field(index, at) => {
                let next = match &edit.body {
                    syntax::Input::Required { required: true } => {
                        let body = previous.ok_or_else(|| format!("重复修订：{}", edit.revise))?;
                        discard_args(&body, &mut file.state_args);
                        None
                    }
                    syntax::Input::Required { required: false } => {
                        return Err("required 必须为 true".into());
                    }
                    _ => Some(if let Some(body) = previous {
                        replacement(file, edit, &body)?
                    } else {
                        let block = edit.body.insert(file, &edit.revise)?;
                        expression(file, block)?
                    }),
                };
                match &mut file.decls[index].kind {
                    DeclKind::Extend { fields, .. } | DeclKind::Record { fields, .. } => {
                        fields[at].default = next
                    }
                    _ => return Err(missing()),
                }
            }
            Slot::Variant(index, at) => {
                let expr = replacement(file, edit, &previous.ok_or_else(missing)?)?;
                match &mut file.decls[index].kind {
                    DeclKind::Extend { variants, .. } | DeclKind::Enum { variants, .. } => {
                        variants[at].fallback = Some(expr)
                    }
                    _ => return Err(missing()),
                }
            }
        }
        Ok(())
    }
}

pub(super) fn replacement(file: &mut File, edit: &BodyEdit, previous: &Block) -> Check<Expr> {
    let body = edit.body.insert(file, &edit.revise)?;
    if same_body(previous, &body, &file.state_args)? {
        return Err(format!("重复修订：{}", edit.revise));
    }
    discard_args(previous, &mut file.state_args);
    expression(file, body)
}

pub(super) fn expression(file: &mut File, mut body: Block) -> Check<Expr> {
    let expr = if syntax::single_expression(&body) {
        let StmtKind::Expr(expr) = body.stmts.remove(0).kind else {
            unreachable!()
        };
        expr
    } else {
        file.nodes = file.nodes.checked_add(1).ok_or("节点号耗尽")?;
        Expr {
            id: NodeId(file.nodes),
            pos: body.pos,
            kind: ExprKind::Block(body),
        }
    };
    Ok(expr)
}

pub(super) fn erase(file: &mut File) {
    let mut clear = |e: &mut Expr| {
        faux::walk::expr(e, &mut |_| {}, &mut |expr| {
            file.state_args.remove(&expr.id);
        });
        *e = Expr {
            id: NodeId(0),
            pos: Pos { line: 0, col: 0 },
            kind: ExprKind::None,
        };
    };
    for (_, app) in &mut file.applications {
        app.clauses.iter_mut().flat_map(|(_, args)| args)
            .for_each(|(_, expr)| clear(expr));
        app.routine
            .params
            .iter_mut()
            .filter_map(|p| p.default.as_mut())
            .for_each(&mut clear);
    }
    for decl in &mut file.decls {
        match &mut decl.kind {
            DeclKind::Routine(routine) => routine
                .params
                .iter_mut()
                .filter_map(|p| p.default.as_mut())
                .for_each(&mut clear),
            DeclKind::Const { value, .. } => clear(value),
            DeclKind::Define(registration) => clear(&mut registration.value),
            DeclKind::State { value, .. } => {
                if let Some(mut expr) = value.take() {
                    clear(&mut expr);
                }
            }
            DeclKind::Patch(patch) => {
                if let Some(expr) = &mut patch.when {
                    clear(expr);
                }
                for advice in &mut patch.advice {
                    if let Advice::Adjust { amount, .. } = advice {
                        clear(amount)
                    }
                }
            }
            _ => {}
        }
        if let DeclKind::Record { fields, .. } | DeclKind::Extend { fields, .. } = &mut decl.kind {
            for field in fields {
                if let Some(mut expr) = field.default.take() {
                    clear(&mut expr);
                }
            }
        }
        if let DeclKind::Enum { variants, .. } | DeclKind::Extend { variants, .. } = &mut decl.kind
        {
            variants
                .iter_mut()
                .filter_map(|v| v.fallback.as_mut())
                .for_each(&mut clear);
        }
    }
}
