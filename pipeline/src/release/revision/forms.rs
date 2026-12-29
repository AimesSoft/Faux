//! 声明形式在展开前有任意多个实参。按同一文件中的登记目标对应取值
//! 函数，再沿原书写顺序定位表达式。缺席的可选编号也占用原来的位置。
use super::*;
use ast::{Application, Expr};

fn arguments(app: &Application) -> impl Iterator<Item = (&str, bool, &Expr)> {
    app.clauses.iter().flat_map(|(clause, args)| {
        args.iter().map(move |(optional, expr)| (clause.as_str(), *optional, expr))
    })
}

impl Release {
    pub(in crate::release) fn form_index(&self, owner: &Id) -> Option<usize> {
        let target = self.entry_values.get(owner)?;
        self.forms.applications.iter()
            .filter(|form| self.modules()[form.file].pkg == owner.pkg)
            .position(|form| &form.target == target)
    }

    pub(in crate::release) fn form_lambda<'a>(
        &self,
        file: &'a File,
        id: &Id,
    ) -> Option<(usize, &'a Block)> {
        id.derivation()?;
        let index = self.form_index(&syntax::root(file, id))?;
        let (_, app) = file.applications.get(index)?;
        arguments(app).enumerate().find_map(|(i, (_, _, expr))| {
            Some((i, syntax::expression_lambda(expr, id)?))
        })
    }

    pub(super) fn form_body(&self, file: &File, owner: &Id, index: usize) -> Check<syntax::EditableBody> {
        let missing = || format!("{} 没有第 {} 号登记实参", key(owner), index);
        let app = self.form_index(owner)
            .and_then(|i| file.applications.get(i)).ok_or_else(missing)?;
        let (_, _, expr) = arguments(&app.1).nth(index).ok_or_else(missing)?;
        Ok(syntax::extract(file, &syntax::expression_block(expr)?))
    }
}
