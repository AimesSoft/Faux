//! 编制变更时解析新增包所需的内嵌库。采用同一变更时只读已经固定的模块，
//! 不再根据接收方工具链补入另一版库。显式提供的包和版本内已有的包优先。
use super::*;
use faux::library::{MODULES, standard_module};

fn uses(imports: &[ast::Use], provided: &BTreeSet<String>, pending: &mut Vec<String>) {
    pending.extend(imports.iter().filter_map(|import| {
        standard_module(import, |path| provided.contains(&path.join("."))).map(str::to_owned)
    }));
}

impl Release {
    pub(super) fn pinned_edits(&self, edits: &Value) -> Check<Value> {
        document::check_value(edits, 0)?;
        let mut provided: BTreeSet<_> = self.modules().iter().map(|m| m.pkg.clone()).collect();
        let mut imports = vec![];
        let mut body = vec![];
        for raw in edits.as_array().ok_or("变更需要操作数组")? {
            let item: Edit =
                serde_json::from_value(raw.clone()).map_err(|e| format!("变更格式错误：{e}"))?;
            match item {
                Edit::Revise(edit) => body.push(edit.pinned(raw.clone())?),
                Edit::Add { add, path } => {
                    let path =
                        path.unwrap_or_else(|| format!("change/{}.fx", digest(add.as_bytes())));
                    for (path, file) in parsed(&[SourceFile {
                        text: add,
                        path,
                        is_mod: true,
                    }])? {
                        provided.insert(file.module.join("."));
                        imports.extend_from_slice(&file.uses);
                        body.push(json!({"module":file,"path":path}));
                    }
                }
                Edit::Module { module, .. } => {
                    provided.insert(module.module.join("."));
                    imports.extend(module.uses);
                    body.push(raw.clone());
                }
                Edit::Patch { patch, .. } => {
                    provided.insert(qualified(&patch)?.pkg);
                    body.push(raw.clone());
                }
                _ => body.push(raw.clone()),
            }
        }
        let mut pending = vec![];
        uses(&imports, &provided, &mut pending);
        let mut dependencies = BTreeMap::new();
        while let Some(name) = pending.pop() {
            let Some(&(_, source)) = MODULES.iter().find(|(library, _)| *library == name) else {
                continue;
            };
            if !provided.insert(format!("std.{name}")) {
                continue;
            }
            let path = format!("std/{name}.fx");
            let files = parsed(&[SourceFile {
                text: source.into(),
                path,
                is_mod: true,
            }])?;
            for (path, file) in files {
                uses(&file.uses, &provided, &mut pending);
                if name != "core" {
                    pending.push("core".into());
                }
                dependencies.insert(name.clone(), json!({"module":file,"path":path}));
            }
        }
        let mut pinned = MODULES
            .iter()
            .filter_map(|(name, _)| dependencies.remove(*name))
            .collect::<Vec<_>>();
        pinned.extend(body);
        Ok(Value::Array(pinned))
    }
}
