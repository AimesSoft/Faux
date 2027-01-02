//! 省略参数时在调用处执行默认表达式，但编辑、词法检查和来源仍指向声明。
//! 形参顺序、类型与能否省略都属于签名，不随默认表达式变化。
use super::*;

fn default<'a>(file: &'a File, id: &Id, parameter: &str) -> Option<&'a ast::Expr> {
    let routine = syntax::routine(file, id)?;
    let mut params = routine.params.iter();
    params
        .find(|p| p.binder.name == parameter)?
        .default
        .as_ref()
}

pub(super) fn body(file: &File, id: &Id, parameter: &str) -> Check<syntax::EditableBody> {
    let default = default(file, id, parameter)
        .ok_or_else(|| format!("{} 没有形参 {parameter} 的默认值", key(id)))?;
    let block = syntax::expression_block(file, default)?;
    Ok(syntax::extract(file, &block))
}

pub(super) fn replace(file: &mut File, id: &Id, parameter: &str, edit: &BodyEdit) -> Check<()> {
    let previous = body(file, id, parameter)?;
    let new = members::replacement(file, edit, &previous.block)?;
    let slot = file
        .decls
        .iter_mut()
        .filter_map(|decl| match &mut decl.kind {
            DeclKind::Routine(routine) => Some(routine),
            _ => None,
        })
        .chain(
            file.applications
                .iter_mut()
                .filter(|(_, app)| app.routine.body.is_some())
                .map(|(_, app)| &mut app.routine),
        )
        .find(|r| r.name.join(".") == id.name)
        .and_then(|r| r.params.iter_mut().find(|p| p.binder.name == parameter))
        .ok_or_else(|| format!("形参丢失：{} {parameter}", key(id)))?;
    slot.default = Some(new);
    Ok(())
}

impl Release {
    pub(super) fn declaration(&self, id: &Id) -> Option<&faux::core::Decl> {
        self.modules()
            .iter()
            .find(|m| m.pkg == id.pkg)?
            .decls
            .iter()
            .find(|d| &d.id == id)
    }

    pub(in crate::release) fn default_arguments(
        &self,
        file: &File,
        id: &Id,
        uses: &mut BTreeMap<String, Vec<Value>>,
        sites: &mut [Value],
    ) -> Check<Value> {
        let mut args = BTreeMap::new();
        if let Some(decl) = self.declaration(id) {
            let arguments = locations(decl);
            for site in sites {
                if let Some(param) = site["key"].as_str().and_then(|k| arguments.get(k)) {
                    site["defaultParameter"] = json!(param);
                }
            }
            let initial = self.introduced_file(file, id);
            for slot in &decl.api.params {
                if let Some(root) = &slot.default_root {
                    // 改签名时新增的形参和默认值，引入时还没有。
                    let introduced = default(&initial, id, &slot.key)
                        .map(|_| body(&initial, id, &slot.key))
                        .transpose()?;
                    args.insert(
                        &slot.key,
                        json!({"root":root,"uses":uses.remove(&slot.key).unwrap_or_default(),"editableBody":body(file,id,&slot.key)?,
                        "introducedBody":introduced}),
                    );
                }
            }
        }
        Ok(json!(args))
    }

    // 用类型化图确认选择器原先位于哪个默认值里。原来的标签被移到
    // 另一形参或主函数体时即使调用的是同一个函数，也必须明确对应。
    pub(super) fn parameter(&self, anchor: &Anchor) -> Option<&str> {
        let decl = self.declaration(&anchor.decl)?;
        locations(decl).get(anchor.key.as_str()).copied()
    }
}

pub(super) fn locations(decl: &faux::core::Decl) -> BTreeMap<&str, &str> {
    let mut locations = BTreeMap::new();
    if decl.default_nodes.is_empty() {
        return locations;
    }
    let nodes = decl
        .default_nodes
        .iter()
        .map(|n| (n.key.as_str(), n))
        .collect::<BTreeMap<_, _>>();
    for slot in &decl.api.params {
        let Some(root) = &slot.default_root else {
            continue;
        };
        let mut stack = vec![root.as_str()];
        while let Some(name) = stack.pop() {
            if locations.insert(name, slot.key.as_str()).is_none()
                && let Some(node) = nodes.get(name)
            {
                stack.extend(node.edges.iter().map(|edge| edge.child.as_str()));
            }
        }
    }
    locations
}
