//! 装载只保留本版工程的共享引用。首次诊断或导出故障表时才为用到的文件建立行索引。
use super::{Arc, Release, Snapshot, Value, json};
use crate::SourceLoc;
use std::sync::OnceLock;

pub(crate) struct DiagnosticSources {
    snapshot: Arc<Snapshot>,
    lines: OnceLock<Vec<OnceLock<Vec<usize>>>>,
}

impl Release {
    pub(crate) fn diagnostic_sources(&self) -> Option<DiagnosticSources> {
        Some(DiagnosticSources {
            snapshot: self.archive.project.clone()?,
            lines: OnceLock::new(),
        })
    }
}

impl DiagnosticSources {
    pub(crate) fn version(&self) -> &str {
        &self.snapshot.version
    }

    pub(crate) fn revision(&self) -> &str {
        &self.snapshot.revision
    }

    fn locate(&self, owner: &str, key: &str) -> Option<(SourceLoc, &Value, &Value)> {
        let (i, doc, def) = self
            .snapshot
            .files
            .iter()
            .enumerate()
            .find_map(|(i, doc)| Some((i, doc, doc.index.get("definitions")?.get(owner)?)))?;
        // 默认值和变体回退的内部声明指向同一文件中的成员。
        let def = match def.get("member").and_then(Value::as_str) {
            Some(name) => doc.index.get("definitions")?.get(name)?,
            None => def,
        };
        let range = Release::site_range(def, key)?;
        let start = usize::try_from(range["start"].as_u64()?).ok()?;
        let end = usize::try_from(range["end"].as_u64()?).ok()?;
        doc.text.get(start..end)?;
        let files = self.lines.get_or_init(|| {
            self.snapshot
                .files
                .iter()
                .map(|_| OnceLock::new())
                .collect()
        });
        let offsets = files[i].get_or_init(|| {
            std::iter::once(0)
                .chain(doc.text.match_indices('\n').map(|(pos, _)| pos + 1))
                .collect()
        });
        let line = offsets.partition_point(|&offset| offset <= start);
        let col = doc.text[offsets[line - 1]..start].chars().count() + 1;
        let loc = SourceLoc {
            file: doc.path.clone(),
            line: u32::try_from(line).ok()?,
            col: u32::try_from(col).ok()?,
        };
        Some((loc, range, &def["origin"]))
    }

    pub(crate) fn source(&self, owner: &str, key: &str) -> Option<SourceLoc> {
        self.locate(owner, key).map(|(loc, _, _)| loc)
    }

    pub(crate) fn fault_site(&self, node: &str) -> Option<(SourceLoc, &Value, &Value)> {
        let (owner, key, _) = serde_json::from_str::<(String, String, Vec<Value>)>(node).ok()?;
        self.locate(&owner, crate::source_key(&key))
    }

    pub(crate) fn annotate(&self, detail: &mut Value, node: &str) {
        detail["version"] = json!(self.version());
        detail["projectRevision"] = json!(self.revision());
        if let Some((loc, range, origin)) = self.fault_site(node) {
            detail["origin"] = origin.clone();
            detail["projectSource"] = json!({"path":loc.file, "range":range});
            detail["line"] = json!(loc.line);
            detail["column"] = json!(loc.col);
        }
    }
}
