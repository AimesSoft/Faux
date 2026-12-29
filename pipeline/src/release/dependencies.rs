//! 编制初版或变更时解析新增包所需的内嵌库。采用同一变更时只读已经固定的模块，
//! 不再根据接收方工具链补入另一版库。显式提供的包和版本内已有的包优先。
use super::*;
use faux::library::{MODULES, needs_index_prelude, standard_module};

fn uses(imports: &[ast::Use], provided: &BTreeSet<String>, pending: &mut Vec<String>) {
    pending.extend(imports.iter().filter_map(|import| {
        standard_module(import, |path| provided.contains(&path.join("."))).map(str::to_owned)
    }));
}

pub(super) fn initial(files: Vec<Syntax>, hosts: usize) -> Check<(Vec<Syntax>, usize)> {
    let provided = files
        .iter()
        .map(|(_, file)| file.module.join("."))
        .collect();
    let mut pending = Vec::new();
    for (_, file) in &files {
        uses(&file.uses, &provided, &mut pending);
        if needs_index_prelude(file) {
            pending.push("core".into());
        }
    }
    if pending.is_empty() {
        return Ok((files, hosts));
    }
    let mut pinned = resolve(provided, pending)?;
    let hosts = hosts + pinned.len();
    pinned.extend(files);
    Ok((pinned, hosts))
}

fn resolve(mut provided: BTreeSet<String>, mut pending: Vec<String>) -> Check<Vec<Syntax>> {
    let mut dependencies = BTreeMap::new();
    while let Some(name) = pending.pop() {
        let Some(&(_, source)) = MODULES.iter().find(|(library, _)| *library == name) else {
            continue;
        };
        if !provided.insert(format!("std.{name}")) {
            continue;
        }
        let files = parsed(&[SourceFile {
            text: source.into(),
            path: format!("std/{name}.fx"),
            is_mod: false,
        }])?;
        for (path, file) in files {
            uses(&file.uses, &provided, &mut pending);
            if name != "core" {
                pending.push("core".into());
            }
            dependencies.insert(name.clone(), (path, file));
        }
    }
    Ok(MODULES
        .iter()
        .filter_map(|(name, _)| dependencies.remove(*name))
        .collect())
}

impl Release {
    pub(super) fn pinned_edits(&self, edits: &Value) -> Check<Value> {
        document::check_value(edits, 0)?;
        let mut provided: BTreeSet<_> = self.modules().iter().map(|m| m.pkg.clone()).collect();
        let mut imports = vec![];
        let mut body = vec![];
        let mut pending = vec![];
        let mut register = |file: &ast::File| {
            if needs_index_prelude(file) {
                pending.push("core".into());
            }
            imports.extend_from_slice(&file.uses);
        };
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
                        register(&file);
                        body.push(json!({"module":file,"path":path}));
                    }
                }
                Edit::Module { module, .. } => {
                    provided.insert(module.module.join("."));
                    register(&module);
                    body.push(raw.clone());
                }
                Edit::Patch { patch, .. } => {
                    provided.insert(qualified(&patch)?.pkg);
                    body.push(raw.clone());
                }
                _ => body.push(raw.clone()),
            }
        }
        uses(&imports, &provided, &mut pending);
        let mut pinned = resolve(provided, pending)?
            .into_iter()
            .map(|(path, file)| json!({"module":file,"path":path,"dependency":true}))
            .collect::<Vec<_>>();
        pinned.extend(body);
        Ok(Value::Array(pinned))
    }
}
