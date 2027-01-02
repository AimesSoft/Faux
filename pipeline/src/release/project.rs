//! 可选的源码快照。执行身份由定义归档确定，文件身份另外固定原文字节、
//! 对应表和派生基础。编辑时只产生新快照，不写入原工程或安装目录。
use super::*;
mod arrange;
pub(super) use arrange::{Added, compact};
use arrange::arranged;
mod delta;
pub(super) use delta::Draft;
mod diagnostics;
pub(crate) use diagnostics::DiagnosticSources;
mod diff;
pub use diff::{project_diff, project_file_diff};
mod input;
use input::{Input, Parsed, parse};
mod mapping;
mod merge;
mod packed;
use packed::Files;
mod positions;
mod rebuild;
mod render;
mod store;
mod uses;
mod writeback;
use positions::{correspondence, equivalent, relocate};
pub use store::ProjectStore;

const FORMAT: &str = "faux.project.1";
// 只携带最近的修订号，避免每次发布都把整条历史带进应用。
const MERGE_BASES: usize = 64;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Snapshot {
    revision: String,
    version: String,
    // 只有程序转换才推进引入上下文。仅改注释不能改变下一次添加模块的来源，
    // 已撤销的定义在同一物理路径重新出现时也不能复用原身份。
    lineage: String,
    parent: Option<(String, String)>,
    // 直接父版已经在 parent 中。旧归档不含更早的修订。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ancestors: Vec<String>,
    files: Files,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    path: String,
    text: String,
    is_mod: bool,
    reconstructed: bool,
    index: Value,
    layout: rebuild::Layout,
    #[serde(skip)]
    parsed: std::sync::OnceLock<Check<Parsed>>,
}

impl Snapshot {
    pub(super) fn prefix(&self) -> String {
        format!("project/{}/", self.lineage)
    }

    fn successor(&self, version: &str) -> String {
        if self.version == version {
            self.lineage.clone()
        } else {
            digest(format!("{}:{version}", self.lineage).as_bytes())
        }
    }

    fn prior_revisions(&self) -> Vec<String> {
        self.parent
            .iter()
            .map(|(_, revision)| revision)
            .chain(&self.ancestors)
            .take(MERGE_BASES - 1)
            .cloned()
            .collect()
    }

    fn identity(&self) -> Check<String> {
        let bytes = serde_json::to_vec(&(
            FORMAT,
            LANGUAGE,
            &self.version,
            &self.lineage,
            &self.parent,
            &self.files,
        ))
        .map_err(|e| e.to_string())?;
        // 保留旧归档的逐字节身份。有历史时将其绑定到同一份工程修订。
        if self.ancestors.is_empty() {
            return Ok(digest(&bytes));
        }
        let record = (FORMAT, "ancestors", digest(&bytes), &self.ancestors);
        Ok(digest(
            &serde_json::to_vec(&record).map_err(|e| e.to_string())?,
        ))
    }
    fn sources(&self) -> Check<Vec<SourceFile>> {
        Ok(self
            .documents()?
            .iter()
            .map(|d| SourceFile {
                path: d.path.clone(),
                text: d.text.clone(),
                is_mod: d.is_mod,
            })
            .collect())
    }
}

// 已发布工程的路径参与修订标识。读入旧工程时保留原文件名。
fn source_path(path: &std::path::Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("fox" | "fx")
    )
}

pub fn validate_path(path: &str) -> Check<()> {
    let invalid = path.contains(['\\', ':', '\0'])
        || !source_path(std::path::Path::new(path))
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || matches!(
            path.split('/').next(),
            Some(".faux-project.json" | ".faux-base.json")
        );
    if invalid {
        return Err(format!("需要工程内的相对 .fox 路径：{path}"));
    }
    Ok(())
}

fn inventory<'a>(paths: impl Iterator<Item = &'a str>) -> Check<()> {
    let mut seen = BTreeSet::new();
    for path in paths {
        validate_path(path)?;
        if !seen.insert(path) {
            return Err(format!("工程文件重复：{path}"));
        }
    }
    for path in &seen {
        if path
            .match_indices('/')
            .any(|(index, _)| seen.contains(&path[..index]))
        {
            return Err(format!("工程中同一路径不能既是文件又是目录：{path}"));
        }
    }
    Ok(())
}

pub(super) fn verify_source(file: &ast::File, text: &str) -> Check<()> {
    let (parsed, _) = faux::parse_with_ranges(text)?;
    if !equivalent(&parsed, file) {
        return Err(format!("{} 的原文和追加模块不一致", file.module.join(".")));
    }
    Ok(())
}

impl Release {
    pub fn compile_project(sources: &[SourceFile]) -> Check<Self> {
        let release = Self::compile(sources)?;
        let mut files = Vec::new();
        for (path, syntax) in &release.syntax()[..release.syntax().len() - sources.len()] {
            let pkg = syntax.module.join(".");
            let text =
                dependencies::embedded(&pkg).ok_or_else(|| format!("缺少依赖源码：{pkg}"))?;
            files.push(SourceFile {
                path: path.clone(),
                text: text.into(),
                is_mod: false,
            });
        }
        files.extend_from_slice(sources);
        let lineage = release.version.clone();
        release.attach(
            files.into_iter().map(Input::new).collect::<Check<_>>()?,
            None,
            Vec::new(),
            lineage,
            &BTreeSet::new(),
        )
    }

    pub fn project_revision(&self) -> Option<&str> {
        self.archive.project.as_ref().map(|s| s.revision.as_str())
    }

    pub fn project_parent(&self) -> Option<(&str, &str)> {
        self.archive
            .project
            .as_ref()?
            .parent
            .as_ref()
            .map(|(p, s)| (p.as_str(), s.as_str()))
    }

    pub fn check_project_base(&self, base: &Release) -> Check<()> {
        let pair = (base.version(), base.snapshot()?.revision.as_str());
        if pair != (self.version(), self.snapshot()?.revision.as_str())
            && (self.project_parent() != Some(pair)
                || self.snapshot()?.lineage != base.snapshot()?.successor(self.version())
                || !self.snapshot()?.ancestors.is_empty()
                    && self.snapshot()?.ancestors != base.snapshot()?.prior_revisions())
        {
            return Err("基础程序版本或工程修订已过期".into());
        }
        Ok(())
    }

    fn snapshot(&self) -> Check<&Snapshot> {
        self.archive
            .project
            .as_deref()
            .ok_or_else(|| "此版本没有附带源码工程".into())
    }

    pub fn without_project(&self) -> Self {
        let mut result = self.clone();
        if result.archive.project.is_some() {
            Arc::make_mut(&mut result.archive).project = None;
        }
        result
    }

    pub fn project_files(&self) -> Check<Vec<SourceFile>> {
        self.snapshot()?.sources()
    }

    pub(super) fn source_mapping(&self, at: usize) -> Option<(&str, &Value)> {
        let file = self.archive.project.as_ref()?.documents().ok()?.get(at)?;
        Some((&file.path, &file.index))
    }

    pub fn project_info(&self) -> Check<Value> {
        let snapshot = self.snapshot()?;
        let files = snapshot
            .documents()?
            .iter()
            .map(|f| {
                let mut record = f.index.clone();
                record["path"] = json!(f.path);
                record["isMod"] = json!(f.is_mod);
                record["reconstructed"] = json!(f.reconstructed);
                record["bytes"] = json!(f.text.len());
                record
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"format":FORMAT,"language":LANGUAGE,"version":self.version(),
            "projectRevision":snapshot.revision,"parent":snapshot.parent,"hosts":self.hosts(),
            "files":files}),
        )
    }

    pub fn merge_project(&self, base: &Release, draft: &[SourceFile]) -> Check<Vec<SourceFile>> {
        merge::merge_project(base, self, draft)
    }

    pub fn with_project_files(
        &self,
        files: &[SourceFile],
        moves: &BTreeMap<String, String>,
        extra: &Value,
    ) -> Check<Release> {
        inventory(files.iter().map(|f| f.path.as_str()))?;
        let old = self.project_files()?;
        if old == files && moves.is_empty() && extra.as_array().is_some_and(Vec::is_empty) {
            return Ok(self.clone());
        }
        let inputs = self.inputs(files)?;
        let next = delta::derive_inputs(
            self,
            &old,
            &inputs,
            moves,
            extra,
            &self.snapshot()?.revision,
        )?;
        self.reconcile(next, &inputs, extra, true)
    }

    pub(super) fn write_project(&self, next: Release, edits: &Value) -> Check<Self> {
        if self.project_revision().is_none() {
            return Ok(next);
        }
        if !faux::HAS_SOURCE_FRONTEND {
            return Err("写回工程需要文本前端，请提供已核对的候选工程或显式另存结构化版本".into());
        }
        let files = self
            .snapshot()?
            .documents()?
            .iter()
            .map(Document::input)
            .collect::<Check<Vec<_>>>()?;
        self.reconcile(next, &files, edits, false)
    }

    fn selector_positions(
        &self,
        at: usize,
        file: &ast::File,
        ids: &positions::Ids,
    ) -> BTreeMap<ast::NodeId, Pos> {
        if self.position_sites.values().any(|(host, _)| *host == at) {
            positions::physical_positions(file, ids)
        } else {
            BTreeMap::new()
        }
    }

    fn reconcile(&self, next: Release, files: &[Input], extra: &Value, draft: bool) -> Check<Self> {
        let previous = self.snapshot()?;
        let mut inputs = BTreeMap::new();
        let mut reconstructed = BTreeSet::new();
        for (i, file) in files.iter().enumerate() {
            // 草稿已是改后的样子。结构化编辑的原文还是基础版，先按基础版的次序排列。
            if draft {
                inputs.insert(file.parsed.0.module.join("."), file.clone());
            } else {
                let file = file.clone().arrange(self.added_functions(i))?;
                inputs.insert(self.modules()[i].pkg.clone(), file);
            }
        }
        // 重建的是一次具体引入的原文。作者撤销后交回同名源文件时，
        // 不能把旧标记转给它，同一引入的移动或局部修订则保留标记。
        if previous.documents()?.iter().any(|doc| doc.reconstructed) {
            let generated = previous
                .documents()?
                .iter()
                .filter(|doc| doc.reconstructed)
                .filter_map(|doc| doc.index["origin"].as_str())
                .collect::<BTreeSet<_>>();
            for (module, origin) in next.modules().iter().zip(next.source_identities()?) {
                if generated.contains(origin.as_str()) {
                    reconstructed.insert(module.pkg.clone());
                }
            }
        }
        for raw in extra.as_array().ok_or("变更需要操作数组")? {
            if let Some(name) = raw["remove"].as_str()
                && !draft
            {
                inputs.remove(name);
            }
        }
        for raw in extra.as_array().unwrap() {
            let text = raw["source"].as_str().or_else(|| raw["add"].as_str());
            if let Some(text) = text {
                let path = raw["path"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("change/{}.fox", digest(text.as_bytes())));
                let file = SourceFile {
                    path,
                    text: text.to_owned(),
                    is_mod: true,
                };
                let file = Input::new(file)?;
                let pkg = file.parsed.0.module.join(".");
                if inputs.insert(pkg.clone(), file).is_some() {
                    return Err(format!("重复的工程原文：{pkg}"));
                }
            }
        }
        let mut result = vec![];
        let mut ids = BTreeMap::new();
        let mut positions = vec![];
        let prefix = previous.prefix();
        for (i, (logical, syntax)) in next.syntax().iter().enumerate() {
            let path = logical.strip_prefix(&prefix).unwrap_or(logical);
            let pkg = &next.modules()[i].pkg;
            let mut file = if let Some(file) = inputs.remove(pkg) {
                file
            } else if let Some(text) = dependencies::embedded(pkg)
                && path == format!("std/{}.fox", &pkg[4..])
                && !self.modules().iter().any(|m| &m.pkg == pkg)
            {
                Input::new(SourceFile {
                    path: path.to_owned(),
                    text: text.into(),
                    is_mod: true,
                })?
            } else {
                reconstructed.insert(pkg.clone());
                Input::new(SourceFile {
                    path: path.to_owned(),
                    text: render::file(syntax).map_err(|e| format!("{path}:{e}"))?,
                    is_mod: true,
                })?
            };
            if draft {
                file = file.arrange(next.added_functions(i))?;
            }
            file.source.is_mod = i >= next.hosts();
            let map = match correspondence(syntax, &file.parsed.0) {
                Ok(ids) => ids,
                Err(_) => {
                    file.revise_as(
                        &positions::before_relocation(syntax, &file.parsed.0),
                        next.added_functions(i),
                    )?;
                    correspondence(syntax, &file.parsed.0)
                        .map_err(|e| format!("{}:{e}", file.path))?
                }
            };
            positions.push(next.selector_positions(i, &file.parsed.0, &map));
            ids.insert(pkg.clone(), map);
            result.push(file);
        }
        positions::write_sites(&next, &mut result, &mut ids, &mut positions)?;
        if draft && !next.position_sites.is_empty() {
            next.check_site_edits(&result, &ids)?;
        }
        if next.version() == self.version()
            && result
                .iter()
                .map(|i| &i.source)
                .eq(previous.sources()?.iter())
        {
            return Ok(self.clone());
        }
        let lineage = previous.successor(next.version());
        next.attach(
            result,
            Some((self.version.clone(), previous.revision.clone())),
            previous.prior_revisions(),
            lineage,
            &reconstructed,
        )
    }

    // 草稿中的新位置已经由 Draft::bind 确认。结构化编辑写回后可能
    // 移动了整份文件的行列或节点号，重新编译实际原文并核对选中的同一节点。
    fn check_site_edits(
        &self,
        projected: &[Input],
        ids: &BTreeMap<String, positions::Ids>,
    ) -> Check<()> {
        let files = projected
            .iter()
            .map(|f| (f.path.clone(), f.parsed.0.clone()))
            .collect();
        let (_, raw) = faux::emit_release_bindings(files).map_err(|errors| errors.join("\n"))?;
        for (id, &(host, node)) in self.position_sites.iter() {
            let mapped = ids[&self.modules()[host].pkg]
                .get(&node)
                .map(|&n| (host, n));
            if mapped.is_none() || raw.position_sites.get(id) != mapped.as_ref() {
                return Err(format!(
                    "补丁 {} 的目标节点与候选源码不符，需要明确重绑",
                    key(id)
                ));
            }
        }
        Ok(())
    }

    fn attach(
        mut self,
        sources: Vec<Input>,
        parent: Option<(String, String)>,
        ancestors: Vec<String>,
        lineage: String,
        reconstructed: &BTreeSet<String>,
    ) -> Check<Self> {
        inventory(sources.iter().map(|f| f.path.as_str()))?;
        if sources.len() != self.syntax().len() {
            return Err("源码工程与定义文件数不符".into());
        }
        let sources = sources
            .into_iter()
            .enumerate()
            .map(|(i, source)| source.arrange(self.added_functions(i)))
            .collect::<Check<Vec<_>>>()?;
        let mut ids = BTreeMap::new();
        let mut positions = vec![];
        for (i, source) in sources.iter().enumerate() {
            if source.is_mod != (i >= self.hosts()) {
                return Err(format!("{} 的模块角色不符", source.path));
            }
            let file = &source.parsed.0;
            let map = correspondence(&self.syntax()[i].1, file)
                .map_err(|e| format!("{}:{e}", source.path))?;
            positions.push(self.selector_positions(i, file, &map));
            ids.insert(self.modules()[i].pkg.clone(), map);
        }
        let (expanded, resolution) = faux::resolve_explicit_syntax(self.syntax().to_vec())
            .map_err(|errors| errors.join("\n"))?;
        let mut lexical = mapping::lexical(&self, &resolution, &ids, &sources);
        positions::supplement_generated(
            &self,
            Some(&expanded),
            &sources,
            &mut ids,
            &mut positions,
        )?;
        let origins = self.source_identities()?;
        let mut files = vec![];
        for (i, input) in sources.into_iter().enumerate() {
            let Input {
                source,
                raw,
                parsed,
                ..
            } = input;
            let (file, ranges) = parsed.as_ref();
            let (logical, syntax) = &self.syntax()[i];
            let module = &self.modules()[i];
            let pkg = &module.pkg;
            if !equivalent(&relocate(&self, syntax, &ids, &positions)?, file) {
                return Err(format!("{}:补丁指向的源码位置与定义不符", source.path));
            }
            let mut index = mapping::index(&self, i, file, ranges, &ids[pkg])?;
            index["lexical"] = std::mem::take(&mut lexical[i]);
            index["module"] = json!(pkg);
            index["origin"] = json!(origins[i]);
            index["sourcePath"] = json!(logical);
            index["dependencies"] = json!(revision::dependencies(&self, module));
            index["nodes"] = json!(ids[pkg]);
            index["content"] = json!(digest(source.text.as_bytes()));
            files.push(Document {
                layout: rebuild::Layout::record(syntax, file, &ids[pkg])
                    .map_err(|e| format!("{}:{e}", source.path))?,
                path: source.path,
                text: source.text,
                parsed: Ok(raw).into(),
                is_mod: source.is_mod,
                reconstructed: reconstructed.contains(pkg),
                index,
            });
        }
        let mut snapshot = Snapshot {
            version: self.version.clone(),
            parent,
            ancestors,
            lineage,
            files: Files::Open(files),
            revision: String::new(),
        };
        snapshot.revision = snapshot.identity()?;
        Arc::make_mut(&mut self.archive).project = Some(Arc::new(snapshot));
        Ok(self)
    }

    pub(super) fn open_project(mut self, snapshot: Arc<Snapshot>) -> Check<Self> {
        if snapshot.version != self.version()
            || snapshot.revision != snapshot.identity()?
            || snapshot.lineage.len() != 64
            || !snapshot.lineage.bytes().all(|b| b.is_ascii_hexdigit())
            || snapshot.parent.is_none()
                && (snapshot.lineage != self.version() || !snapshot.ancestors.is_empty())
            || snapshot.ancestors.len() >= MERGE_BASES
            || snapshot
                .ancestors
                .iter()
                .any(|r| r.len() != 64 || !r.bytes().all(|b| b.is_ascii_hexdigit()))
            || snapshot.documents()?.len() != self.syntax().len()
        {
            return Err("工程修订与程序版本、内容或对应记录不符".into());
        }
        inventory(snapshot.documents()?.iter().map(|d| d.path.as_str()))?;
        let mut reconstructed = BTreeSet::new();
        for (i, doc) in snapshot.documents()?.iter().enumerate() {
            let pkg = &self.modules()[i].pkg;
            if doc.is_mod != (i >= self.hosts())
                || doc.index["module"] != *pkg
                || doc.index["content"] != digest(doc.text.as_bytes())
            {
                return Err(format!("{}:工程文件与模块不符", doc.path));
            }
            if doc.reconstructed {
                reconstructed.insert(pkg.clone());
            }
        }
        if faux::HAS_SOURCE_FRONTEND {
            self = self.attach(
                snapshot
                    .documents()?
                    .iter()
                    .map(Document::input)
                    .collect::<Check<_>>()?,
                snapshot.parent.clone(),
                snapshot.ancestors.clone(),
                snapshot.lineage.clone(),
                &reconstructed,
            )?;
            if self.project_revision() != Some(&snapshot.revision) {
                let legacy = mapping::legacy_snapshot(&self)?;
                if legacy.revision != snapshot.revision {
                    return Err("工程重建结果与发布记录不符".into());
                }
                Arc::make_mut(&mut self.archive).project = Some(legacy);
            }
        } else {
            Arc::make_mut(&mut self.archive).project = Some(snapshot);
        }
        Ok(self)
    }
}
