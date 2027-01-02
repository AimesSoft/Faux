//! 仅靠源码与对应记录重建。这里不读取原发布物的当前 AST、类型图或机器码。
//! 结构化编辑产生的节点号、块内位置和首次引入路径参与旧版摘要，必须原样恢复。
use super::*;
use ast::{DeclKind, Site};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sources {
    format: String,
    language: String,
    project: Arc<Snapshot>,
    introductions: Introductions,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    nodes: u32,
    targets: BTreeMap<String, Site>,
    positions: Vec<(usize, Pos)>,
}

// 固定语法字段顺序，包含状态实参中的坐标。Position 是有语义的选择器，不在其中。
fn locations(value: &mut Value, visit: &mut impl FnMut(&mut Value) -> Check<()>) -> Check<()> {
    match value {
        Value::Array(items) => {
            for item in items {
                locations(item, visit)?;
            }
        }
        Value::Object(fields) => {
            for (key, child) in fields {
                if matches!(key.as_str(), "pos" | "name_pos" | "linear") && !child.is_null() {
                    visit(child)?;
                } else {
                    locations(child, visit)?;
                }
            }
        }
        _ => (),
    }
    Ok(())
}

impl Layout {
    fn project(&self, parsed: &ast::File, ids: &positions::Ids) -> Check<Value> {
        let mut file = parsed.clone();
        file.nodes = self.nodes;
        for decl in &mut file.decls {
            if let DeclKind::Patch(patch) = &mut decl.kind
                && matches!(patch.site, Site::Node { .. } | Site::Position(_))
            {
                patch.site = self
                    .targets
                    .get(&patch.name)
                    .ok_or("补丁的目标节点没有对应记录")?
                    .clone();
            }
        }
        let inverse = ids
            .iter()
            .map(|(&a, &b)| (b, a))
            .collect::<positions::Ids>();
        let mapped = |id| {
            inverse
                .get(&id)
                .copied()
                .ok_or_else(|| format!("节点 {} 没有对应记录", id.0))
        };
        file.state_args = file
            .state_args
            .into_iter()
            .map(|(k, v)| Ok((mapped(k)?, v)))
            .collect::<Check<_>>()?;
        let mut value = serde_json::to_value(file).map_err(|e| e.to_string())?;
        syntax::nodes(&mut value, &mut |id, _| mapped(id))?;
        Ok(value)
    }

    pub(super) fn record(
        syntax: &ast::File,
        parsed: &ast::File,
        ids: &positions::Ids,
    ) -> Check<Self> {
        let targets = syntax
            .decls
            .iter()
            .filter_map(|d| {
                if let DeclKind::Patch(p) = &d.kind
                    && matches!(p.site, Site::Node { .. } | Site::Position(_))
                {
                    Some((p.name.clone(), p.site.clone()))
                } else {
                    None
                }
            })
            .collect();
        let mut layout = Layout {
            nodes: syntax.nodes,
            targets,
            positions: vec![],
        };
        let mut logical = serde_json::to_value(syntax).map_err(|e| e.to_string())?;
        let mut from_source = layout.project(parsed, ids)?;
        let mut positions = vec![];
        locations(&mut logical, &mut |v| {
            positions.push(v.clone());
            Ok(())
        })?;
        let mut n = 0;
        locations(&mut from_source, &mut |v| {
            let pos = positions.get(n).ok_or("原文位置多于发布定义")?;
            if v != pos {
                layout.positions.push((
                    n,
                    serde_json::from_value(pos.clone()).map_err(|e| e.to_string())?,
                ));
                *v = pos.clone();
            }
            n += 1;
            Ok(())
        })?;
        if from_source != logical {
            return Err("源码还原的定义与候选不一致".into());
        }
        Ok(layout)
    }

    fn restore(&self, parsed: &ast::File, ids: &positions::Ids) -> Check<ast::File> {
        let mut value = self.project(parsed, ids)?;
        let mut changes = self.positions.iter().peekable();
        let mut n = 0;
        locations(&mut value, &mut |v| {
            if let Some((_, pos)) = changes.next_if(|(i, _)| *i == n) {
                *v = json!(pos);
            }
            n += 1;
            Ok(())
        })?;
        if changes.next().is_some() {
            return Err("位置对应记录超出源码范围".into());
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }
}

impl Release {
    pub fn encode_project(&self) -> Check<String> {
        let source = Sources {
            format: FORMAT.into(),
            language: LANGUAGE.into(),
            project: self
                .archive
                .project
                .clone()
                .ok_or("此版本没有附带源码工程")?,
            introductions: self.archive.introductions.clone(),
        };
        serde_json::to_string(&source).map_err(|e| e.to_string())
    }

    pub fn decode_project(text: &str) -> Check<Self> {
        let source: Sources = decode_document(text.as_bytes())?;
        if source.format != FORMAT || source.language != LANGUAGE {
            return Err("工程格式或语言版本不匹配".into());
        }
        let mut snapshot = source.project;
        if snapshot.revision != snapshot.identity()? {
            return Err("工程修订与源码记录不符".into());
        }
        let hosts = snapshot
            .documents()?
            .iter()
            .take_while(|f| !f.is_mod)
            .count();
        if hosts == 0 || snapshot.documents()?[hosts..].iter().any(|f| !f.is_mod) {
            return Err("需要先给出基础模块，再给出扩展".into());
        }
        let mut files = vec![];
        for doc in Arc::make_mut(&mut snapshot).constructing()? {
            let parsed = parse(&doc.path, &doc.text)?;
            let path = doc.index["sourcePath"].as_str().ok_or("缺少模块引入路径")?;
            let ids =
                serde_json::from_value(doc.index["nodes"].clone()).map_err(|e| e.to_string())?;
            let added = source
                .introductions
                .get(&parsed.0.module.join("."))
                .map(|intro| intro.arrangement())
                .unwrap_or_default();
            let file = arranged(&parsed, &added)
                .and_then(|view| doc.layout.restore(&view.0, &ids))
                .map_err(|e| format!("{}:{e}", doc.path))?;
            files.push((path.to_owned(), file));
            doc.parsed = Ok(parsed).into();
        }
        Self::checked(files, hosts, source.introductions)?.open_project(snapshot)
    }
}
