//! 声明形式在展开前有任意多个实参。按同一文件中的登记目标对应取值
//! 函数，再沿原书写顺序定位表达式。缺席的可选编号也占用原来的位置。
use super::*;
use ast::{Application, Expr};

fn arguments(app: &Application) -> impl Iterator<Item = (&str, bool, &Expr)> {
    app.clauses.iter().flat_map(|(clause, args)| {
        args.iter()
            .map(move |(optional, expr)| (clause.as_str(), *optional, expr))
    })
}

impl Release {
    fn registration_form(&self, owner: &Id) -> Option<(usize, &faux::emit::FormRegistration)> {
        let target = self.entry_values.get(owner)?;
        self.forms
            .applications
            .iter()
            .filter(|form| self.modules()[form.file].pkg == owner.pkg)
            .enumerate()
            .find(|(_, form)| &form.target == target)
    }

    pub(in crate::release) fn form_index(&self, owner: &Id) -> Option<usize> {
        self.registration_form(owner).map(|(index, _)| index)
    }

    pub(in crate::release) fn form_lambda<'a>(
        &self,
        file: &'a File,
        id: &Id,
    ) -> Option<(usize, &'a Block)> {
        id.derivation()?;
        let index = self.form_index(&syntax::root(file, id))?;
        let (_, app) = file.applications.get(index)?;
        arguments(app)
            .enumerate()
            .find_map(|(i, (_, _, expr))| Some((i, syntax::expression_lambda(expr, id)?)))
    }

    pub(super) fn form_body(
        &self,
        file: &File,
        owner: &Id,
        index: usize,
    ) -> Check<syntax::EditableBody> {
        let missing = || format!("{} 没有第 {} 号登记实参", key(owner), index);
        let app = self
            .form_index(owner)
            .and_then(|i| file.applications.get(i))
            .ok_or_else(missing)?;
        let (_, _, expr) = arguments(&app.1).nth(index).ok_or_else(missing)?;
        Ok(syntax::extract(file, &syntax::expression_block(file, expr)?))
    }

    // 原实参既可能写成一条列表，也可能重复同一子句。按实际构造的
    // 记录和数组边回查，不能按字段序号猜源码顺序。
    fn form_locations(&self, owner: &Id) -> BTreeMap<String, usize> {
        let mut sites = BTreeMap::new();
        let Some((at, form)) = self.registration_form(owner) else {
            return sites;
        };
        let app = &self.syntax()[form.file].1.applications[at].1;
        let nodes = self
            .nodes(owner)
            .into_iter()
            .map(|node| (&node.key, node))
            .collect::<BTreeMap<_, _>>();
        let Some(record) = nodes.get(&format!("e{}", form.record.0)) else {
            return sites;
        };
        let Op::Construct { names, .. } = &record.op else {
            return sites;
        };
        for (index, (_, _, expr)) in arguments(app).enumerate() {
            let Some((field, offset)) = form.arguments.get(&expr.id) else {
                continue;
            };
            let Some(edge) = names
                .iter()
                .position(|n| n == field)
                .and_then(|i| record.edges.get(i))
            else {
                continue;
            };
            let root = if let Some(offset) = offset {
                let Some(item) = nodes.get(&edge.child).and_then(|n| n.edges.get(*offset)) else {
                    continue;
                };
                &item.child
            } else {
                &edge.child
            };
            let mut pending = vec![root];
            while let Some(site) = pending.pop() {
                if sites.insert(site.clone(), index).is_none()
                    && let Some(node) = nodes.get(site)
                {
                    pending.extend(node.edges.iter().map(|edge| &edge.child));
                }
            }
        }
        sites
    }

    pub(super) fn form_argument(&self, anchor: &Anchor) -> Option<usize> {
        self.form_locations(&anchor.decl).get(&anchor.key).copied()
    }

    pub(in crate::release) fn form_arguments(
        &self,
        file: &File,
        id: &Id,
        sites: &mut [Value],
    ) -> Check<Vec<Value>> {
        let Some(i) = self.form_index(id) else {
            return Ok(vec![]);
        };
        let initial = self
            .archive
            .introductions
            .get(&id.pkg)
            .map_or(file, |intro| &intro.file);
        let positions = self.form_locations(id);
        for site in sites {
            if let Some(index) = site["key"].as_str().and_then(|key| positions.get(key)) {
                site["formArgument"] = json!(index);
            }
        }
        // 签名检查保证原登记与当前登记的子句、顺序和实参数量一致。
        arguments(&file.applications[i].1)
            .zip(arguments(&initial.applications[i].1))
            .enumerate()
            .map(|(index, ((clause, optional, expr), (_, _, original)))| {
                let current = syntax::expression_block(file, expr)?;
                let first = syntax::expression_block(initial, original)?;
                Ok(json!({
                    "index":index,"clause":clause,"optional":optional,"argument":expr.id.0,
                    "editableBody":syntax::extract(file, &current),
                    "introducedBody":syntax::extract(initial, &first)
                }))
            })
            .collect()
    }

    pub(super) fn replace_form_argument(
        &self,
        file: &mut File,
        owner: &Id,
        index: usize,
        edit: &BodyEdit,
    ) -> Check<()> {
        let previous = self.form_body(file, owner, index)?;
        let next = members::replacement(file, edit, &previous.block)?;
        let slot = self
            .form_index(owner)
            .and_then(|i| file.applications.get_mut(i))
            .and_then(|(_, app)| app.clauses.iter_mut().flat_map(|(_, args)| args).nth(index))
            .ok_or_else(|| format!("登记实参不存在：{} {index}", key(owner)))?;
        slot.1 = next;
        Ok(())
    }
}
