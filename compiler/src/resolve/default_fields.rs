//! 字段默认值的求值常量平时在发射时生成。有子句选择字段时，提前把同一个
//! 常量引入声明图，让普通的选择器、类型与效果检查和数据阶段织入也处理它。
use super::*;
use std::collections::BTreeMap;

pub(super) fn restore_scope(owner: &mut crate::core::Id) {
    if let Some((parent, _)) = owner
        .name
        .strip_prefix("$default.")
        .and_then(|s| s.rsplit_once('.'))
    {
        owner.name = if parent.parse::<usize>().is_ok() {
            format!("$extend.{parent}")
        } else {
            parent.to_owned()
        };
    }
}

pub(crate) fn expand(program: &mut Program) -> Result<(), Vec<String>> {
    let mut targets = Vec::new();
    let mut defaults = BTreeMap::new();
    for (file, (_, source)) in program.files.iter().enumerate() {
        for (index, decl) in source.decls.iter().enumerate() {
            match &decl.kind {
                DeclKind::Patch(patch) if patch.target.len() > 1 => {
                    targets.push((file, index, &patch.target));
                }
                DeclKind::Record { fields, .. } | DeclKind::Extend { fields, .. } => {
                    for (i, field) in fields.iter().enumerate() {
                        if field.default.is_some() {
                            defaults
                                .entry(&field.name)
                                .or_insert_with(Vec::new)
                                .push((file, index, i));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    targets.retain(|(_, _, path)| defaults.contains_key(path.last().unwrap()));
    if targets.is_empty() {
        return Ok(());
    }
    let mut r = declarations(program);
    if !r.out.diagnostics.is_empty() {
        return Ok(());
    }
    r.imports = (0..program.files.len())
        .map(|file| r.imports_of(file))
        .collect();
    r.members();
    let mut selected = BTreeMap::new();
    for (file, index, path) in targets {
        let ctx = Ctx::new(file);
        if r.lookup_path(&ctx, path).is_some() {
            continue;
        }
        let (member, prefix) = path.split_last().unwrap();
        let visible = match prefix {
            [.., marker] if marker == "#method" => continue,
            [pkg @ .., ty, marker] if marker == "#member" => {
                r.modules.get(&pkg.join(".")).and_then(|names| names.get(ty)).copied().map(Target::Sym)
            }
            _ => r.lookup_path(&ctx, &prefix.to_vec()),
        };
        for &(at, decl, field) in &defaults[member] {
            let key = (at, decl);
            let Some(id) = r
                .out
                .decl_syms
                .get(&key)
                .or_else(|| r.out.extends.get(&key))
            else {
                continue;
            };
            let owner = &r.out.symbols[id.0];
            let matches = match &visible {
                Some(Target::Sym(t)) => t == id,
                None if owner.private => {
                    prefix.join(".") == format!("{}.{}", owner.module, owner.name)
                }
                _ => false,
            };
            if !matches {
                continue;
            }
            selected
                .entry((at, decl, field))
                .or_insert_with(Vec::new)
                .push((file, index));
        }
    }
    for ((file, index, at), patches) in selected {
        let (path, source) = &mut program.files[file];
        let (fields, parent) = match &mut source.decls[index].kind {
            DeclKind::Record { name, fields, .. } => (fields, name.clone()),
            DeclKind::Extend { fields, .. } => (fields, index.to_string()),
            _ => unreachable!(),
        };
        let field = &mut fields[at];
        let name = format!("$default.{parent}.{}", field.name);
        let ty = field.ty.clone();
        let expr = field.default.as_mut().unwrap();
        let pos = expr.pos;
        source.nodes = source
            .nodes
            .checked_add(1)
            .ok_or_else(|| vec![format!("{path}: 节点号耗尽")])?;
        let value = std::mem::replace(
            expr,
            Expr {
                id: NodeId(source.nodes),
                pos,
                kind: ExprKind::Name(name.clone()),
            },
        );
        let mut target = source.module.clone();
        target.push(name.clone());
        source.decls.push(Decl {
            pos,
            was: None,
            private: true,
            external: false,
            kind: DeclKind::Const { name, ty, value },
        });
        for (file, index) in patches {
            let DeclKind::Patch(patch) = &mut program.files[file].1.decls[index].kind else {
                unreachable!()
            };
            patch.target.clone_from(&target);
        }
    }
    Ok(())
}
