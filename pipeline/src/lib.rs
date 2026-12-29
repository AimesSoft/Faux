#![forbid(unsafe_code)]
pub mod link;
pub mod compat;
pub mod evolution;
pub mod release;
pub mod program;
pub mod premises;
mod lower;
pub mod resume;
mod stage;
mod composition;
mod ownership;
mod relocate;
use faux::core::{Artifact, Body, Domain, Kind, Node};
use faux_exec::{
    abi::{self, BackendFacts, Change, Fact, Names, SessionPlan},
    ir::Program,
    model::{Place, Root},
    reference::{Event, ExecutionFault, FrameMeter, Session},
};
use link::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// 每次工作的执行上限。装载程序不需要提供入口或调度脚本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionLimits {
    pub budget: u64,
    pub fuel: u64,
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self { budget: budget(), fuel: fuel() }
    }
}

impl From<&Script> for ExecutionLimits {
    fn from(script: &Script) -> Self {
        Self { budget: script.budget, fuel: script.fuel }
    }
}

/// 标准调度器的输入。普通函数也可以直接通过 evolution::Instance 调用。
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub frames: u64,
    #[serde(default)]
    pub call: Option<String>,
    #[serde(default)]
    pub inputs: Vec<Vec<Value>>,
    #[serde(default = "budget")]
    pub budget: u64,
    #[serde(default = "fuel")]
    pub fuel: u64,
    #[serde(default = "depth")]
    pub depth: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Control {
    Retry,
    Snapshot,
    BadLoad,
}
fn budget() -> u64 {
    10000000
}
fn fuel() -> u64 {
    5000000
}
fn depth() -> u64 {
    1024
}

fn semantic_nodes(nodes: &[Node]) -> Value {
    json!(nodes.iter().map(|node| (&node.key, &node.op, &node.ty, &node.access, &node.edges, &node.tick)).collect::<Vec<_>>())
}

fn semantic_body(body: Option<&Body>) -> Value {
    body.map_or(Value::Null, |body| json!([body.root, semantic_nodes(&body.nodes)]))
}
#[derive(Clone, Debug, Default)]
pub struct LoadOptions {
    pub extern_layouts: BTreeMap<String, faux_exec::abi::Layout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultInfo {
    pub kind: String,
    pub frame: u64,
    pub module: String,
    pub function: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub is_mod: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLoc {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultMap {
    pub mods: Vec<String>,
    pub sources: BTreeMap<String, BTreeMap<String, SourceLoc>>,
}

/// 一个源节点降低成几处操作时，锚点在源节点键后面带后缀；报告故障时只用源节点键。
fn source_key(key: &str) -> &str {
    ["$callFn:", "$cursor:", "$target:"].iter().find_map(|mark| key.split_once(mark)).map_or(key, |(source, _)| source)
}

impl FaultMap {
    pub fn resolve_fault_info(&self, fault: &ExecutionFault) -> FaultInfo {
        let kind = if fault.kind == faux_exec::model::Fault::OverlappingInout {
            "Overlap".into()
        } else {
            format!("{:?}", fault.kind)
        };
        let parsed: Result<(String, String, Vec<Value>), _> =
            serde_json::from_str(&fault.site.node);
        let Ok((owner, raw_key, _path)) = parsed else {
            return FaultInfo {
                kind,
                frame: fault.frame,
                module: String::new(),
                function: fault.site.node.clone(),
                file: None,
                line: None,
                col: None,
                is_mod: false,
            };
        };
        let (pkg, name) = owner
            .split_once("::")
            .map_or(("", owner.as_str()), |(pkg, name)| (pkg, name));
        let anchor_key = source_key(&raw_key);
        let (file, line, col) = match self
            .sources
            .get(&owner)
            .and_then(|anchors| anchors.get(anchor_key))
        {
            Some(loc) => (
                (!loc.file.is_empty()).then(|| loc.file.clone()),
                Some(loc.line),
                Some(loc.col),
            ),
            None => (None, None, None),
        };
        FaultInfo {
            kind,
            frame: fault.frame,
            module: pkg.into(),
            function: name.into(),
            file,
            line,
            col,
            is_mod: self.mods.iter().any(|m| m == pkg),
        }
    }
}

pub struct Loaded {
    pub program: Program,
    pub changes: Vec<Change>,
    systems: Vec<String>,
    views: Vec<String>,
    linked: Linked,
    tables: stage::Tables,
    backend: Option<(SessionPlan, BackendFacts)>,
}
pub fn load(artifacts: Vec<Artifact>, script: &Script) -> Check<Loaded> {
    load_modules(artifacts, 1, script)
}
pub fn load_modules(artifacts: Vec<Artifact>, hosts: usize, script: &Script) -> Check<Loaded> {
    load_modules_with_ledger(artifacts, hosts, script, None)
}
pub fn load_modules_isolated(artifacts: Vec<Artifact>, hosts: usize, script: &Script, ledger: &dyn IdentityLedger) -> Check<(Loaded, Vec<(String, String)>)> {
    if hosts == 0 || hosts > artifacts.len() { return Err("本体模块数量不合法".into()); }
    let mut accepted = artifacts[..hosts].to_vec();
    let mut loaded = load_modules_with_ledger(accepted.clone(), hosts, script, Some(ledger))?;
    loaded.program.check()?;
    let mut rejected = vec![];
    for module in artifacts.into_iter().skip(hosts) {
        let name = module.pkg.clone();
        accepted.push(module);
        match load_modules_with_ledger(accepted.clone(), hosts, script, Some(ledger)).and_then(|candidate| {
            candidate.program.check()?;
            Ok(candidate)
        }) {
            Ok(candidate) => loaded = candidate,
            Err(error) => {
                accepted.pop();
                rejected.push((name, error));
            }
        }
    }
    Ok((loaded, rejected))
}
pub fn load_modules_with_ledger(artifacts: Vec<Artifact>, hosts: usize, script: &Script, ledger: Option<&dyn IdentityLedger>) -> Check<Loaded> {
    load_modules_with_options(artifacts, hosts, script, ledger, &LoadOptions::default())
}
pub fn load_modules_with_options(
    artifacts: Vec<Artifact>,
    hosts: usize,
    script: &Script,
    ledger: Option<&dyn IdentityLedger>,
    options: &LoadOptions,
) -> Check<Loaded> {
    load_program(artifacts, hosts, script.into(), ledger, options)
}

/// 装配有序的基础模块与扩展。外部布局、身份账本和执行预算独立于调度方式。
pub fn load_program(
    artifacts: Vec<Artifact>,
    hosts: usize,
    limits: ExecutionLimits,
    ledger: Option<&dyn IdentityLedger>,
    options: &LoadOptions,
) -> Check<Loaded> {
    let mut linked = link_modules(artifacts.clone(), hosts, ledger)?;
    let tables = stage::freeze(&mut linked)?;
    stage::initials(&mut linked, &tables, true)?;
    let pool = lower::config(
        &linked,
        &tables,
        limits.budget,
        limits.fuel,
        &options.extern_layouts,
    )?;
    let mut fallback_uses = BTreeMap::new();
    let program = lower::lower(&linked, &tables, pool, &mut fallback_uses)?;
    let stages = topo(&stage::graph(&linked, Kind::Stage), &BTreeSet::new())?;
    let mut systems = vec![];
    let mut done = BTreeSet::new();
    for stage in std::iter::once(None).chain(stages.into_iter().map(Some)) {
        let group = stage::graph(&linked, Kind::System)
            .into_iter()
            .filter(|(id, _)| linked.decls[id].stage.as_ref().map(key) == stage)
            .collect::<Vec<_>>();
        let ordered = topo(&group, &done)?;
        done.extend(ordered.clone());
        systems.extend(ordered);
    }
    if systems.len() != stage::graph(&linked, Kind::System).len() {
        return Err("系统阶段缺失".into());
    }
    let (views, systems) = systems
        .into_iter()
        .partition(|id| linked.domains[&linked.decls[id].id.pkg] == Domain::View);
    let mut changes = linked.changes.clone();
    let roots = faux::core::patch_roots(&linked.patches)?;
    for id in &linked.order {
        let decl = &linked.decls[id];
        let mut by_anchor = BTreeMap::<_, Vec<_>>::new();
        let mut layers = Vec::new();
        let mut overlay = Vec::new();
        for patch in linked.patches.iter().filter(|patch| key(roots[&patch.id]) == *id) {
            let patch_id = key(&patch.id);
            if patch.target.key != "$entry" && matches!(patch.advice,
                faux::core::Advice::Around | faux::core::Advice::Before | faux::core::Advice::After
                    | faux::core::Advice::Replace | faux::core::Advice::Map
            ) {
                by_anchor.entry((key(&patch.target.decl), &patch.target.key)).or_default().push(patch_id.clone());
            }
            layers.push(patch_id);
            let anchor = if patch.target.decl == decl.id { json!(patch.target.key) } else { json!(patch.target) };
            overlay.push(json!([patch.id, anchor, patch.api, patch.advice, semantic_body(patch.body.as_ref())]));
        }
        let mut causes = layers.iter().cloned().collect::<BTreeSet<_>>();
        // 区域形状已包含实际调用目标，此处保留派发变化与修改来源的对应。
        for choice in &linked.dispatch {
            let owner = &choice.site.decl;
            if roots.get(owner).copied().unwrap_or(owner) == &decl.id {
                causes.insert(key(&choice.implementation));
                overlay.push(json!(["dispatch", choice]));
            }
        }
        for (source, anchor, variant, tag) in fallback_uses.get(id).into_iter().flatten() {
            let member = linked.decls[variant].members.iter().find(|member| &member.name == tag).unwrap();
            let (cause, fallback) = if let Some(tree) = &member.fallback_tree {
                (key(&tree.decl), json!([tree.decl, tree.payload, semantic_body(Some(&tree.body))]))
            } else {
                let artifact = artifacts.iter().find(|artifact| artifact.extensions.iter().any(|extension| {
                    key(&extension.target) == *variant && extension.members.iter().any(|member| &member.name == tag)
                })).ok_or("旧标签回退缺扩展声明")?;
                (extension_source(&artifact.pkg, variant), json!(member.fallback))
            };
            causes.insert(cause);
            overlay.push(json!(["fallback", source, anchor, variant, tag, member.ty, fallback]));
        }
        if !overlay.is_empty() && decl.kind != Kind::Constant {
            let defaults = semantic_nodes(&decl.default_nodes);
            let body = semantic_body(decl.body.as_ref());
            changes.push(Change {
                key: Fact::Body(id.clone()),
                before: json!([defaults, body, []]).to_string(),
                after: json!([defaults, body, overlay]).to_string(),
                patch: causes.into_iter().collect::<Vec<_>>().join(","),
            });
        }
        if !layers.is_empty() {
            changes.push(Change {
                key: Fact::Layers(id.clone()),
                before: "[]".into(),
                after: json!(layers).to_string(),
                patch: layers.join(","),
            })
        }
        for ((owner, anchor), layers) in by_anchor {
            changes.push(Change {
                key: Fact::Layers(format!("{owner}/{anchor}")),
                before: "[]".into(),
                after: json!(layers).to_string(),
                patch: layers.join(","),
            });
        }
    }
    Ok(Loaded {
        program,
        changes,
        systems,
        views,
        linked,
        tables,
        backend: None,
    })
}
impl Loaded {
    pub fn schemas(&self) -> Names<String> {
        self.program
            .regions
            .iter()
            .map(|(name, region)| (name.clone(), resume::region_schema(region)))
            .collect()
    }

    pub fn folded_sites(&self) -> BTreeMap<faux_exec::ir::Site, Fact> {
        premises::folded_sites(self)
    }

    pub fn premises(&self, shapes: Option<&Names<String>>) -> Check<Names<Vec<abi::Premise>>> {
        premises::for_loaded(self, shapes)
    }

    /// 本会话程序上各区域某一种版本的前提，带来历；期望值取本会话的事实。
    pub fn version_premises(
        &self,
        flavor: premises::Flavor,
    ) -> Check<Names<Vec<premises::Sourced>>> {
        premises::versions_for_loaded(self, flavor)
    }

    pub fn derived_backend_facts(
        &self,
        versions: &Names<abi::Version>,
    ) -> BTreeMap<Fact, abi::Id> {
        premises::backend_values(self, versions)
    }

    pub fn systems(&self) -> &[String] {
        &self.systems
    }

    pub fn views(&self) -> &[String] {
        &self.views
    }

    pub fn mods(&self) -> Vec<String> {
        self.linked.mods.clone()
    }

    /// 按装载后的声明转换资源、组件或事件，供外壳与参考执行器共用快照格式。
    pub fn dump_value(&self, id: &str, value: &Value) -> Check<Value> {
        let decl = self.linked.decls.get(id).ok_or("快照缺少声明")?;
        lower::transform(&self.linked, &self.tables, &decl.api.result, value, Some(self.program.config.keys()))
    }

    /// 注册表在数据阶段结束时冻结；含生成器和扩展产生的条目。
    pub fn dump_registries(&self) -> Check<serde_json::Map<String, Value>> {
        self.tables.iter().filter(|(id, _)| {
            let decl = &self.linked.decls[*id];
            let faux::core::Ty::Named { id: entry } = &decl.api.result else { return true };
            let Some(record) = self.linked.decls.get(&key(entry)) else { return true };
            !faux::library::scheduled_registry(decl, record)
        }).map(|(id, rows)| {
            let decl = &self.linked.decls[id];
            let object = rows.iter().map(|(name, value)| {
                let value = lower::transform(
                    &self.linked, &self.tables, &decl.api.result, value, None,
                )?;
                Ok((name.clone(), self.dump_value(id, &value)?))
            }).collect::<Check<serde_json::Map<_, _>>>()?;
            Ok((decl.id.name.clone(), Value::Object(object)))
        }).collect()
    }

    fn lookup_source(&self, owner: &str, anchor_key: &str) -> Option<&faux::core::Source> {
        fn find_in_body<'a>(body: &'a Body, anchor_key: &str) -> Option<&'a faux::core::Source> {
            body.nodes
                .iter()
                .find(|node| node.key == anchor_key)
                .or_else(|| {
                    body.nodes
                        .iter()
                        .find(|node| node.key == body.root)
                        .or_else(|| body.nodes.first())
                })
                .map(|node| &node.site)
        }
        if let Some(decl) = self.linked.decls.get(owner) {
            decl.body
                .as_ref()
                .and_then(|body| body.nodes.iter().find(|node| node.key == anchor_key))
                .or_else(|| {
                    decl.default_nodes
                        .iter()
                        .find(|node| node.key == anchor_key)
                })
                .map(|node| &node.site)
                .or_else(|| decl.body.as_ref().and_then(|b| find_in_body(b, anchor_key)))
        } else if let Some(patch) = self.linked.patches.iter().find(|p| key(&p.id) == owner) {
            patch.body.as_ref().and_then(|b| find_in_body(b, anchor_key))
        } else {
            self.linked
                .decls
                .values()
                .flat_map(|decl| &decl.members)
                .filter_map(|member| member.fallback_tree.as_ref())
                .find(|tree| key(&tree.decl) == owner)
                .and_then(|tree| find_in_body(&tree.body, anchor_key))
        }
    }

    pub fn fault_map(&self) -> FaultMap {
        let mut sources: BTreeMap<String, BTreeMap<String, SourceLoc>> = BTreeMap::new();
        for region in self.program.regions.values() {
            for step in &region.steps {
                let Ok((owner, raw_key, _path)) =
                    serde_json::from_str::<(String, String, Vec<Value>)>(&step.site.node)
                else {
                    continue;
                };
                let anchor_key = source_key(&raw_key);
                if sources
                    .get(&owner)
                    .is_some_and(|anchors| anchors.contains_key(anchor_key))
                {
                    continue;
                }
                if let Some(site) = self.lookup_source(&owner, anchor_key)
                    && let (Ok(line), Ok(col)) =
                        (u32::try_from(site.line), u32::try_from(site.column))
                {
                    sources.entry(owner).or_default().insert(
                        anchor_key.to_owned(),
                        SourceLoc {
                            file: site.file.clone(),
                            line,
                            col,
                        },
                    );
                }
            }
        }
        FaultMap {
            mods: self.linked.mods.clone(),
            sources,
        }
    }

    pub fn unit_enums(&self) -> BTreeMap<String, Vec<String>> {
        self.linked
            .decls
            .iter()
            .filter(|(_, decl)| {
                decl.kind == Kind::Variant
                    && decl.members.iter().all(|member| {
                        matches!(&member.ty, faux::core::Ty::Prim { name } if name == "unit")
                    })
            })
            .map(|(name, decl)| {
                (
                    name.clone(),
                    decl.members.iter().map(|member| member.name.clone()).collect(),
                )
            })
            .collect()
    }

    pub fn resolve_fault_info(&self, fault: &ExecutionFault) -> FaultInfo {
        let kind = if fault.kind == faux_exec::model::Fault::OverlappingInout {
            "Overlap".into()
        } else {
            format!("{:?}", fault.kind)
        };
        let parsed: Result<(String, String, Vec<Value>), _> =
            serde_json::from_str(&fault.site.node);
        let Ok((owner, raw_key, _path)) = parsed else {
            return FaultInfo {
                kind,
                frame: fault.frame,
                module: String::new(),
                function: fault.site.node.clone(),
                file: None,
                line: None,
                col: None,
                is_mod: false,
            };
        };
        let (pkg, name) = owner
            .split_once("::")
            .map_or(("", owner.as_str()), |(pkg, name)| (pkg, name));
        let anchor_key = source_key(&raw_key);
        let (file, line, col) = match self.lookup_source(&owner, anchor_key) {
            Some(site) => (
                (!site.file.is_empty()).then(|| site.file.clone()),
                u32::try_from(site.line).ok(),
                u32::try_from(site.column).ok(),
            ),
            None => (None, None, None),
        };
        FaultInfo {
            kind,
            frame: fault.frame,
            module: pkg.into(),
            function: name.into(),
            file,
            line,
            col,
            is_mod: self.linked.mods.iter().any(|m| m == pkg),
        }
    }

    pub fn backend_plan(&self) -> Option<&SessionPlan> {
        self.backend.as_ref().map(|(plan, _)| plan)
    }

    pub fn published_backend(&self) -> Option<(&SessionPlan, &BackendFacts)> {
        self.backend.as_ref().map(|(plan, facts)| (plan, facts))
    }

    pub fn publish_backend(&mut self, plan: SessionPlan, shapes: &Names<abi::AbiShape>, handlers: &Names<String>,
        semantic: &BTreeMap<Fact, String>, versions: &Names<abi::Version>, cause: &str) -> Check<()> {
        if self.program.config.session != plan.session { return Err("入口计划不属于已装载会话".into()); }
        let mut current = BackendFacts::freeze(shapes, handlers, &plan)?;
        current.extend(self.derived_backend_facts(versions));
        if semantic.keys().any(backend_fact) {
            return Err("后端事实只能取自冻结的布局、处理器、入口和会话结构".into());
        }
        for (_, binding) in &plan.entries {
            if let abi::Binding::CheckedCode(region) = binding && !self.program.regions.contains_key(region) {
                return Err(format!("解释入口没有已校验区域：{region}"));
            }
        }
        let mut facts = semantic.clone();
        facts.extend(current.values().clone());
        plan.check(&facts, versions)?;
        let empty = BackendFacts::default();
        let previous = self.backend.as_ref().map_or(&empty, |(_, facts)| facts);
        self.changes.extend(current.changes_from(previous, cause));
        self.backend = Some((plan, current));
        Ok(())
    }

    pub fn record_backend_changes(&mut self, previous: &faux_exec::abi::BackendFacts, current: &faux_exec::abi::BackendFacts, cause: &str) {
        self.changes.extend(current.changes_from(previous, cause));
    }

    fn fault(&self, failure: ExecutionFault) -> Check<Value> {
        let ExecutionFault {
            kind,
            frame,
            segment,
            site,
        } = failure;
        let (owner, key, mut path): (String, String, Vec<Value>) =
            serde_json::from_str(&site.node).map_err(|_| "源节点身份格式错误")?;
        if path.first().is_some_and(|step| step.get("defaultCopy").is_some()) { path.remove(0); }
        let (pkg, name) = owner.split_once("::").ok_or("源节点缺声明身份")?;
        let decl = self.linked.decls.get(&owner).map(|decl| decl.id.clone()).unwrap_or_else(|| faux::core::Id::named(pkg.into(), name.into()));
        let key = source_key(&key);
        let label = if kind == faux_exec::model::Fault::OverlappingInout {
            "Overlap".into()
        } else {
            format!("{kind:?}")
        };
        Ok(
            json!({"kind":label,"frame":frame,"segment":segment,"semanticSite":{"decl":decl,"key":key,"path":path,"operation":site.ordinal},"module":pkg,"function":name,"isMod":self.linked.mods.iter().any(|m|m==pkg)}),
        )
    }
    pub fn run(&mut self, script: &Script, output: impl FnMut(Value)) -> Check<()> {
        self.run_control(script, &[], output)
    }

    /// 跑完脚本，返回执行形操作计数。
    ///
    /// 直接复用 [`Loaded::run`] 这条执行路径（同一份 `Session`、脚本输入、视图段、续体
    /// 保存），只把计数开关打开、帧快照丢弃，所以计数与真实执行同源，不会因为两条驱动
    /// 各自演化而对不上。
    ///
    /// 一次运行里帧故障不中断脚本（`run` 把它记进快照），所以故障脚本也能取到计数。
    #[cfg(feature = "count")]
    pub fn count_operations(&mut self, script: &Script) -> Check<faux_exec::count::Counts> {
        faux_exec::count::start();
        let result = self.run(script, |_| {});
        // 无论成败都把计数取出来关掉开关，免得影响同一进程里的下一次运行。
        let counts = faux_exec::count::take();
        result?;
        Ok(counts)
    }

    /// 稳态计数：同一份脚本跑 `frames` 帧和 `2 * frames` 帧各一次，逐项相减。
    ///
    /// 开局的固定开销（`call` 入口、数据阶段）在两次运行里完全相同，相减就消掉了；差值
    /// 恰好是后 `frames` 帧的计数，也就是稳态每帧的计数。这样驱动不必给开局单独开一段
    /// 计数，也不会因为开局大小不同而污染每帧数。
    #[cfg(feature = "count")]
    pub fn count_steady_operations(
        &mut self,
        script: &Script,
    ) -> Check<faux_exec::count::Counts> {
        let mut inputs = script.inputs.clone();
        let frames = script.frames as usize;
        if !inputs.is_empty() {
            if inputs.len() < frames {
                inputs.resize(frames, Vec::new());
            } else {
                inputs.truncate(frames);
            }
            let second_half = inputs.clone();
            inputs.extend(second_half);
        }
        let longer = Script {
            frames: script.frames * 2,
            call: script.call.clone(),
            inputs,
            budget: script.budget,
            fuel: script.fuel,
            depth: script.depth,
        };
        let warm = self.count_operations(script)?;
        let full = self.count_operations(&longer)?;
        Ok(full.minus(&warm))
    }
    pub fn run_control(
        &mut self,
        script: &Script,
        controls: &[Control],
        mut output: impl FnMut(Value),
    ) -> Check<()> {
        let mut session = Session::new(&self.program)?;
        let fresh_meter = || FrameMeter {
            budget: script.budget,
            fuel: script.fuel,
        };
        if let Some(call) = &script.call {
            let (module, name) = call.rsplit_once('.').ok_or("开局函数缺模块名")?;
            if let Err(failure) =
                session.root(&format!("{module}::{name}"), 0, false, fresh_meter())?
            {
                return Err(format!("开局调用失败：{}", self.fault(failure)?));
            }
        }
        let mut view_errors = vec![];
        let mut fault = Value::Null;
        let registries = self.dump_registries()?;
        let mut controls = controls.iter();
        let mut initial = true;
        let mut attempt = session.frame < script.frames;
        let save = |task: &_| resume::Saved::capture(task, &self.program)?.encode();
        let mut suspended = session.save_suspended(save)?;
        loop {
            if attempt {
                let queue = suspended.iter().map(|bytes| {
                    resume::Saved::decode(bytes)?.restore(&self.program)
                }).collect::<Check<_>>()?;
                session.restore_suspended(queue)?;
                fault = Value::Null;
                let inputs = script
                    .inputs
                    .get(session.frame as usize)
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        let name = item.get("type")?.as_str()?;
                        let data = item.get("data")?;
                        let (layout, decl) = self
                            .linked
                            .decls
                            .iter()
                            .find(|(id, decl)| id.as_str() == name || decl.id.name == name)?;
                        let value = lower::transform(
                            &self.linked,
                            &self.tables,
                            &decl.api.result,
                            data,
                            None,
                        )
                        .ok()?;
                        Some(Event {
                            layout: layout.clone(),
                            value,
                        })
                    })
                    .collect();
                match session.step(&self.systems, inputs, fresh_meter())? {
                    Err(failure) => fault = self.fault(failure)?,
                    Ok(segments) => {
                        view_errors.clear();
                        let mut view = session.clone();
                        view.frame -= 1;
                        for (index, id) in self.views.iter().enumerate() {
                            if let Err(error) =
                                view.root(id, segments + index as u64, true, fresh_meter())?
                            {
                                view_errors.push(self.fault(error)?);
                            }
                        }
                        session.output = view.output;
                        session.overlay = view.overlay;
                        session.host_requests = view.host_requests;
                    }
                }
                suspended = session.save_suspended(save)?;
            }
            let mut resources = serde_json::Map::new();
            for (id, d) in &self.linked.decls {
                if d.kind == Kind::Resource && d.generics.is_empty() {
                    resources.insert(
                        d.id.name.clone(),
                        lower::transform(
                            &self.linked,
                            &self.tables,
                            &d.api.result,
                            &session
                                .world
                                .read(&Place {
                                    root: Root::Resource(id.clone()),
                                    path: vec![],
                                })
                                .map_err(|_| "资源根失效")?,
                            Some(self.program.config.keys()),
                        )?,
                    );
                }
            }
            let events = session.events.iter().map(|event| {
                let decl = self.linked.decls.get(&event.layout).ok_or("事件缺声明")?;
                Ok(json!({"type":decl.id.name,"data":lower::transform(&self.linked,&self.tables,&decl.api.result,&event.value,Some(self.program.config.keys()))?}))
            }).collect::<Check<Vec<_>>>()?;
            let entities = session
                .world
                .entity_snapshot()
                .into_iter()
                .map(|(entity, components)| {
                    let mut fields = serde_json::Map::from_iter([("id".into(), json!(entity))]);
                    for (component, value) in components {
                        let decl = &self.linked.decls[&component];
                        fields.insert(
                            decl.id.name.clone(),
                            lower::transform(
                                &self.linked,
                                &self.tables,
                                &decl.api.result,
                                &value,
                                Some(self.program.config.keys()),
                            )?,
                        );
                    }
                    Ok(Value::Object(fields))
                })
                .collect::<Check<Vec<_>>>()?;
            // 内部链接名使用 ::，导出快照与源码运行器都用点分全名。
            let mut overlay = session.overlay.clone();
            for request in &mut overlay {
                if let Some(name) = request["call"].as_str() {
                    request["call"] = Value::String(name.replace("::", "."));
                }
            }
            output(
                json!({"frame":session.frame,"fault":fault,"resources":resources,"registries":registries,"entities":entities,"events":events,"overlay":overlay,"viewErrors":view_errors,"output":session.output,"log":session.log,"tasks":suspended.len(),"mods":self.linked.mods}),
            );
            if initial && session.frame < script.frames && fault.is_null() {
                continue;
            }
            initial = false;
            loop {
                match controls.next() {
                    Some(Control::BadLoad) => {
                        if load_modules(vec![], 1, script).is_ok() {
                            return Err("无效的新程序未遭拒绝".into());
                        }
                    }
                    Some(Control::Retry) => {
                        attempt = !fault.is_null();
                        break;
                    }
                    Some(Control::Snapshot) => {
                        attempt = false;
                        break;
                    }
                    None => return Ok(()),
                }
            }
        }
    }
}

/// 新事实与 ABI、处理器和直接边一样，由后端从会话结构冻结而不是语义织入表提供。
pub fn backend_fact(fact: &Fact) -> bool {
    matches!(
        fact,
        Fact::Abi(_)
            | Fact::Handler(_)
            | Fact::Direct(_)
            | Fact::Region(_)
            | Fact::Shape(_)
            | Fact::Offset(_, _)
            | Fact::Whole(_)
            | Fact::Closed(_)
            | Fact::Callee(_)
    )
}
