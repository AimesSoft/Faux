//! 可再次编程的发布物。保留未织入的类型图和结构化语法，无需项目文件或源码。
//! 新旧模块合并检查，检查通过才构造不可变候选。装载不依赖活实例。
use crate::{
    ExecutionLimits, Loaded, Script,
    evolution::{Error, Instance, Revision},
    link::{Check, key, link_modules},
    load_program,
    resume::digest,
};
use faux::{
    SourceFile, ast,
    core::{Anchor, Artifact, Id, Node, Op, Patch},
    lexer::Pos,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod batch;
mod dependencies;
mod document;
pub use document::{decode_document, json_depth};
pub(crate) use document::{read_property, replace_property};
mod fields;
mod inline;
mod legacy;
mod project;
pub(crate) use project::DiagnosticSources;
pub use project::{ProjectStore, project_diff, project_file_diff, validate_path};
mod query;
mod revision;
mod syntax;
pub use fields::Observation;
pub use query::RevisionDiff;
pub(crate) use revision::literal_default;
use revision::{BodyEdit, Introductions};

type Syntax = (String, ast::File);
const FORMAT: &str = "faux.release.1";
const LANGUAGE: &str = "faux.core.1";

#[derive(Clone)]
pub struct Release {
    archive: Arc<Archive>,
    order: Vec<Id>,
    dispatch: Vec<faux::core::Dispatch>,
    /// 装配时已有的实际状态根及其实参。重新打开归档时从类型图恢复。
    pub(crate) root_templates: Arc<BTreeMap<String, crate::link::RootTemplate>>,
    reach: Arc<crate::link::Reaches>,
    conditions: Arc<faux::emit::PatchConditions>,
    unpruned: Arc<BTreeMap<String, Artifact>>,
    entries: Arc<BTreeMap<Id, faux::emit::Registration>>,
    forms: Arc<faux::emit::FormBindings>,
    folded_initializers: Arc<BTreeMap<Id, faux::core::Body>>,
    // 同名方法保留执行身份。只在编辑索引内区分字段和变体。
    member_aliases: Arc<BTreeMap<String, Id>>,
    extension_uses: Arc<BTreeMap<String, BTreeMap<Id, String>>>,
    member_calls: Arc<BTreeMap<(usize, ast::NodeId), Id>>,
    entry_values: Arc<BTreeMap<Id, ast::NodeId>>,
    position_sites: Arc<BTreeMap<Id, (usize, ast::NodeId)>>,
    // 各模块的空位之前已发射的声明数，按空位先后排列。
    removed_slots: Arc<BTreeMap<String, Vec<usize>>>,
    version: String,
    origins: Arc<BTreeMap<String, Value>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    format: String,
    language: String,
    hosts: usize,
    files: Vec<Syntax>,
    modules: Vec<Artifact>,
    // 由节点中的状态实参唯一确定，不能从文件指定哪些引入可省略。
    #[serde(skip)]
    state_type_imports: Vec<(usize, usize)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    introductions: Introductions,
    // 程序身份在附加工程前计算。同一程序可以有多个工程修订。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<Arc<project::Snapshot>>,
}

// 外调效果、标准协议和空记录的外部标记由语法和绑定唯一导出。格式 1 的版本摘要保持
// 首次发布时的输入，避免重开旧包时使已有变更和签名 AOT 目录失效。
fn derived_bits(modules: &mut [Artifact]) -> impl Iterator<Item = &mut Option<bool>> {
    modules.iter_mut().flat_map(|m| {
        m.decls.iter_mut().flat_map(|d| [&mut d.effects.external, &mut d.extern_record, &mut d.standard_effects])
            .chain(m.imports.iter_mut().map(|i| &mut i.allowed.external))
    })
}

impl Archive {
    fn version(&mut self) -> Check<String> {
        let state_types = self.state_type_imports.iter().map(|&(index, len)| {
            (index, self.modules[index].imports.split_off(len))
        }).collect::<Vec<_>>();
        let saved = derived_bits(&mut self.modules).map(Option::take).collect::<Vec<_>>();
        // 声明顺序表和 linear 位由语法和名称绑定唯一确定。旧格式只有平铺通知。
        let groups = self.modules.iter_mut().map(|m| std::mem::take(&mut m.patch_groups)).collect::<Vec<_>>();
        let linear = self.modules.iter_mut().flat_map(|m| &mut m.patches)
            .map(|p| std::mem::take(&mut p.linear)).collect::<Vec<_>>();
        let bytes = serde_json::to_vec(self);
        for (patch, assertion) in self.modules.iter_mut().flat_map(|m| &mut m.patches).zip(linear) {
            patch.linear = assertion;
        }
        for (module, order) in self.modules.iter_mut().zip(groups) { module.patch_groups = order; }
        for (bit, value) in derived_bits(&mut self.modules).zip(saved) {
            *bit = value;
        }
        for (index, imports) in state_types {
            self.modules[index].imports.extend(imports);
        }
        let bytes = bytes.map_err(|e| e.to_string())?;
        document::depth(&bytes)?;
        Ok(digest(&bytes))
    }
}

/// 精确绑定基础发布物的变更。可跨实例保存和传递，不包含运行状态。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    base: String,
    #[serde(default, rename = "projectRevision", skip_serializing_if = "Option::is_none")]
    project_revision: Option<String>,
    edits: Value,
}

impl Change {
    pub fn base(&self) -> &str {
        &self.base
    }
    pub fn project_revision(&self) -> Option<&str> {
        self.project_revision.as_deref()
    }
    pub fn edits(&self) -> &Value {
        &self.edits
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Edit {
    Revise(BodyEdit),
    Signature(revision::SignatureEdit),
    Confirm(revision::Confirm),
    Retarget(revision::Retarget),
    Add {
        add: String,
        path: Option<String>,
    },
    Module {
        #[serde(deserialize_with = "module_syntax")]
        module: Box<ast::File>,
        path: Option<String>,
        // 变更首次引入库时附带的模块。未标识的旧变更仍按显式模块处理。
        #[serde(default)]
        dependency: bool,
        // 工程变更携带首次加入的原文，接收方不必提供同版的内嵌库。
        #[serde(default)]
        source: Option<String>,
    },
    Remove {
        remove: String,
    },
    /// 普通函数和方法的明确改名，两边都写完整地址。
    Rename {
        rename: String,
        to: String,
    },
    Patch {
        patch: String,
        target: String,
        key: Option<String>,
        op: String,
        value: Value,
    },
}

// untagged 会把 JSON 对象的键先存成普通字符串。再按 JSON 读取一次，
// 保留 state_args 中节点号的数字键规则，与直接解码发布物相同。
fn module_syntax<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Box<ast::File>, D::Error> {
    serde_json::from_value(Value::deserialize(input)?).map_err(serde::de::Error::custom)
}

fn parsed(sources: &[SourceFile]) -> Check<Vec<Syntax>> {
    faux::parse_sources(sources).map_err(|errors| errors.join("\n"))
}

fn qualified(name: &str) -> Check<Id> {
    let (pkg, name) = name.split_once("::").ok_or("名称应为模块::声明")?;
    if pkg.is_empty() || name.is_empty() || name.contains("::") {
        return Err("名称应为模块::声明".into());
    }
    Ok(Id::named(pkg.into(), name.into()))
}

fn literal(value: Value) -> Check<ast::ExprKind> {
    use ast::ExprKind::*;
    Ok(match value {
        Value::Bool(v) => Bool(v),
        Value::String(v) => Str(v),
        Value::Number(v) if v.is_u64() || v.is_i64() => Int(v.to_string()),
        Value::Number(v) => Decimal(v.to_string()),
        Value::Null => None,
        _ => return Err("需要标量值".into()),
    })
}

impl Release {
    pub fn compile(sources: &[SourceFile]) -> Check<Self> {
        let hosts = sources.iter().take_while(|s| !s.is_mod).count();
        if hosts == 0 || sources[hosts..].iter().any(|s| !s.is_mod) {
            return Err("先给出基础模块，再按顺序给出扩展".into());
        }
        let (files, hosts) = dependencies::initial(parsed(sources)?, hosts)?;
        Self::from_syntax(files, hosts)
    }

    /// 结构化构造绕过文本解析器，名称解析、捕获和类型检查路径相同。
    pub fn from_syntax(files: Vec<Syntax>, hosts: usize) -> Check<Self> {
        Self::checked(files, hosts, Introductions::new())
    }

    fn checked(files: Vec<Syntax>, hosts: usize, introductions: Introductions) -> Check<Self> {
        let release = Self::checked_with_additions(files, hosts, introductions, &BTreeSet::new(), &BTreeSet::new(), &BTreeSet::new())?;
        release.check_recorded_additions()?;
        Ok(release)
    }

    fn checked_with_additions(
        files: Vec<Syntax>,
        hosts: usize,
        introductions: Introductions,
        appending: &BTreeSet<String>,
        resigned: &BTreeSet<Id>,
        introduced: &BTreeSet<String>,
    ) -> Check<Self> {
        if files.iter().any(|(_, f)| {
            f.implicit || f.module.is_empty() || f.uses.iter().any(|u| u.path.is_empty())
        }) {
            return Err("发布物需要具名的显式模块".into());
        }
        for (path, file) in &files {
            syntax::validate(file).map_err(|why| format!("{path}: {why}"))?;
        }
        let (modules, bindings) =
            faux::emit_release_bindings(files.clone()).map_err(|errors| errors.join("\n"))?;
        if files.len() != modules.len() {
            return Err("模块与语法图不对应".into());
        }
        let mut linked = link_modules(modules.clone(), hosts, None)?;
        // 数据阶段的冲突属于整批定义，与执行设备和实例无关。保留档案中的未织入图。
        crate::stage::freeze(&mut linked)?;
        let order = linked.patches.into_iter().map(|p| p.id).collect();
        let archive = Archive {
            format: FORMAT.into(),
            language: LANGUAGE.into(),
            hosts,
            files,
            modules,
            state_type_imports: bindings.state_type_imports,
            introductions,
            project: None,
        };
        let aliases = fields::aliases(&archive.modules);
        let folded_initializers = bindings.folded_initializers.into_iter()
            .map(|(id, body)| (aliases.get(&key(&id)).cloned().unwrap_or(id), body))
            .collect();
        let mut release = Self {
            archive: Arc::new(archive),
            order,
            dispatch: linked.dispatch,
            root_templates: Arc::new(linked.root_templates),
            reach: Arc::new(linked.reach),
            conditions: Arc::new(bindings.conditions),
            unpruned: Arc::new(bindings.unpruned),
            entry_values: Arc::new(bindings.registrations.values()
                .map(|e| (e.value.clone(), e.target)).collect()),
            entries: Arc::new(bindings.registrations),
            position_sites: Arc::new(bindings.position_sites),
            removed_slots: Arc::new(bindings.removed),
            forms: Arc::new(bindings.forms),
            folded_initializers: Arc::new(folded_initializers),
            member_aliases: Arc::new(aliases),
            extension_uses: Arc::new(bindings.extension_uses),
            member_calls: Arc::new(bindings.member_calls),
            version: String::new(),
            origins: Arc::default(),
        };
        release.record_additions(appending, resigned, introduced)?;
        release.version = Arc::make_mut(&mut release.archive).version()?;
        revision::validate(&release)?;
        release.origins = Arc::new(release.definition_origins()?);
        Ok(release)
    }

    pub fn encode(&self) -> Check<String> {
        serde_json::to_string(self.archive.as_ref()).map_err(|e| e.to_string())
    }

    pub fn decode(text: &str) -> Check<Self> {
        let mut archive: Archive = decode_document(text.as_bytes())?;
        if archive.format != FORMAT || archive.language != LANGUAGE {
            return Err("发布格式或语言版本不匹配".into());
        }
        let result = Self::checked(archive.files, archive.hosts, archive.introductions)?;
        // 只有整份旧图都没有该位时才补入复核所得的事实，部分缺失和篡改仍由全图比较拒绝。
        let old_effects = archive.modules.iter().all(|m| {
            m.decls.iter().all(|d| d.effects.external.is_none())
                && m.imports.iter().all(|i| i.allowed.external.is_none())
        });
        let old_records = archive.modules.iter().flat_map(|m| &m.decls).all(|d| d.extern_record.is_none());
        let old_protocol = archive.modules.iter().flat_map(|m| &m.decls).all(|d| d.standard_effects.is_none());
        let old_groups = archive.modules.iter().all(|m| m.patch_groups.is_empty());
        let old_linear = archive.modules.iter().flat_map(|m| &m.patches).all(|p| !p.linear);
        for (stored, checked) in archive.modules.iter_mut().zip(result.modules()) {
            for (d, current) in stored.decls.iter_mut().zip(&checked.decls) {
                if old_effects { d.effects.external = current.effects.external; }
                if old_protocol { d.standard_effects = current.standard_effects; }
                if old_records { d.extern_record = current.extern_record; }
            }
            if old_effects {
                for (i, current) in stored.imports.iter_mut().zip(&checked.imports) {
                    i.allowed.external = current.allowed.external;
                }
            }
            if old_groups { stored.patch_groups.clone_from(&checked.patch_groups); }
            if old_linear {
                for (p, current) in stored.patches.iter_mut().zip(&checked.patches) {
                    p.linear = current.linear;
                }
            }
        }
        if result.modules() != archive.modules && !legacy::matches(&result, &archive.modules) {
            return Err("发布物的类型图与语法和绑定不一致".into());
        }
        match archive.project {
            Some(snapshot) => result.open_project(snapshot)?.pack_project(),
            None => Ok(result),
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }
    pub(crate) fn definition_origin(&self, name: &str) -> Option<&Value> {
        self.origins.get(name)
    }
    pub fn modules(&self) -> &[Artifact] {
        &self.archive.modules
    }
    pub fn syntax(&self) -> &[Syntax] {
        &self.archive.files
    }
    pub fn hosts(&self) -> usize {
        self.archive.hosts
    }

    /// 类型图相同的两个模块仍可有不同的引入记录。追加和撤销都要核对归档前缀。
    pub(crate) fn extends(&self, base: &Release) -> bool {
        let count = base.modules().len();
        if self.hosts() != base.hosts()
            || self.modules().len() <= count
            || !self.modules().starts_with(base.modules())
        {
            return false;
        }
        let prefix = |release: &Release| {
            let introductions = base
                .modules()
                .iter()
                .map(|module| release.archive.introductions.get(&module.pkg))
                .collect::<Vec<_>>();
            serde_json::to_vec(&(&release.syntax()[..count], introductions))
        };
        matches!((prefix(self), prefix(base)), (Ok(a), Ok(b)) if a == b)
    }

    pub fn load(&self, script: &Script) -> Check<Loaded> {
        self.load_program(script.into())
    }

    pub fn load_program(&self, limits: ExecutionLimits) -> Check<Loaded> {
        let mut loaded = load_program(
            self.modules().to_vec(),
            self.hosts(),
            limits,
            None,
            &Default::default(),
        )?;
        loaded.diagnostic_sources = self.diagnostic_sources();
        Ok(loaded)
    }

    /// 创建独立的参考执行实例。应用选择要调用的函数以及下一次工作的时机。
    pub fn instantiate(&self) -> Result<Instance<'static>, Error> {
        let revision = Revision::from_release(self)?;
        Instance::new(&revision)
    }

    pub fn append(&self, sources: &[SourceFile]) -> Check<Self> {
        if sources.is_empty() || sources.iter().any(|s| !s.is_mod) {
            return Err("需要新增扩展模块".into());
        }
        let added = sources
            .iter()
            .map(|file| json!({"add":file.text,"path":file.path}))
            .collect();
        self.edit(&Value::Array(added))
    }

    pub fn remove(&self, modules: &[&str]) -> Check<Self> {
        let names = modules
            .iter()
            .map(|s| s.to_string())
            .collect::<BTreeSet<_>>();
        if names.len() != modules.len() {
            return Err("撤销目标重复".into());
        }
        let next = self.compose(names, BTreeSet::new(), batch::Packages::default(), revision::Revisions::default(), None, &mut vec![])?;
        self.write_project(next, &json!([]))
    }

    pub fn change(&self, edits: &Value) -> Check<Change> {
        self.preview(edits).map(|(change, _)| change)
    }

    /// 同一次派生返回可保存的变更和只读候选，便于工具继续查询。
    pub fn preview(&self, edits: &Value) -> Check<(Change, Self)> {
        let (change, next) = self.structured_preview(edits)?;
        let projected = self.write_project(next, &change.edits)?;
        Ok((change, projected))
    }

    fn structured_preview(&self, edits: &Value) -> Check<(Change, Self)> {
        let edits = self.pinned_edits(edits)?;
        let next = self.apply_edits_with_layout(&edits, None)?;
        let change = Change {
            base: self.version.clone(),
            project_revision: self.project_revision().map(String::from),
            edits,
        };
        Ok((change, next))
    }

    pub fn derive(&self, change: &Change) -> Check<Self> {
        if change.base != self.version {
            return Err("变更预期的基础版本不符".into());
        }
        if self.project_revision() != change.project_revision() {
            return Err("变更预期的工程修订不符".into());
        }
        self.apply_edits(&change.edits)
    }

    /// 同批编辑先组合，最后一次性解析依赖和检查结果。
    pub fn edit(&self, edits: &Value) -> Check<Self> {
        self.apply_edits(&self.pinned_edits(edits)?)
    }

    fn apply_edits(&self, edits: &Value) -> Check<Self> {
        let next = self.apply_edits_with_layout(edits, None)?;
        self.write_project(next, edits)
    }

    // 源码工程提交的清单同时固定模块顺序和基础模块范围。
    fn apply_edits_with_layout(&self, edits: &Value, layout: Option<&project::Draft<'_>>) -> Check<Self> {
        self.compose_edits(edits, layout, &mut vec![])
    }

    /// 这批编辑还有哪些旧用法没有改写也没有确认。其他检查失败时也给出已经查到的。
    fn pending_uses(&self, edits: &Value, layout: Option<&project::Draft<'_>>) -> Vec<revision::StaleUse> {
        let mut uses = vec![];
        let _ = self.compose_edits(edits, layout, &mut uses);
        uses
    }

    fn compose_edits(
        &self,
        edits: &Value,
        layout: Option<&project::Draft<'_>>,
        uses: &mut Vec<revision::StaleUse>,
    ) -> Check<Self> {
        document::check_value(edits, 1)?;
        let raw = edits;
        let edits: Vec<Edit> =
            serde_json::from_value(raw.clone()).map_err(|e| format!("变更格式错误：{e}"))?;
        let mut added = batch::Packages::default();
        let mut removed = BTreeSet::new();
        let mut withdrawn = BTreeSet::new();
        let mut renames = revision::Renames::new();
        let mut revisions = revision::Revisions::default();
        if !edits.is_empty() && edits.iter().all(|e| matches!(e, Edit::Module { dependency: true, .. })) {
            return Err("变更只有随附依赖，缺少编辑".into());
        }
        for edit in edits {
            match edit {
                Edit::Revise(edit) => revisions.bodies.push(edit),
                Edit::Retarget(edit) => revisions.moves.push(edit),
                Edit::Signature(edit) => revisions.signatures.push(edit),
                Edit::Confirm(edit) => revisions.confirms.push(edit),
                Edit::Add { add, path } => {
                    let path =
                        path.unwrap_or_else(|| format!("change/{}.fox", digest(add.as_bytes())));
                    let files = parsed(&[SourceFile {
                        text: add,
                        path,
                        is_mod: true,
                    }])?;
                    for file in files {
                        added.source(file)?;
                    }
                }
                Edit::Module { module, path, source, .. } => {
                    if let Some(text) = source.as_deref() {
                        project::verify_source(&module, text)?;
                    }
                    added.source((
                        path.unwrap_or_else(|| format!("{}.fox", module.module.join("."))),
                        *module,
                    ))?;
                }
                // 带 :: 的是模块里的一条声明，其余是整个模块。
                Edit::Remove { remove } => {
                    let fresh = match remove.contains("::") {
                        true => withdrawn.insert(qualified(&remove)?),
                        false => removed.insert(remove.clone()),
                    };
                    if !fresh {
                        return Err(format!("撤销目标重复：{remove}"));
                    }
                }
                Edit::Rename { rename, to } => {
                    if renames.insert(qualified(&rename)?, qualified(&to)?).is_some() {
                        return Err(format!("改名目标重复：{rename}"));
                    }
                }
                Edit::Patch {
                    patch,
                    target,
                    key,
                    op,
                    value,
                } => {
                    added.patch(qualified(&patch)?, batch::target(&target)?, key, op, value);
                }
            }
        }
        if !renames.is_empty() {
            return self.compose_renamed(raw, renames, (removed, withdrawn), layout, uses);
        }
        self.compose(removed, withdrawn, added, revisions, layout, uses)
    }

    // 先单独换名，再在换好名的这一版上完成其余编辑。引用换名后节点号不变，补丁和匿名函数
    // 因此沿用，其余检查也不必区分新旧名字。
    fn compose_renamed(
        &self,
        edits: &Value,
        renames: revision::Renames,
        (removed, withdrawn): (BTreeSet<String>, BTreeSet<Id>),
        layout: Option<&project::Draft<'_>>,
        uses: &mut Vec<revision::StaleUse>,
    ) -> Check<Self> {
        if let Some(old) = renames.keys().find(|old| removed.contains(&old.pkg) || withdrawn.contains(old)) {
            return Err(format!("同一次修改既改名又删除 {}", key(old)));
        }
        let rest = Self::after_renames(edits, &renames);
        let released = renames.keys().cloned().collect();
        let mut renamed = self.with_renames(renames)?;
        let complete = rest.as_array().is_some_and(Vec::is_empty) && !layout.is_some_and(|draft| draft.changed);
        let next = if complete {
            renamed
        } else {
            // 新模块的逻辑路径和报告中的行列仍取自当前工程。
            Arc::make_mut(&mut renamed.archive).project = self.archive.project.clone();
            renamed.compose_edits(&rest, layout, uses)?
        };
        self.check_released_names(&next, &released, &removed)?;
        Ok(next)
    }

    fn check_anchors(&self, anchors: Vec<(Id, Id, String)>) -> Check<()> {
        // 选择器只是编译手段，必须精确命中预期定义和调用阶段。
        if anchors.is_empty() { return Ok(()); }
        let fields = self.fields();
        for (id, target, anchor) in anchors {
            let destination = fields.get(&key(&target)).and_then(|f| f.body_owner()).unwrap_or(&target);
            if !self
                .patches()
                .any(|p| p.id == id && &p.target.decl == destination && p.target.key == anchor)
            {
                return Err(format!("未命中预期目标：{} @ {anchor}", key(&target)));
            }
        }
        Ok(())
    }

    fn compose(
        &self,
        removed: BTreeSet<String>,
        withdrawn: BTreeSet<Id>,
        added: batch::Packages,
        revisions: revision::Revisions,
        layout: Option<&project::Draft<'_>>,
        uses: &mut Vec<revision::StaleUse>,
    ) -> Check<Self> {
        let revision::Revisions { bodies: revisions, signatures, moves, confirms } = revisions;
        let (draft, layout) = (layout, layout.filter(|draft| draft.changed));
        // 基础模块可以在同一批里交回一份新定义。它保留原来的发布顺序与角色，
        // 但既不继承旧来源，也不把旧引用悄悄接到新名字上。
        let mut files = Vec::new();
        let mut hosts = Vec::new();
        let mut missing = removed.clone();
        for (at, (module, file)) in self.modules().iter().zip(self.syntax()).enumerate() {
            if missing.remove(&module.pkg) {
                if layout.is_none() && at < self.hosts() {
                    // 仅以同名子句合成的扩展包不算重交了基础模块。
                    if !added.has_source(&module.pkg) {
                        return Err(format!("基础模块 {} 必须在同一变更中给出替代定义", module.pkg));
                    }
                    hosts.push((at, &module.pkg));
                }
            } else {
                files.push(file.clone());
            }
        }
        if let Some(pkg) = missing.first() {
            return Err(format!("撤销目标不存在：{pkg}"));
        }
        let (mut added, patches, mut appending) = added.split(self, &removed)?;
        let functions = layout.map(|draft| &draft.functions);
        appending.extend(functions.into_iter().flat_map(|items| items.keys().cloned()));
        let fields = layout.map(|draft| &draft.fields);
        appending.extend(fields.into_iter().flat_map(|items| items.keys().cloned()));
        let introduced = added.iter().map(|(_, file)| file.module.join(".")).collect::<BTreeSet<_>>();
        if let Some(snapshot) = &self.archive.project {
            for (path, _) in &mut added {
                *path = format!("{}{}", snapshot.prefix(), path);
            }
        }
        if layout.is_none() && added.is_empty() && patches.is_empty() && removed.is_empty() && withdrawn.is_empty() && revisions.is_empty() && signatures.is_empty() && moves.is_empty() && confirms.is_empty() {
            return Err("缺少变更".into());
        }
        let touched = signatures.iter().map(revision::SignatureEdit::package)
            .chain(appending.iter().chain(withdrawn.iter().map(|id| &id.pkg)).cloned().map(Ok))
            .collect::<Check<BTreeSet<_>>>()?;
        if let Some(pkg) = signatures.iter().filter_map(|edit| edit.package().ok()).find(|pkg| removed.contains(pkg)) {
            return Err(format!("{pkg} 在同一变更中撤销，不能另外修订其中的声明头"));
        }
        self.check_signature_defaults(&signatures, &revisions)?;
        let remaining = self.check_removals(&withdrawn, &removed, &revisions, &signatures, &moves)?;
        let (mut introductions, targets) = self.revise(&mut files, &removed, &added, revisions, &moves, &touched)?;
        let signed = self.sign(&mut files, &mut introductions, &signatures)?;
        self.withdraw(&mut files, &mut introductions, &withdrawn)?;
        for (pkg, items) in functions.into_iter().flatten() {
            let (_, file) = files.iter_mut().find(|(_, file)| file.module.join(".") == *pkg)
                .ok_or_else(|| format!("找不到要追加声明的模块：{pkg}"))?;
            for item in items { item.append(file)?; }
        }
        if let Some(fields) = fields {
            self.reshape(&mut files, &mut introductions, fields)?;
        }
        for (at, pkg) in hosts {
            let replacement = added
                .iter()
                .position(|(_, f)| f.module.join(".") == *pkg)
                .expect("已检查基础模块的替代定义");
            files.insert(at, added.remove(replacement));
        }
        files.extend(added);
        let mut anchors = self.retarget(&mut files, &mut introductions, &targets, &moves)?;
        let moved = anchors.iter().map(|(id, _, _)| id.clone()).collect::<BTreeSet<_>>();
        anchors.extend(batch::apply(self, &mut files, patches)?);
        let host_count = if let Some(draft) = layout {
            let (order, count) = (draft.order, draft.hosts);
            let positions = order.iter().enumerate()
                .map(|(index, pkg)| (pkg.as_str(), index))
                .collect::<BTreeMap<_, _>>();
            self.retain_layout_sources(&positions, &removed, &mut introductions)?;
            // 初次引入的随附依赖和同时追加的扩展仍按普通变更的先后排列。
            files.sort_by_key(|(_, file)| {
                positions.get(file.module.join(".").as_str()).copied().unwrap_or(order.len())
            });
            if count == 0 || count > order.len() || files.len() < order.len()
                || !files.iter().zip(order).all(|((_, file), pkg)| file.module.join(".") == *pkg)
            {
                return Err("工程清单顺序与变更结果不符".into());
            }
            count
        } else {
            self.hosts()
        };
        let generated = self.relocate_generated(
            &mut files, &removed, &moved, &targets, &mut anchors, &appending,
        )?;
        let expected = layout.map(|draft| draft.bind(&mut files)).transpose()?;
        self.check_remaining(&files, remaining)?;
        let result = Self::checked_with_additions(files, host_count, introductions, &appending, &signed.resigned, &introduced)?;
        for (patch, (host, nodes)) in expected.into_iter().flatten() {
            if !result.position_sites.get(&patch).is_some_and(|(at, node)| *at == host && nodes.contains(node)) {
                return Err(format!("补丁 {} 在原文与候选中选中的位置不一致", key(&patch)));
            }
        }
        self.check_composed_dependencies(&result, &removed, &moved, layout.is_some())?;
        self.check_field_providers(&result, &removed)?;
        let written = |module: &str, node| draft?.written_node(&result, module, node);
        self.check_lexical_bindings(&result, &removed, revision::Pairing::Derived, &written)?;
        self.check_signature_names(&result, &signed, &written)?;
        *uses = revision::confirmed(self.stale_uses(&result, &signed.resigned, &removed, &written)?, &confirms)?;
        revision::unconfirmed(uses)?;
        self.check_signature_targets(&result, &signed.resigned, |id| {
            removed.contains(&id.pkg) || moved.contains(id) || targets.contains_key(id)
        })?;
        self.check_released_names(&result, &withdrawn, &removed)?;
        result.check_anchors(anchors)?;
        self.check_retargets(&result, &moves)?;
        self.check_generated_targets(&result, |id| !removed.contains(&id.pkg) && !moved.contains(id), &targets, &generated)?;
        if self.version == result.version {
            return Err("重复变更".into());
        }
        Ok(result)
    }

    fn check_dependencies(&self, result: &Release, removed: &BTreeSet<String>, moved: &BTreeSet<Id>) -> Check<()> {
        self.check_composed_dependencies(result, removed, moved, false)
    }

    fn check_composed_dependencies(&self, result: &Release, removed: &BTreeSet<String>, moved: &BTreeSet<Id>, project: bool) -> Check<()> {
        self.check_form_bindings(result, removed)?;
        if removed.is_empty() { return Ok(()); }
        // 允许同批修订把旧依赖彻底移走，但不能把残留引用自动交给同名新包。
        for old in self.modules().iter().filter(|m| !removed.contains(&m.pkg)) {
            let Some(now) = result.modules().iter().find(|m| m.pkg == old.pkg) else {
                continue;
            };
            // 成员仍拼作原名，但贡献包可能已经换名，不能只求两份包依赖的交集。
            if let Some(previous) = self.extension_uses.get(&old.pkg)
                && let Some(current) = result.extension_uses.get(&old.pkg)
            {
                for (member, provider) in previous {
                    if removed.contains(provider) && let Some(next) = current.get(member) {
                        return Err(format!("{} 仍依赖已撤销的 {provider}，成员 {} 由 {next} 重新引入", old.pkg, self.member_address(key(member))));
                    }
                }
            }
            let imports = revision::unconfirmed_dependencies(result, now, moved);
            if let Some(name) = revision::dependencies(self, old)
                .intersection(removed)
                .find(|name| imports.contains(*name)
                    && !(project && revision::renamed_imports(self, old, result, now, moved, name)))
            {
                return Err(format!("{} 仍依赖已撤销的 {}", old.pkg, name));
            }
        }
        Ok(())
    }

    fn complete<'a>(&'a self, module: &'a Artifact) -> &'a Artifact {
        self.unpruned.get(&module.pkg).unwrap_or(module)
    }

    fn definitions_by_module(&self) -> impl Iterator<Item = &Artifact> {
        self.modules().iter().map(|module| self.complete(module))
    }

    fn patches(&self) -> impl Iterator<Item = &Patch> {
        self.definitions_by_module().flat_map(|a| &a.patches)
    }

    fn selectors(&self) -> impl Iterator<Item = (&Id, &Anchor)> {
        self.patches().map(|patch| (&patch.id, &patch.target))
    }

    fn folded_nodes(&self, id: &Id) -> impl Iterator<Item = &Node> {
        self.folded_initializers.get(id).into_iter().flat_map(|body| &body.nodes)
    }

    fn nodes(&self, id: &Id) -> Vec<&Node> {
        self.definitions_by_module()
            .flat_map(|m| &m.decls)
            .filter(|d| &d.id == id)
            .flat_map(|d| {
                d.default_nodes
                    .iter()
                    .chain(d.body.iter().flat_map(|b| &b.nodes))
            })
            .chain(self.folded_nodes(id))
            .chain(
                self.patches()
                    .filter(|p| &p.id == id)
                    .flat_map(|p| p.body.iter().flat_map(|b| &b.nodes)),
            )
            .chain(
                self.definitions_by_module()
                    .filter(|m| m.pkg == id.pkg)
                    .flat_map(faux::lineage::fallbacks)
                    .filter(|tree| &tree.decl == id)
                    .flat_map(|tree| &tree.body.nodes),
            )
            .collect()
    }
}
