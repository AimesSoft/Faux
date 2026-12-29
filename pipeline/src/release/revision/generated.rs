//! 登记值的求值函数在源码解析之后生成。修改同一文件中无关函数的体也会改变
//! 生成节点号。这里只迁移仍由同一登记生成、结构和输入都未变的节点。
use super::*;
use ast::NodeId;

struct Expansion {
    shape: Value,
    generated: Vec<NodeId>,
}

fn expanded(files: &[Syntax]) -> Check<faux::resolve::Program> {
    faux::resolve_explicit_syntax(files.to_vec())
        .map(|(program, _)| program)
        .map_err(|errors| errors.join("\n"))
}

fn entry(program: &faux::resolve::Program, at: usize, owner: &Id, limit: u32) -> Check<Expansion> {
    let file = &program.files[at].1;
    let declaration = file
        .decls
        .iter()
        .find(|d| {
            let DeclKind::Routine(r) = &d.kind else {
                return false;
            };
            matches!(r.name.as_slice(), [name] if *name == owner.name)
                && matches!(r.result, Some(ast::Type::EntryOf { .. }))
        })
        .ok_or_else(|| format!("缺少登记生成的求值函数 {}", key(owner)))?;
    let mut shape = serde_json::to_value(declaration).map_err(|e| e.to_string())?;
    let mut generated = vec![];
    // 只抹掉本次展开产生的号。原始表达式的身份、内容和坐标都参与比较。
    syntax::nodes(&mut shape, &mut |node, _| {
        if node.0 <= limit {
            return Ok(node);
        }
        generated.push(node);
        Ok(NodeId(0))
    })?;
    Ok(Expansion { shape, generated })
}

fn rekey(key: &str, old: NodeId, new: NodeId) -> Option<String> {
    for (prefix, suffix) in [
        ("b", ""),
        ("s", "$stmt"),
        ("e", ""),
        ("e", "$expr"),
        ("e", "$read"),
    ] {
        if key == format!("{prefix}{}{suffix}", old.0) {
            return Some(format!("{prefix}{}{suffix}", new.0));
        }
    }
    None
}

impl Release {
    pub(in crate::release) fn relocate_generated(
        &self,
        files: &mut [Syntax],
        removed: &BTreeSet<String>,
        moved: &BTreeSet<Id>,
        supplied: &Targets,
    ) -> Check<Targets> {
        let mut verified = Targets::new();
        if self.position_sites.is_empty() {
            return Ok(verified);
        }
        let mut expansion = None;
        let mut replacements = BTreeMap::new();
        for (id, target) in self.selectors() {
            let group = condition::owner(id);
            let Some(&(host, node)) = self.position_sites.get(&group) else {
                continue;
            };
            let old_file = &self.syntax()[host].1;
            if node.0 <= old_file.nodes
                || !self.entry_values.contains_key(&target.decl)
                || removed.contains(&target.decl.pkg)
                || removed.contains(&id.pkg)
                || moved.contains(id)
                || supplied.contains_key(id)
            {
                continue;
            }
            let Some(index) = files
                .iter()
                .position(|(_, file)| file.module == old_file.module)
            else {
                continue;
            };
            let new_file = &files[index].1;
            if old_file.nodes == new_file.nodes {
                continue;
            }
            let conflict = || {
                format!(
                    "{} 的登记生成位置 {} @ {} 无唯一对应，请明确重绑",
                    key(id),
                    key(&target.decl),
                    target.key
                )
            };
            // 来源是保留的 define 目标，或原声明形式及其输入。撤销重交不走此处。
            if self.entry_index(new_file, &target.decl).is_none()
                && !self.form_index(&target.decl).is_some_and(|at| {
                    old_file
                        .applications
                        .get(at)
                        .zip(new_file.applications.get(at))
                        .is_some_and(|(a, b)| json!(a) == json!(b))
                })
            {
                return Err(conflict());
            }
            if expansion.is_none() {
                expansion = Some((expanded(self.syntax())?, expanded(files)?));
            }
            let (old, new) = expansion.as_ref().unwrap();
            let a = entry(old, host, &target.decl, old_file.nodes)?;
            let b = entry(new, index, &target.decl, new_file.nodes)?;
            if a.shape != b.shape {
                return Err(conflict());
            }
            let mut hits = a
                .generated
                .iter()
                .zip(&b.generated)
                .filter(|(n, _)| **n == node);
            let (_, &mapped) = hits.next().ok_or_else(conflict)?;
            if hits.next().is_some() {
                return Err(conflict());
            }
            verified.insert(
                id.clone(),
                rekey(&target.key, node, mapped).ok_or_else(conflict)?,
            );
            replacements.insert(group, mapped);
        }
        if replacements.is_empty() {
            return Ok(verified);
        }
        for (_, file) in files {
            for decl in &mut file.decls {
                if let DeclKind::Patch(patch) = &mut decl.kind
                    && let Site::Node { id, .. } = &mut patch.site
                    && let Some(&new) =
                        replacements.get(&Id::named(file.module.join("."), patch.name.clone()))
                {
                    *id = new;
                }
            }
        }
        Ok(verified)
    }
}
