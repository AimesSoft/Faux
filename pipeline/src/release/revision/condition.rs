//! 同一补丁的通知共用一个 when，条件表达式始终在声明的词法环境中检查。
use super::*;

pub(super) fn owner(id: &Id) -> Id {
    Id::named(id.pkg.clone(), clause(&id.name).0.to_owned())
}

pub(super) fn body(file: &File, id: &Id) -> Check<syntax::EditableBody> {
    let expr =
        syntax::condition(file, id).ok_or_else(|| format!("{} 没有可修订的条件", key(id)))?;
    let block = syntax::expression_block(expr)?;
    Ok(syntax::extract(file, &block))
}

pub(super) fn replace(file: &mut File, id: &Id, edit: &BodyEdit) -> Check<()> {
    let original = body(file, id)?;
    let next = members::replacement(file, edit, &original.block)?;
    let owner = owner(id);
    let patch = file
        .decls
        .iter_mut()
        .find_map(|d| match &mut d.kind {
            DeclKind::Patch(patch) if patch.name == owner.name => Some(patch),
            _ => None,
        })
        .ok_or_else(|| format!("补丁丢失：{}", key(id)))?;
    patch.when = Some(next);
    Ok(())
}

impl Release {
    /// 以图上的条件子树区分声明共用的 when 和各通知自己的体。
    pub(in crate::release) fn in_condition(&self, anchor: &Anchor) -> bool {
        if !self.conditions.contains_key(&anchor.decl) {
            return false;
        }
        self.patches()
            .find(|p| p.id == anchor.decl)
            .is_some_and(|patch| {
                crate::link::guard_nodes(patch)
                    .is_ok_and(|sites| sites.contains(anchor.key.as_str()))
            })
    }

    pub(in crate::release) fn inspect_condition(&self, file: &File, id: &Id) -> Check<Value> {
        let Some(binding) = self.conditions.get(id) else {
            return Ok(Value::Null);
        };
        let initial = self
            .archive
            .introductions
            .get(&id.pkg)
            .map_or(file, |intro| &intro.file);
        let mut condition = json!(binding);
        let owner = owner(id);
        condition["owner"] = json!(key(&owner));
        if let Some(patch) = self.patches().find(|p| p.id == owner) {
            condition["sites"] = json!(crate::link::guard_nodes(patch)?);
        }
        condition["editableBody"] = json!(body(file, id)?);
        condition["introducedBody"] = json!(body(initial, id)?);
        Ok(condition)
    }
}
