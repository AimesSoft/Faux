use super::*;
use faux_exec::{abi::{Binding, Domain, EntryKind, Meter, SessionPlan}, ir::PlaceProjection};
use faux_vm::{
    Code, Failure, MixedArgument, MixedEffect, MixedEntry, MixedNative, MixedNativeContext, MixedNativeOutcome,
    MixedNativeResult, MixedNativeWords, MixedQuery, MixedRegionContext, MixedSession, MixedVmOutcome, MixedWords,
};
use std::{cell::OnceCell, rc::Rc};

/// 把镜像接到快速 VM 的冻结模拟入口表；帧调度由宿主负责。
pub struct MixedTable<'a> {
    pub program: &'a Program,
    pub image: &'a Image,
    pub library: Rc<Library>,
    pub sites: Rc<[Site]>,
}

enum Operand {
    Word(Layout),
    Composite(String),
    Place,
}

impl Operand {
    fn link(program: &Program, ty: &Ty) -> Result<Self, String> {
        match ty {
            Ty::Value(id)
                if matches!(
                    program.config.layouts[id],
                    Layout::I32
                        | Layout::I64
                        | Layout::Number(_)
                        | Layout::Bool
                        | Layout::Entity
                        | Layout::RegistryId(_)
                        | Layout::Snapshot
                ) =>
            {
                Ok(Self::Word(program.config.layouts[id].clone()))
            }
            Ty::Value(id) if supported(&program.config.layouts, id, &mut BTreeSet::new()) => {
                Ok(Self::Composite(id.clone()))
            }
            Ty::Inout(_) | Ty::ReadOnly(_) => Ok(Self::Place),
            _ => Err(format!("混合字槽桥不支持参数 {ty:?}")),
        }
    }

    fn decode(&self, word: u64, call: &Call<'_, '_, '_>) -> MixedArgument {
        match self {
            Self::Word(Layout::RegistryId(_)) => MixedArgument::Value(json!(
                call.context
                    .runtime_ids()
                    .entries
                    .identity(word as u32)
                    .unwrap()
            )),
            Self::Word(layout) => MixedArgument::Value(decode_word(layout, word)),
            Self::Composite(layout) => {
                MixedArgument::Value(call.codec().decode(layout, &call.values[word as usize]))
            }
            Self::Place => MixedArgument::Place(call.places[word as usize].clone()),
        }
    }
}

pub(crate) fn encode_word(layout: &Layout, value: &Value) -> u64 {
    if *layout == Layout::Bool {
        return value.as_bool().unwrap().into();
    }
    let word = value
        .as_u64()
        .unwrap_or_else(|| value.as_i64().unwrap() as u64);
    // 整数按规范字编码：有符号符号扩展，无符号零扩展。
    match numeric(layout) {
        Some(Num::Int(bits, signed, _)) => canonical_word(bits as u8, signed, word),
        _ => word,
    }
}

fn decode_word(layout: &Layout, word: u64) -> Value {
    if *layout == Layout::Bool {
        return json!(word != 0);
    }
    match numeric(layout) {
        Some(Num::Int(bits, true, _)) => json!(((word << (64 - bits)) as i64) >> (64 - bits)),
        Some(Num::Fix) => json!(word as i64),
        _ => json!(word),
    }
}

fn bridge_fault(fault: Fault) -> u32 {
    match fault {
        Fault::InvalidLocation => 5,
        Fault::AlreadyInstalled => 6,
        Fault::Overflow => 1,
        _ => unreachable!("共享世界返回了非结构故障：{fault:?}"),
    }
}

enum StepPlan {
    Inline,
    Yield,
    Constant(u64),
    /// 执行形常量：标量按字放，聚合值与注册表条目平铺成值堆句柄。布局名用于取会话布局。
    Const { layout: String, value: Value },
    Resource(u32),
    OpenQuery { required: Vec<String>, without: Vec<String>, pairs: bool },
    AdvanceEntity,
    AdvanceQuery(Vec<QueryOutput>, usize),
    Row,
    Equal(Operand, bool),
    PackSum(u32, Operand),
    IsCase(u32),
    Spawn,
    Destroy,
    Attach(String, Operand, Option<u64>),
    Detach(String, Option<u64>),
    OpenFrozen(Vec<rt::Value>),
    AdvanceFrozen(Option<Operand>),
    OpenArray,
    AdvanceArray,
    ProbeIndex(Layout),
    ProbeKey(MapKey),
    MapKeys(String),
    KeyPlace(MapKey),
    ProbePlace(ProbeStep),
    Array(Builtin, Option<Operand>),
    MapRemove(MapKey),
    Emit(String, Operand),
    Events(String, String),
    OpenInputs(String),
    AdvanceInput(Option<Operand>),
    Host(Builtin, Vec<Operand>, String),
    ExternCall {
        name: String,
        params: std::sync::Arc<[String]>,
        args: Vec<Operand>,
        dst_layout: String,
        result: Operand,
        is_unit: bool,
    },
    TakeLocal(String, Operand),
    Snapshot,
    EntityComponent(String, bool, Option<u64>),
    TryRead,
    Adjust(Layout, Layout, Box<[Option<faux_exec::number::Coefficient>; 4]>,
        Vec<faux_exec::number::Adjustment<faux_exec::number::Coefficient>>),
    ProbeComponent(String),
    Field {
        id: u32,
        result: Option<Operand>,
    },
    Case(u32),
    Index(Layout),
    Key(MapKey),
    RegistryLookup {
        rows: BTreeMap<rt::Id, rt::Value>,
        result: Operand,
    },
    Local {
        layout: String,
        input: Operand,
    },
    PackRecord(Vec<(u32, Operand)>),
    Read(Operand),
    Write(Operand),
    Edit(ContainerEdit),
    Queue { name: String, args: Vec<Operand>, delayed: bool },
    Call {
        name: String,
        args: Vec<Operand>,
        result: Operand,
        next: bool,
    },
}

enum ProbeStep {
    Here,
    Field(u32),
    Case(u32),
    Index(Layout),
    Key(MapKey),
}

enum QueryOutput {
    Entity(usize),
    Required(usize, usize),
    Optional(usize, String),
}

enum ContainerEdit {
    Put(MapKey, Operand),
    Remove(MapKey),
    Insert(Layout, Operand),
    Erase(Layout),
    Sort,
    Clear,
}

enum MapKey {
    Int,
    Registry,
    /// 其余布局的键按键值编码：值在桥上怎样承载，和它的布局。
    Encoded(Operand, String),
}

impl MapKey {
    fn link(ty: &str, layouts: &Names<Layout>, operand: Operand) -> Self {
        match &layouts[ty] {
            Layout::I32 => Self::Int,
            Layout::RegistryId(_) => Self::Registry,
            _ => Self::Encoded(operand, ty.into()),
        }
    }

    fn decode(&self, call: &Call<'_, '_, '_>, word: u64) -> rt::Key {
        match self {
            Self::Int => rt::Key::Int(word as i32),
            Self::Registry => rt::Key::registry(word as u32),
            Self::Encoded(operand, ty) => call.codec().key(ty, &call.read_value(operand, word)),
        }
    }
}

/// 会话的布局表和和型的分支次序，读写值和表键都要用。
struct Shapes {
    names: Names<Layout>,
    order: Names<Vec<String>>,
}

impl std::ops::Deref for Shapes {
    type Target = Names<Layout>;
    fn deref(&self) -> &Self::Target { &self.names }
}

impl Shapes {
    fn new(program: &Program) -> Self {
        Self { names: program.config.layouts.clone(), order: program.config.order.clone() }
    }

    fn codec<'a>(&'a self, ids: &'a rt::RuntimeIds) -> Codec<'a, &'a rt::RuntimeIds> {
        Codec { layouts: &self.names, keys: Keys::new(&self.names, &self.order), ids }
    }
}

fn index(layout: &Layout, word: u64) -> Option<i32> {
    decode_word(layout, word)
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
}

struct Linked {
    entry: Entry,
    saved: Option<ResumeLayout>,
    params: Vec<Operand>,
    result: Operand,
    layouts: Rc<Shapes>,
    steps: Vec<StepPlan>,
    callees: OnceCell<Vec<Option<MixedEntry>>>,
    jit: faux_vm::count::JitEntry,
    machine_edges: Vec<Option<(Option<bool>, faux_vm::count::Bridge)>>,
    fields: OnceCell<Rc<RegionFields>>,
    sites: Rc<[Site]>,
    jit_sites: Option<std::sync::Arc<[Site]>>,
    step_sites: Vec<Site>,
    /// 本函数自己的冻结入口；原生调用者经 `_hosted` 桩直接调本函数时，回退沿它进入。
    itself: OnceCell<MixedEntry>,
    /// 本函数的区域入口（本会话挑中时才有）。
    hosted: OnceCell<Option<Rc<SharedHosted>>>,
    _library: Rc<Library>,
}

type FieldPath = (rt::Id, Vec<rt::Id>);

struct RegionFields {
    spans: BTreeMap<FieldPath, rt::FieldSpan>,
    load: rt::RegionEntry,
    store: rt::RegionEntry,
    pairs: super::super::region::PairFields,
    distances: Names<Distance>,
}

struct Distance {
    entry: rt::RegionEntry,
    meters: [bool; 2],
    abs: [Site; 2],
}

impl Distance {
    fn link(program: &Program, name: &str, region: &Region, plan: &SessionPlan, library: &Library) -> Result<Option<Self>, String> {
        if distance_shape(program, region).is_none() { return Ok(None) }
        let binding = |meter| plan.entries.iter().find(|(key, _)| key.region == name
            && key.domain == Domain::Sim && key.kind == EntryKind::Call && key.meter == meter).map(|(_, binding)| binding);
        let base = binding(Meter::Base);
        // Signed 与 Bridge 都可能来自活跃的 JIT 批次。只有目标仍为 AOT 才能将调用
        // 融合进同一镜像的字段读取，否则调用者要经过本版已链接的入口。
        let aot = |binding: Option<&Binding>| {
            let Some(Binding::Signed(symbol) | Binding::Bridge(symbol)) = binding else { return false };
            !matches!(&library.0, Symbols::Overlay(_, machines) if machines.contains_key(symbol))
        };
        let meters = [aot(base), aot(binding(Meter::Inherited).or(base))];
        if !meters.into_iter().any(|enabled| enabled) { return Ok(None) }
        Ok(Some(Self {
            entry: unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntry>(library.symbol("n6_region_distance")?) },
            meters,
            abs: [9, 17].map(|pc| {
                let mut site = region.steps[pc].site.clone();
                site.ordinal += 1;
                site
            }),
        }))
    }
}

impl RegionFields {
    fn link(
        program: &Program,
        session: &MixedSession<'_>,
        library: &Library,
        plan: &SessionPlan,
    ) -> Result<Self, String> {
        fn flat(layout: &str, layouts: &Names<Layout>) -> bool {
            match &layouts[layout] {
                Layout::Record(fields) => fields.values().all(|child| flat(child, layouts)),
                leaf => scalar(leaf),
            }
        }
        fn paths(
            layout: &str,
            layouts: &Names<Layout>,
            ids: &rt::DenseIds,
            path: &mut Vec<rt::Id>,
            visit: &mut impl FnMut(&[rt::Id]) -> Result<(), String>,
        ) -> Result<(), String> {
            if let Layout::Record(fields) = &layouts[layout] {
                for (field, child) in fields {
                    path.push(
                        ids.resolve(field)
                            .ok_or_else(|| format!("未链接字段：{field}"))?,
                    );
                    paths(child, layouts, ids, path, visit)?;
                    path.pop();
                }
            } else {
                visit(path)?;
            }
            Ok(())
        }

        let ids = session.runtime_ids();
        let layouts = &program.config.layouts;
        let mut spans = BTreeMap::new();
        for (name, layout) in &program.config.components {
            if !flat(layout, layouts) {
                continue;
            }
            let component = ids
                .components
                .resolve(name)
                .ok_or_else(|| format!("未链接组件：{name}"))?;
            paths(layout, layouts, &ids.fields, &mut vec![], &mut |path| {
                let span = session
                    .link_field_span(component, path)
                    .map_err(|_| format!("区域字段布局不符：{name} {path:?}"))?;
                if span.width() != 1 {
                    return Err(format!("区域字段不是单字：{name} {path:?}"));
                }
                spans.insert((component, path.into()), span);
                Ok(())
            })?;
        }
        let mut distances = Names::new();
        for (name, region) in &program.regions {
            if let Some(distance) = Distance::link(program, name, region, plan, library)? {
                distances.insert(name.clone(), distance);
            }
        }
        Ok(Self {
            spans,
            load: unsafe {
                std::mem::transmute::<*mut c_void, rt::RegionEntry>(
                    library.symbol("n6_region_load")?,
                )
            },
            store: unsafe {
                std::mem::transmute::<*mut c_void, rt::RegionEntry>(
                    library.symbol("n6_region_store")?,
                )
            },
            pairs: super::super::region::PairFields::link(program, ids,
                unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntry>(library.symbol("n6_region_read4")?) },
                |component, path| session.link_field_span(component, path)),
            distances,
        })
    }
}

impl MixedTable<'_> {
    /// # Safety
    /// 库必须是 `lower_table` 生成的镜像；签版索引、操作序号和位点表必须对应。
    pub unsafe fn session<'code>(
        &self,
        code: &'code Code,
        plan: &SessionPlan,
    ) -> Result<MixedSession<'code>, String> {
        let names: BTreeMap<_, _> = self
            .image
            .symbols
            .iter()
            .map(|(name, index)| (format!("region{index}"), (name, *index)))
            .collect();
        for (key, binding) in &plan.entries {
            if matches!(key.kind, EntryKind::Call | EntryKind::Root | EntryKind::QueuedAction)
                && let Binding::Signed(symbol) | Binding::Bridge(symbol) = binding
                && !names
                    .get(symbol)
                    .is_some_and(|(name, _)| **name == key.region)
            {
                return Err(format!("原生符号 {symbol} 不属于区域 {}", key.region));
            }
        }
        let sleeping = sleepers(self.program);
        let mut entries = BTreeMap::<String, Rc<Linked>>::new();
        let dispatch = Rc::new(OnceCell::<BTreeMap<usize, Rc<Linked>>>::new());
        let layouts = Rc::new(Shapes::new(self.program));
        let shared = self.image.shared.as_ref();
        // 区域代码按本体编号编成；会话编号表的本体段不一致时整份回退原生桥，不重新生成代码。
        let mut keeps = None;
        let mut hosted = BTreeMap::<String, Rc<SharedHosted>>::new();
        let hosted_session = Rc::new(OnceCell::new());
        let mut hosted_indices = Vec::new();
        let mut link_error = None;
        let session = code
            .mixed_session_with_words(plan, |binding, ids| {
                let (Binding::Signed(symbol) | Binding::Bridge(symbol)) = binding else {
                    unreachable!("解释入口不需要解析原生符号")
                };
                let linked = if let Some(linked) = entries.get(symbol) {
                    linked.clone()
                } else {
                    match names
                        .get(symbol)
                        .ok_or_else(|| format!("读表镜像缺符号：{symbol}"))
                        .and_then(|(name, index)| {
                            self.link(name, *index, ids, layouts.clone(), &sleeping)
                        }) {
                        Ok(linked) => {
                            let linked = Rc::new(linked);
                            entries.insert(symbol.clone(), linked.clone());
                            linked
                        }
                        Err(error) => {
                            link_error = Some(error);
                            return None;
                        }
                    }
                };
                let dispatch = dispatch.clone();
                // 挑中的函数走区域入口；实体编号与世界出生号不一致的那次调用回退原生桥。
                let usable = shared.filter(|shared| *keeps.get_or_insert_with(|| {
                    let keeps = ids.keeps(&shared.base);
                    if !keeps && !shared.enabled.is_empty() {
                        eprintln!("会话编号表的本体段与镜像记录的不一致，区域入口整份回退原生桥");
                    }
                    keeps
                }));
                let region = usable
                    .and_then(|shared| names.get(symbol).and_then(|(name, _)| shared.enabled.get(name.as_str())))
                    .map(|&image_index| {
                        hosted.entry(symbol.clone()).or_insert_with(|| {
                            let index = hosted_indices.len();
                            hosted_indices.push(image_index);
                            let lowering = &self.image.hosted[image_index];
                            let compact = lowering.param_words <= STACK_PARAMS && lowering.result_words <= STACK_RESULTS
                                && lowering.buffers.is_empty() && lowering.inputs.is_none();
                            Rc::new(SharedHosted { index, compact, layouts: layouts.clone(), session: hosted_session.clone() })
                        }).clone()
                    });
                let words = region.clone().filter(|_| !linked.params.iter().any(|p| matches!(p, Operand::Place))).map(|region| {
                    let entry: MixedNativeWords = Rc::new(move |context, window| region.invoke_words(context, window));
                    entry
                });
                let callback: MixedNative = match region {
                    Some(region) => Rc::new(move |context, args| region.invoke(context, args, &linked, &dispatch)),
                    None => Rc::new(move |context, args| linked.invoke(context, Window::Fresh(args), &dispatch)),
                };
                Some((callback, words))
            })
            .map_err(|error| link_error.unwrap_or(error))?;
        // 区域内调用的被调者经入口槽进入，VM 不一定解析到它们；没选上区域版的由解释器执行。
        let mut cursor = 0;
        while let Some(&image_index) = hosted_indices.get(cursor) {
            cursor += 1;
            for callee in &self.image.hosted[image_index].calls {
                let Some(&callee) = shared.unwrap().enabled.get(callee) else { continue };
                if self.image.hosted[callee].inputs.is_some() { continue; }
                if !hosted_indices.contains(&callee) { hosted_indices.push(callee); }
            }
        }
        if !hosted_indices.is_empty() {
            let linked = HostedSession::link(session.native_world(), self.image, hosted_indices, &self.library,
                self.program, session.runtime_ids(), Some(&|name| session.link_code(name)))?;
            assert!(hosted_session.set(linked).is_ok());
        }
        if entries.is_empty() {
            return Ok(session);
        }
        let fields = Rc::new(RegionFields::link(self.program, &session, &self.library, plan)?);
        for (symbol, entry) in &entries {
            assert!(entry.fields.set(fields.clone()).is_ok());
            assert!(entry.itself.set(session.link(names[symbol].0)?).is_ok());
            assert!(entry.hosted.set(hosted.get(symbol).cloned()).is_ok());
            let callees = entry
                .steps
                .iter()
                .map(|step| match step {
                    StepPlan::Call { name, .. } | StepPlan::Queue { name, .. } => session.link(name).map(Some),
                    _ => Ok(None),
                })
                .collect::<Result<_, _>>()?;
            assert!(entry.callees.set(callees).is_ok());
        }
        assert!(dispatch.set(entries.into_iter().map(|(symbol, linked)| (names[&symbol].1, linked)).collect()).is_ok());
        Ok(session)
    }

    fn link(
        &self,
        name: &str,
        index: usize,
        ids: &rt::RuntimeIds,
        layouts: Rc<Shapes>,
        sleeping: &BTreeSet<String>,
    ) -> Result<Linked, String> {
        let plan = BridgePlan::prepare(self.program, name, ids, &layouts, sleeping, self.image.heap_calls.contains(name))?;
        let sites = self.library.jit_sites(index);
        let machine_edges = plan.steps.iter().enumerate().map(|(pc, step)| {
            use faux_vm::count::{Bridge, Direction};
            let StepPlan::Call { name: callee, .. } = step else { return None; };
            let destination = self.image.symbols.get(callee).map(|i| self.library.jit_sites(*i).is_some());
            let direction = match destination {
                Some(jit) if jit == sites.is_some() => return None,
                Some(true) => Direction::AotToJit,
                Some(false) => Direction::JitToAot,
                None if faux_vm::count::ENABLED => Direction::NativeToVm,
                None => return None,
            };
            let site = &self.program.regions[name].steps[pc].site;
            Some((destination, Bridge::link_call(name, site, callee, direction, None)))
        }).collect();
        Ok(Linked {
            entry: self.library.entry(index)?,
            jit: faux_vm::count::JitEntry::link(name, sites.is_some()),
            machine_edges,
            saved: plan.saved,
            params: plan.params,
            result: plan.result,
            layouts,
            steps: plan.steps,
            callees: OnceCell::new(),
            fields: OnceCell::new(),
            sites: self.sites.clone(),
            jit_sites: sites,
            step_sites: self.program.regions[name].steps.iter().map(|step| step.site.clone()).collect(),
            itself: OnceCell::new(),
            hosted: OnceCell::new(),
            _library: self.library.clone(),
        })
    }
}

/// 区域入口也要链接原生桥，供实体编号不一致时使用。发布前沿用链接时的
/// 参数、保存槽和逐操作检查，实际的编号与库地址仍在创建会话时绑定。
pub(crate) fn bridge_failures<'a>(
    program: &Program,
    names: impl Iterator<Item = &'a String>,
) -> Names<String> {
    let ids = runtime_ids(program);
    let layouts = Shapes::new(program);
    let sleeping = sleepers(program);
    let recursive = faux_exec::live::recursive(program);
    let mut failures = Names::new();
    for name in names {
        if let Err(reason) = BridgePlan::prepare(program, name, &ids, &layouts, &sleeping, recursive.contains(name)) {
            failures.insert(name.clone(), reason);
        }
    }
    failures
}

struct BridgePlan {
    saved: Option<ResumeLayout>,
    params: Vec<Operand>,
    result: Operand,
    steps: Vec<StepPlan>,
}

impl BridgePlan {
    fn prepare(
        program: &Program,
        name: &str,
        ids: &rt::RuntimeIds,
        layouts: &Shapes,
        sleeping: &BTreeSet<String>,
        recursive: bool,
    ) -> Result<Self, String> {
        let region = &program.regions[name];
        let saved = if recursive {
            let targets = region.steps.iter().filter_map(|step| match &step.op {
                Op::Call(_, target, _) => Some(target.clone()),
                Op::Next(..) => region.header.lower.clone(),
                _ => None,
            }).collect();
            Some(ResumeLayout::new(program, region, &targets))
        } else {
            sleeping.contains(name).then(|| ResumeLayout::new(program, region, sleeping))
        };
        let private_fields = if saved.is_some() { BTreeSet::new() } else { private_slots(region).1 };
        let codec = layouts.codec(ids);
        let operand = |slot: &str| Operand::link(program, slot_type(region, slot));
        let result = |layout: &str| Operand::link(program, &Ty::Value(layout.into()));
        let map_key = |slot: &str| Ok::<_, String>(MapKey::link(layout_id(slot_type(region, slot)), layouts, operand(slot)?));
        let typed = |slot: &str| match operand(slot)? {
            Operand::Word(layout) => Ok(layout),
            _ => Err(format!("混合桥需要数值字槽：{name} {slot}")),
        };
        let has_place_copy =
            |slot: &str| matches!(slot_type(region, slot), Ty::Inout(_) | Ty::ReadOnly(_));
        let steps = region
            .steps
            .iter()
            .map(|step| {
                Ok(match &step.op {
                    Op::Int(_, value) => StepPlan::Constant(i64::from(*value) as u64),
                    Op::Const(dst, value) => StepPlan::Const {
                        layout: layout_id(slot_type(region, dst)).to_owned(),
                        value: value.clone(),
                    },
                    Op::Resource(_, key) => StepPlan::Resource(
                        ids.resources
                            .resolve(key)
                            .ok_or_else(|| format!("未链接资源：{key}"))?,
                    ),
                    Op::OpenEntities(_, required) => StepPlan::OpenQuery { required: required.clone(), without: vec![], pairs: false },
                    Op::Open(_, key) => StepPlan::OpenQuery { required: vec![key.clone()], without: vec![], pairs: false },
                    Op::OpenQuery(_, terms, pairs) => StepPlan::OpenQuery {
                        required: terms.iter().filter(|(_, access)| matches!(access, QueryAccess::Read | QueryAccess::Write)).map(|(key, _)| key.clone()).collect(),
                        without: terms.iter().filter(|(_, access)| *access == QueryAccess::Without).map(|(key, _)| key.clone()).collect(),
                        pairs: *pairs,
                    },
                    Op::AdvanceEntity(..) => StepPlan::AdvanceEntity,
                    Op::Equal(_, src, _, negate) if typed(src).is_err() => StepPlan::Equal(operand(src)?, *negate),
                    Op::PackSum(_, tag, src) => StepPlan::PackSum(codec.variant(tag), operand(src)?),
                    Op::IsCase(_, _, tag) => StepPlan::IsCase(codec.variant(tag)),
                    Op::Spawn(_) => StepPlan::Spawn,
                    Op::Destroy(_) => StepPlan::Destroy,
                    Op::Attach(_, key, src) => StepPlan::Attach(key.clone(), operand(src)?, None),
                    Op::Install(entity, key, src) => StepPlan::Attach(key.clone(), operand(src)?, Some(*entity)),
                    Op::DetachEntity(_, key) => StepPlan::Detach(key.clone(), None),
                    Op::Detach(entity, key) => StepPlan::Detach(key.clone(), Some(*entity)),
                    Op::OpenFrozen(_, layout, items) => StepPlan::OpenFrozen(items.iter().map(|item| codec.to_value(layout, item)).collect()),
                    Op::AdvanceFrozen(_, dst, _) => StepPlan::AdvanceFrozen(dst.as_deref().map(operand).transpose()?),
                    Op::OpenArray(..) => StepPlan::OpenArray,
                    Op::AdvanceArray(..) => StepPlan::AdvanceArray,
                    Op::Emit(layout, src) => StepPlan::Emit(layout.clone(), operand(src)?),
                    Op::Events(dst, layout) => StepPlan::Events(layout.clone(), layout_id(slot_type(region, dst)).into()),
                    Op::OpenInputs(_, layout) => StepPlan::OpenInputs(layout.clone()),
                    Op::AdvanceInput(_, dst, _) => StepPlan::AdvanceInput(dst.as_deref().map(operand).transpose()?),
                    Op::ProbeIndex(_, source, key) => {
                        let map = matches!(layouts[layout_id(slot_type(region, source))], Layout::Map(..));
                        if map { StepPlan::ProbeKey(map_key(key)?) } else { StepPlan::ProbeIndex(typed(key)?) }
                    }
                    Op::Builtin(_, kind @ (Builtin::ArrayPush | Builtin::ArrayPop | Builtin::ArrayLength | Builtin::ArrayClear | Builtin::ArrayFirst | Builtin::ArrayContains | Builtin::MapLength), args, _) => {
                        StepPlan::Array(*kind, args.get(1).map(|name| operand(name)).transpose()?)
                    }
                    Op::Builtin(_, Builtin::MapRemove, args, _) => {
                        StepPlan::MapRemove(map_key(&args[1])?)
                    }
                    Op::Builtin(_, Builtin::Floor | Builtin::SinTurns | Builtin::CosTurns | Builtin::Min | Builtin::Max | Builtin::Clamp
                        | Builtin::BitAnd | Builtin::BitOr | Builtin::BitXor | Builtin::FixBits | Builtin::FixFromBits, _, _) => StepPlan::Inline,
                    Op::Builtin(dst, kind @ (Builtin::EntryName | Builtin::SaveSlot | Builtin::IssueTicket | Builtin::WriteSave | Builtin::Print | Builtin::TextConcat | Builtin::Format | Builtin::PanelText | Builtin::FillCell | Builtin::ColorRgb | Builtin::ColorMix | Builtin::Abs
                        | Builtin::TextCodes | Builtin::TextFromCodes
                        | Builtin::TextLength | Builtin::TextTake | Builtin::TextDrop | Builtin::TextContains), args, _) => {
                        let count = if *kind == Builtin::WriteSave { 2 } else { args.len() };
                        StepPlan::Host(*kind, args[..count].iter().map(|src| operand(src)).collect::<Result<_, _>>()?, layout_id(slot_type(region, dst)).into())
                    }
                    Op::ExternCall(dst, name, args, _) => {
                        let dst_layout = layout_id(slot_type(region, dst)).to_owned();
                        let is_unit = matches!(
                            layouts.get(&dst_layout),
                            Some(Layout::Record(fields)) if fields.is_empty()
                        );
                        StepPlan::ExternCall {
                            name: name.clone(),
                            params: args.iter().map(|src| layout_id(slot_type(region, src)).to_owned()).collect(),
                            args: args.iter().map(|src| operand(src)).collect::<Result<_, _>>()?,
                            result: result(&dst_layout)?,
                            dst_layout,
                            is_unit,
                        }
                    }
                    Op::Row(..) => StepPlan::Row,
                    Op::AdvanceQuery(cursor, bindings, _) => {
                        let Ty::QueryCursor(terms, pairs) = slot_type(region, cursor) else { unreachable!() };
                        let mut outputs = Vec::new();
                        let mut index = 0;
                        for _ in 0..=usize::from(*pairs) {
                            if bindings[index].is_some() { outputs.push(QueryOutput::Entity(index)); }
                            index += 1;
                            let mut required = 0;
                            for (key, access) in terms {
                                let output = match access {
                                    QueryAccess::Without => continue,
                                    QueryAccess::Optional => QueryOutput::Optional(index, key.clone()),
                                    QueryAccess::Read | QueryAccess::Write => {
                                        let output = QueryOutput::Required(index, required);
                                        required += 1;
                                        output
                                    }
                                };
                                if bindings[index].is_some() { outputs.push(output); }
                                index += 1;
                            }
                        }
                        StepPlan::AdvanceQuery(outputs, index / (1 + usize::from(*pairs)))
                    }
                    Op::Component(_, born, name) => StepPlan::EntityComponent(name.clone(), false, Some(*born)),
                    Op::TryRead(..) => StepPlan::TryRead,
                    Op::Adjust { dst, src, delta, scale, floor, cap, conditional } => {
                        let parse = |s: &String| s.parse().map_err(|_| format!("调整系数无效：{s}"));
                        let number = Number::of(&typed(src)?).ok_or("调整目标不是数值")?;
                        let terms = conditional.iter().map(|(_, term)| term.parse(number).ok_or("条件调整系数无效"))
                            .collect::<Result<Vec<_>, _>>()?;
                        StepPlan::Adjust(typed(src)?, typed(dst)?, Box::new([
                            Some(parse(delta)?), Some(parse(scale)?),
                            floor.as_ref().map(parse).transpose()?, cap.as_ref().map(parse).transpose()?,
                        ]), terms)
                    }
                    Op::ProbeComponent(_, _, name) => StepPlan::ProbeComponent(name.clone()),
                    Op::EntityComponent(_, _, name, _) | Op::ProbeComponentPlace(_, _, name, ..) => {
                        ids.components
                            .resolve(name)
                            .ok_or_else(|| format!("未链接组件：{name}"))?;
                        StepPlan::EntityComponent(name.clone(), matches!(step.op, Op::ProbeComponentPlace(..)), None)
                    }
                    Op::Field(dst, _, key) => StepPlan::Field {
                        id: ids
                            .fields
                            .resolve(key)
                            .ok_or_else(|| format!("未链接字段：{key}"))?,
                        result: private_fields
                            .contains(dst)
                            .then(|| result(layout_id(slot_type(region, dst))))
                            .transpose()?,
                    },
                    Op::Case(_, _, tag) => StepPlan::Case(
                        ids.variants
                            .resolve(tag)
                            .ok_or_else(|| format!("未链接变体：{tag}"))?,
                    ),
                    Op::Index(_, _, key) => StepPlan::Index(typed(key)?),
                    Op::Key(_, _, key) => StepPlan::Key(map_key(key)?),
                    Op::KeyPlace(_, _, key) => StepPlan::KeyPlace(map_key(key)?),
                    Op::ProbePlace(_, _, projection, _) => StepPlan::ProbePlace(match projection {
                        PlaceProjection::Identity => ProbeStep::Here,
                        PlaceProjection::Field(key) => ProbeStep::Field(ids.fields.resolve(key).ok_or_else(|| format!("未链接字段：{key}"))?),
                        PlaceProjection::Case(tag) => ProbeStep::Case(ids.variants.resolve(tag).ok_or_else(|| format!("未链接变体：{tag}"))?),
                        PlaceProjection::Index(key) => ProbeStep::Index(typed(key)?),
                        PlaceProjection::Key(key) => ProbeStep::Key(map_key(key)?),
                    }),
                    Op::Builtin(dst, Builtin::MapKeys, _, _) => StepPlan::MapKeys(layout_id(slot_type(region, dst)).into()),
                    Op::RegistryLookup(dst, _, rows) => {
                        let layout = layout_id(slot_type(region, dst));
                        StepPlan::RegistryLookup {
                            rows: rows
                                .iter()
                                .map(|(name, value)| {
                                    let id = ids
                                        .entries
                                        .resolve(name)
                                        .ok_or_else(|| format!("未链接注册表条目：{name}"))?;
                                    Ok((id, codec.to_value(layout, value)))
                                })
                                .collect::<Result<_, String>>()?,
                            result: operand(dst)?,
                        }
                    }
                    Op::Local(_, src) | Op::ReadOnlyLocal(_, src) => StepPlan::Local {
                        layout: layout_id(slot_type(region, src)).to_owned(),
                        input: operand(src)?,
                    },
                    Op::PackRecord(_, fields) => StepPlan::PackRecord(
                        fields
                            .iter()
                            .map(|(key, src)| {
                                Ok((
                                    ids.fields
                                        .resolve(key)
                                        .ok_or_else(|| format!("未链接字段：{key}"))?,
                                    operand(src)?,
                                ))
                            })
                            .collect::<Result<_, String>>()?,
                    ),
                    Op::Read(dst, _) => StepPlan::Read(operand(dst)?),
                    Op::TakeLocal(dst, _) => StepPlan::TakeLocal(
                        layout_id(slot_type(region, dst)).to_owned(),
                        operand(dst)?,
                    ),
                    Op::Snapshot(_) => StepPlan::Snapshot,
                    Op::Write(_, src) => StepPlan::Write(operand(src)?),
                    Op::Put(_, key, src) => StepPlan::Edit(ContainerEdit::Put(
                        map_key(key)?,
                        operand(src)?,
                    )),
                    Op::Remove(_, key) => {
                        StepPlan::Edit(ContainerEdit::Remove(map_key(key)?))
                    }
                    Op::Insert(_, key, src) => {
                        StepPlan::Edit(ContainerEdit::Insert(typed(key)?, operand(src)?))
                    }
                    Op::Erase(_, key) => StepPlan::Edit(ContainerEdit::Erase(typed(key)?)),
                    Op::Sort(_) => StepPlan::Edit(ContainerEdit::Sort),
                    Op::Clear(_) => StepPlan::Edit(ContainerEdit::Clear),
                    Op::Start(name, _) | Op::Schedule(name, ..) => StepPlan::Queue {
                        name: name.clone(),
                        args: program.regions[name].header.signature.params.iter()
                            .map(|(_, ty)| Operand::link(program, ty)).collect::<Result<_, _>>()?,
                        delayed: matches!(step.op, Op::Schedule(..)),
                    },
                    Op::Call(..) | Op::Next(..) => {
                        let next = matches!(step.op, Op::Next(..));
                        let name = match &step.op {
                            Op::Call(_, name, _) => name,
                            _ => region.header.lower.as_ref().unwrap(),
                        };
                        let sig = &program.regions[name].header.signature;
                        StepPlan::Call {
                            name: name.clone(),
                            next,
                            result: result(&sig.result)?,
                            args: sig
                                .params
                                .iter()
                                .map(|(_, ty)| Operand::link(program, ty))
                                .collect::<Result<_, _>>()?,
                        }
                    }
                    Op::Copy(_, src) if has_place_copy(src) || operand(src).is_ok() => {
                        StepPlan::Inline
                    }
                    Op::Yield => StepPlan::Yield,
                    Op::BorrowRead(..) | Op::IntegerRepr(..) => StepPlan::Inline,
                    Op::Equal(_, src, ..) if typed(src).is_ok() => StepPlan::Inline,
                    Op::GuardInout(..)
                    | Op::ChargeNext
                    | Op::Charge(_)
                    | Op::Add(..)
                    | Op::Add64(..)
                    | Op::Arithmetic32(..)
                    | Op::Less(..)
                    | Op::Numeric(..)
                    | Op::Convert(..)
                    | Op::Return(_)
                    | Op::Branch(..)
                    | Op::Todo
                    | Op::Jump(_)
                    | Op::Back(_)
                    | Op::Mark => StepPlan::Inline,
                    _ => return Err(format!("混合字槽桥不支持 {name} 的位点 {}：{:?}", step.site, step.op)),
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            saved,
            params: region
                .header
                .signature
                .params
                .iter()
                .map(|(_, ty)| Operand::link(program, ty))
                .collect::<Result<_, _>>()?,
            result: result(&region.header.signature.result)?,
            steps,
        })
    }
}

struct Call<'call, 'frame, 'code> {
    linked: &'call Linked,
    dispatch: &'call BTreeMap<usize, Rc<Linked>>,
    context: &'call mut MixedNativeContext<'frame, 'code>,
    places: Vec<rt::Place>,
    values: Vec<rt::Value>,
    queries: Vec<MixedQuery>,
    frozen: Vec<(usize, usize)>,
    inputs: Vec<std::vec::IntoIter<rt::Value>>,
    arrays: Vec<(usize, i32)>,
    failure: Option<Failure>,
    parked: Option<Vec<Parked>>,
    child: Option<faux_vm::MixedVmContinuation>,
    deferred: Option<(usize, Vec<MixedArgument>)>,
    meter: *mut [u64; 2],
}

// 对应 lower_plan 的参数、恢复位点、规范槽窗口。只捕获该位点实际活跃的槽。
struct ResumeLayout {
    slots: Vec<(Ty, Option<usize>)>,
    points: BTreeMap<usize, (Vec<bool>, Option<usize>)>,
}

impl ResumeLayout {
    fn new(program: &Program, region: &Region, targets: &BTreeSet<String>) -> Self {
        let live = faux_exec::live::analyze_with_calls(program, region, targets);
        let slots = saved_slots(region);
        let points = region.steps.iter().enumerate().filter(|(pc, _)| live.suspends(*pc))
            .map(|(pc, step)| {
                let result = match &step.op {
                    Op::Call(dst, ..) | Op::Next(dst, ..) => slots.keys().position(|name| name == dst),
                    _ => None,
                };
                let mask = slots.keys().map(|key| live.saved(pc).contains(key)).collect();
                (pc, (mask, result))
            }).collect();
        let slots = slots.into_iter().map(|(slot, ty)| {
            let arg = region.header.signature.params.iter().position(|(name, _)| name == &slot);
            (ty, arg)
        }).collect();
        Self { slots, points }
    }
}

#[derive(Clone)]
enum Parked {
    Word(u64),
    Value(rt::Value),
    Place(rt::Place),
    Array(rt::Place, i32),
    Query(MixedQuery),
    Frozen(usize, usize),
    Inputs(std::vec::IntoIter<rt::Value>),
}

type DispatchTable = Rc<OnceCell<BTreeMap<usize, Rc<Linked>>>>;

enum Window<'a> {
    Fresh(Vec<MixedArgument>),
    Restore {
        saved: &'a [Parked],
        returned: Option<(usize, Value)>,
        suspended: bool,
    },
}

impl Linked {
    fn invoke(
        self: &Rc<Self>,
        context: &mut MixedNativeContext<'_, '_>,
        window: Window<'_>,
        dispatch: &DispatchTable,
    ) -> MixedNativeResult {
        let (budget, fuel) = context.meter();
        let mut meter = [*budget, *fuel];
        let mut call = Call {
            linked: self,
            dispatch: dispatch.get().unwrap(),
            context,
            places: vec![],
            values: vec![],
            queries: vec![],
            frozen: vec![],
            inputs: vec![],
            arrays: vec![],
            failure: None,
            parked: None,
            child: None,
            deferred: None,
            meter: &raw mut meter,
        };
        let args: Vec<_> = match window {
            Window::Restore { saved, returned, suspended } => {
                // 同步子调用交回结果仍属原来的激活。仅恢复跨段工作才增加恢复次数。
                if suspended { self.jit.visit(true); }
                let mut args: Vec<u64> = saved.iter().map(|slot| match slot {
                    Parked::Word(word) => *word,
                    Parked::Value(value) => call.value(value.clone()),
                    Parked::Place(place) => call.place(place.clone()),
                    Parked::Query(query) => { call.queries.push(query.clone()); (call.queries.len()-1) as u64 }
                    Parked::Inputs(input) => { call.inputs.push(input.clone()); (call.inputs.len()-1) as u64 }
                    Parked::Frozen(origin, i) => { call.frozen.push((*origin, *i)); (call.frozen.len()-1) as u64 }
                    Parked::Array(place, i) => {
                        let handle = call.place(place.clone());
                        call.arrays.push((handle as usize, *i));
                        (call.arrays.len()-1) as u64
                    }
                }).collect();
                if let Some((pc, value)) = returned {
                    let StepPlan::Call { result, .. } = &self.steps[pc] else { unreachable!() };
                    let dst = self.saved.as_ref().unwrap().points[&pc].1.unwrap();
                    args[self.params.len() + 1 + dst] = call.encode(result, &value);
                }
                args
            }
            Window::Fresh(args) => {
                self.jit.visit(false);
                let mut window: Vec<_> = self.params.iter().zip(args).map(|(ty, arg)| match (ty, arg) {
                    (ty, MixedArgument::Value(value)) => call.encode(ty, &value),
                    (Operand::Place, MixedArgument::Place(place)) => call.place(place),
                    _ => unreachable!("混合桥实参与签名不符"),
                }).collect();
                if let Some(slots) = &self.saved {
                    window.push(0);
                    for (_, param) in &slots.slots { window.push(param.map_or(u64::MAX, |index| window[index])); }
                }
                window
            }
        };
        let metered = call.context.metered().into();
        let activation = call.context.activation();
        let mut site = 0;
        let mut result = 0;

        let status = unsafe {
            (self.entry)(
                ptr::from_mut(&mut call).cast(),
                call.meter.cast(),
                &mut site,
                bridge,
                &mut result,
                args.as_ptr(),
                &activation,
                metered,
            )
        };
        let (budget, fuel) = call.context.meter();
        [*budget, *fuel] = meter;
        let kind = match status {
            0 => {
                let MixedArgument::Value(value) = self.result.decode(result, &call) else {
                    unreachable!("原生返回值不是位置")
                };
                return Ok(MixedNativeOutcome::Returned(value));
            }
            1 => Fault::Overflow,
            2 => Fault::DivideZero,
            3 => Fault::Abandoned,
            4 => Fault::FuelExhausted,
            5 => Fault::InvalidLocation,
            6 => Fault::AlreadyInstalled,
            7 => Fault::OverlappingInout,
            9 => Fault::Todo,
            super::super::HOST_ERROR => Fault::HostError,
            super::super::STACK_INDEX_BOUNDS => Fault::OutOfBounds,
            super::super::MISSING_KEY => Fault::MissingKey,
            10 => {
                let saved = call.parked.unwrap();
                if let Some((pc, args)) = call.deferred {
                    let linked = self.clone();
                    let dispatch = dispatch.clone();
                    let StepPlan::Call { next, .. } = self.steps[pc] else { unreachable!() };
                    let entry = self.callees.get().unwrap()[pc].as_ref().unwrap();
                    let resume = Rc::new(move |context: &mut MixedNativeContext<'_, '_>, value| {
                        linked.invoke(context, Window::Restore { saved: &saved, returned: Some((pc, value)), suspended: false }, &dispatch)
                    });
                    return call.context.defer_call(entry, args, next, resume)
                        .map_err(|_| call.context.failure(Fault::HostError, self.step_sites[pc].clone()));
                }
                return Ok(self.suspended(saved.into(), call.child, dispatch.clone()));
            }
            11 => return Err(call.failure.unwrap()),
            _ => unreachable!("混合桥收到未知退出状态：{status}"),
        };
        Err(call
            .context
            .failure(kind, self.jit_sites.as_deref().unwrap_or(&self.sites)[site as usize].clone()))
    }
}

impl Linked {
    fn suspended(self: &Rc<Self>, saved: Rc<[Parked]>, child: Option<faux_vm::MixedVmContinuation>,
                 dispatch: DispatchTable) -> MixedNativeOutcome {
        let linked = self.clone();
        MixedNativeOutcome::Suspended(Rc::new(move |context| {
            let returned = if let Some(child) = &child {
                let Parked::Word(next) = saved[linked.params.len()] else { unreachable!() };
                let outcome = context.resume(child).map_err(|_| {
                    context.failure(Fault::HostError, linked.step_sites[next as usize - 1].clone())
                })?;
                match outcome? {
                    MixedVmOutcome::Returned(value) => Some((next as usize - 1, value)),
                    MixedVmOutcome::Suspended(again) => {
                        return Ok(linked.suspended(saved.clone(), Some(again), dispatch.clone()));
                    }
                }
            } else { None };
            linked.invoke(context, Window::Restore { saved: &saved, returned, suspended: true }, &dispatch)
        }))
    }
}

impl Call<'_, '_, '_> {
    fn codec(&self) -> Codec<'_, &rt::RuntimeIds> {
        self.linked.layouts.codec(self.context.runtime_ids())
    }

    fn value(&mut self, value: rt::Value) -> u64 {
        let handle = self.values.len() as u64;
        self.values.push(value);
        handle
    }

    fn encode(&mut self, operand: &Operand, value: &Value) -> u64 {
        match operand {
            Operand::Word(Layout::RegistryId(_)) => {
                self.codec().entry(value.as_str().unwrap()).into()
            }
            Operand::Word(layout) => encode_word(layout, value),
            Operand::Composite(layout) => self.value(self.codec().to_value(layout, value)),
            Operand::Place => unreachable!("位置不按值编码"),
        }
    }

    fn read_value(&self, operand: &Operand, word: u64) -> rt::Value {
        match operand {
            Operand::Word(_) => rt::Value::Word(word),
            Operand::Composite(_) => self.values[word as usize].clone(),
            Operand::Place => unreachable!("位置不是 ABI 值"),
        }
    }

    fn place(&mut self, place: rt::Place) -> u64 {
        let index = self.places.len() as u64;
        self.places.push(place);
        index
    }

    fn optional(&mut self, value: Option<rt::Value>) -> u64 {
        let (tag, value) = value.map_or_else(|| ("none", rt::Value::Record(Default::default())), |value| ("some", value));
        let tag = self.codec().variant(tag);
        self.value(rt::Value::Case(tag, Box::new(value)))
    }

    /// 子项的值；没有这一项时是空的可选值。
    fn probe(&mut self, handle: u64, step: Option<rt::Step>) -> Result<u64, u32> {
        let world = self.context.world();
        let projected = step.and_then(|step| world.project(&self.places[handle as usize], step).ok());
        let data = projected.as_ref().map(|place| world.read(place)).transpose().map_err(world_fault)?;
        Ok(self.optional(data))
    }

    /// 投影失败的状态码：容器本身还在而子项缺失时是 `missing`，否则位置已失效。
    fn missing(&mut self, handle: u64, missing: u32) -> u32 {
        if self.context.world().collection_len(&self.places[handle as usize]).is_ok() { missing } else { 5 }
    }

    fn project(&mut self, handle: u64, step: rt::Step) -> rt::Result<u64> {
        let projected = self
            .context
            .world()
            .project(&self.places[handle as usize], step)?;
        Ok(self.place(projected))
    }

    fn region_word(
        &mut self,
        handle: u64,
        field: Option<rt::Id>,
        store: Option<u64>,
    ) -> Option<rt::Result<u64>> {
        let place = &self.places[handle as usize];
        let rt::Root::Component(born, component, install) = place.root else {
            return None;
        };
        let mut path = Vec::with_capacity(place.path.len() + usize::from(field.is_some()));
        for (step, witness) in &place.path {
            let (rt::Step::Field(id), (0, 0)) = (step, witness) else {
                return None;
            };
            path.push(*id);
        }
        path.extend(field);
        let fields = self.linked.fields.get().unwrap();
        let span = fields.spans.get(&(component, path))?;
        Some((|| {
            let slot = self
                .context
                .world()
                .component_slot(born)
                .map_err(|_| rt::Fault::InvalidLocation)?;
            let mut data = super::super::region::FieldAccess {
                binding: 0,
                born,
                install,
                component,
                kind: 2,
                value: store.unwrap_or(0),
            };
            let meter = unsafe { &mut *self.meter };
            let (budget, fuel) = self.context.meter();
            [*budget, *fuel] = *meter;
            let status = self.context.with_region(
                &[(span, u64::from(slot.slot) / 64)],
                if store.is_some() {
                    fields.store
                } else {
                    fields.load
                },
                ptr::from_mut(&mut data).cast(),
            );
            let (budget, fuel) = self.context.meter();
            *meter = [*budget, *fuel];
            match status? {
                0 => Ok(data.value),
                1 => Err(rt::Fault::InvalidLocation),
                status => unreachable!("区域字段入口返回了未知状态：{status}"),
            }
        })())
    }
}

// 短调用在栈上收集参数字，较宽的窗口复用会话缓冲组。
const STACK_PARAMS: usize = 32;
const STACK_RESULTS: usize = 16;

/// 共享世界里的区域入口：代码是构建时编好的，装载后链接到会话世界并按会话程序填字表，
/// 参数与返回值按会话编号平铺。
struct SharedHosted {
    index: usize,
    compact: bool,
    layouts: Rc<Shapes>,
    session: Rc<OnceCell<HostedSession>>,
}

impl SharedHosted {
    /// 同步值调用：参数按链接好的寄存器编号收集，成功才把结果散回调用者。
    fn invoke_words(&self, context: &mut MixedRegionContext<'_, '_>, window: MixedWords<'_>) -> Result<(), Failure> {
        let session = self.session.get().unwrap();
        let codec = self.layouts.codec(&session.ids);
        if self.compact {
            let entry = &session.entries[self.index];
            let mut frame = HostedFrame { session, entry, inputs: None, scratch: None, _heap: HeapMark::new(session) };
            let mut params = [0; STACK_PARAMS];
            let mut result = [0; STACK_RESULTS];
            let params = &mut params[..entry.lowering.param_words];
            let result = &mut result[..entry.lowering.result_words];
            window.params(params);
            self.execute(context, &codec, &mut frame, Some((params, result)))?;
            window.finish(result);
            return Ok(());
        }
        let mut frame = session.frame(self.index);
        let params = &mut frame.scratch.as_deref_mut().unwrap().params;
        params.resize(frame.entry.lowering.param_words, 0);
        window.params(params);
        self.execute(context, &codec, &mut frame, None)?;
        window.finish(&frame.scratch.as_deref().unwrap().result);
        Ok(())
    }

    /// 冻结入口表进入：实参与返回值按执行形布局。实体号与世界出生号不一致的那次调用回退原生桥。
    fn invoke(&self, context: &mut MixedNativeContext<'_, '_>, args: Vec<MixedArgument>, linked: &Rc<Linked>,
        dispatch: &DispatchTable) -> MixedNativeResult
    {
        if !context.direct_entities() {
            return linked.invoke(context, Window::Fresh(args), dispatch);
        }
        let value = self.run(context, |codec, layouts, params, texts, borrowed| {
            for (i, (layout, arg)) in layouts.iter().zip(args).enumerate() {
                match arg {
                    MixedArgument::Value(value) => codec.flatten(layout, &codec.to_value(layout, &value), params, texts),
                    MixedArgument::Place(place) => borrowed.push((i, place)),
                }
            }
        })?;
        let session = self.session.get().unwrap();
        let codec = self.layouts.codec(&session.ids);
        Ok(MixedNativeOutcome::Returned(codec.decode(&session.entries[self.index].lowering.result, &value)))
    }

    /// 在共享世界上跑一次区域入口；`params` 按会话布局填实参字。
    fn run(&self, context: &mut MixedNativeContext<'_, '_>,
        params: impl FnOnce(&Codec<'_, &rt::RuntimeIds>, &[String], &mut Vec<u64>, &mut TextPool<'_>, &mut Vec<(usize, rt::Place)>)) -> Result<rt::Value, Failure>
    {
        let session = self.session.get().unwrap();
        let codec = self.layouts.codec(&session.ids);
        let mut frame = session.frame(self.index);
        {
            let layouts = &frame.entry.lowering.params;
            let HostedScratch { params: words, dynamic_texts, borrowed, .. } = frame.scratch.as_deref_mut().unwrap();
            let mut texts = TextPool { session, dynamic: dynamic_texts };
            params(&codec, layouts, words, &mut texts, borrowed);
        }
        self.execute(&mut context.region(), &codec, &mut frame, None)?;
        Ok(frame.result(&codec))
    }

    fn execute(&self, context: &mut MixedRegionContext<'_, '_>,
        codec: &Codec<'_, &rt::RuntimeIds>, frame: &mut HostedFrame<'_>, window: Option<(&[u64], &mut [u64])>) -> Result<(), Failure>
    {
        if let Some(layout) = frame.entry.lowering.inputs.as_deref() {
            frame.prepare_inputs(context.inputs(layout));
        }
        let metered = context.metered();
        let raw = ptr::from_mut(&mut *context).cast();
        let outcome = context.with_native_region_extern(|world, entities, host, budget, fuel| {
            frame.enter(world, &mut SharedStructure { entities, host, codec, context: raw }, budget, fuel, metered, window)
        });
        outcome.map_err(|(kind, site)| context.failure(kind, site))
    }
}

/// 共享世界里区域回调的结构修改与外部调用，交给 VM 的实体目录和宿主通道；实体号与世界出生号一致。
struct SharedStructure<'a, 'b, 'c, 'd> {
    entities: &'a mut faux_vm::MixedEntities<'b>,
    host: &'a mut faux_vm::MixedRegionHost<'d>,
    codec: &'a Codec<'c, &'c rt::RuntimeIds>,
    /// 进入本次区域的上下文，只在解释被调者时借出。
    context: *mut c_void,
}

fn exec_status(fault: Fault) -> u32 {
    match fault {
        Fault::InvalidLocation => 1,
        Fault::AlreadyInstalled => 2,
        Fault::Overflow => 16,
        _ => unreachable!("共享世界结构修改返回了非结构故障：{fault:?}"),
    }
}

// 守卫只借固定宽度、无数组句柄的局部片段。写时复制已经结束，所有
// 字地址只在这次同步转发期间有效。重叠的片段要恢复成同一格的不同
// 投影，否则只读参数既看不到写入，返回时还可能把旧值覆盖回去。
struct LocalArgument<'a> {
    index: usize,
    layout: &'a str,
    words: *mut u64,
    width: usize,
    writable: bool,
}

impl LocalArgument<'_> {
    fn projection(&self, child: &Self, codec: &Codec<'_, &rt::RuntimeIds>, mut value: &Value) -> Option<Vec<rt::Step>> {
        let bytes = child.words.addr().checked_sub(self.words.addr())?;
        let mut offset = bytes / size_of::<u64>();
        if offset.checked_add(child.width)? > self.width || child.width == 0 { return None; }
        let mut layout = self.layout;
        let mut path = Vec::new();
        while layout != child.layout || offset != 0 {
            match &codec.layouts[layout] {
                Layout::Record(fields) => {
                    let (key, field) = fields.iter().find(|(_, ty)| {
                        let width = codec.words(ty);
                        if offset < width { return true; }
                        offset -= width;
                        false
                    })?;
                    path.push(rt::Step::Field(codec.field(key)));
                    layout = field;
                    value = value.get(key)?;
                }
                Layout::Sum(arms) => {
                    let (key, payload) = value.as_object()?.iter().next()?;
                    offset = offset.checked_sub(1)?;
                    path.push(rt::Step::Case(codec.variant(key)));
                    layout = arms.get(key)?;
                    value = payload;
                }
                _ => return None,
            }
        }
        Some(path)
    }
}

fn share_locals(
    locals: &mut Vec<LocalArgument<'_>>, args: &mut [faux_vm::MixedCodeArg<'_>], codec: &Codec<'_, &rt::RuntimeIds>,
) {
    use faux_vm::MixedCodeArg as Arg;
    if locals.len() < 2 || locals.iter().all(|arg| arg.writable) { return; }
    // 两层单字段记录和标量可能占用完全相同的字。选投影路径最长
    // 的祖先；同一位置重复出现时，只保留参数序号最小的那一份。
    for i in 0..locals.len() {
        let arg = &locals[i];
        let mut root = i;
        let mut path = vec![];
        for (j, parent) in locals.iter().enumerate() {
            let Arg::Local(value) = &args[parent.index] else { continue };
            if let Some(steps) = parent.projection(arg, codec, value)
                && (steps.len() > path.len() || steps.len() == path.len() && j < root)
            {
                root = j;
                path = steps;
            }
        }
        if root != i {
            args[arg.index] = Arg::LocalAlias { root: locals[root].index, path };
            locals[root].writable |= arg.writable;
        }
    }
    locals.retain(|arg| matches!(args[arg.index], Arg::Local(_)));
}

impl Structure for SharedStructure<'_, '_, '_, '_> {
    fn interpret(&mut self, target: &Interpreted, metered: bool, params: *const u64, places: Vec<PlaceArgument>, result: *mut u64,
        texts: &mut TextPool<'_>) -> Result<(), Failure>
    {
        use faux_vm::MixedCodeArg as Arg;
        let mut from = 0;
        let mut places = places.into_iter();
        let mut locals = Vec::new();
        let (layout, width) = &target.result;
        let result = unsafe { std::slice::from_raw_parts_mut(result, *width) };
        // 从进入区域的上下文重新借出驱动，期间不使用原有的世界和账本。
        let context = unsafe { &mut *self.context.cast::<MixedRegionContext<'_, '_>>() };
        let _span = (faux_vm::count::ENABLED && (target.jit || context.calls_vm(&target.code, metered)))
            .then(|| target._data.profile.enter());
        if target.jit { faux_vm::count::machine_edge(true); }
        let back = match &target.params {
            InterpretedParams::Words(n) => {
                // SAFETY: 同步桩的输入窗口在返回前只读。链接已核对字数，零参数走通用路径。
                let words = unsafe { std::slice::from_raw_parts(params, *n) };
                context.interpret_words(&target.code, metered, words, result)?
            }
            InterpretedParams::General(list) => {
                let mut args: Vec<_> = list.iter().enumerate().map(|(index, param)| {
                    let layout = &param.layout;
                    let value = |words: &[u64], texts: &TextPool<'_>| self.codec.decode(layout, &self.codec.unflatten(layout, &mut words.iter().copied(), texts));
                    if param.place {
                        from += super::hosted::guards::PLACE_WORDS;
                        return match places.next().unwrap() {
                            PlaceArgument::World(place) => Arg::Place(place),
                            PlaceArgument::Local(words) => {
                                let width = self.codec.words(layout);
                                locals.push(LocalArgument { index, layout, words, width, writable: param.writable });
                                Arg::Local(value(unsafe { std::slice::from_raw_parts(words, width) }, texts))
                            }
                        };
                    }
                    let words = unsafe { std::slice::from_raw_parts(params.add(from), param.width) };
                    from += param.width;
                    if target.code.flat(index) { Arg::Words(words) } else { Arg::Value(value(words, texts)) }
                }).collect();
                share_locals(&mut locals, &mut args, self.codec);
                context.interpret(&target.code, metered, args.into_iter(), result)?
            }
        };
        if let Some(value) = back.value {
            self.codec.flatten_into(layout, &self.codec.to_value(layout, &value), result, texts);
        }
        for (LocalArgument { layout, words, width, writable, .. }, value) in locals.into_iter().zip(back.locals) {
            if !writable { continue; }
            let words = unsafe { std::slice::from_raw_parts_mut(words, width) };
            self.codec.flatten_into(layout, &self.codec.to_value(layout, &value), words, texts);
        }
        assert!(self.entities.direct(), "解释函数出生的实体号与世界出生号失去对应");
        Ok(())
    }
    fn births(&self) -> &[u64] { &[] }
    fn words(&self, layout: &str) -> usize { self.codec.words(layout) }
    fn shape(&self, layout: &str) -> rt::Layout { self.codec.shape(layout) }
    fn sorted_keys(&self, array: &str, keys: Vec<rt::Key>) -> rt::Value { self.codec.sorted_keys(array, keys) }
    fn key(&self, layout: &str, value: &rt::Value) -> rt::Key { self.codec.key(layout, value) }
    fn unflatten(&self, layout: &str, words: *const u64, texts: &TextPool<'_>) -> rt::Value {
        let words = unsafe { std::slice::from_raw_parts(words, self.codec.words(layout)) };
        self.codec.unflatten(layout, &mut words.iter().copied(), texts)
    }
    fn flatten(&self, layout: &str, value: &rt::Value, out: &mut [u64], texts: &mut TextPool<'_>) {
        self.codec.flatten_into(layout, value, out, texts);
    }
    fn format_word(&self, layout: &str, word: u64, digits: u64, budget: u64) -> Result<String, u32> {
        self.codec.format_word(layout, word, digits, budget)
    }
    fn normalize_extern(&self, layout: &str, value: rt::Value) -> rt::Value {
        self.codec.normalize_extern_value(layout, value)
    }
    fn rt_value_fits(&self, layout: &str, value: &rt::Value) -> bool {
        self.codec.rt_value_fits(layout, value)
    }
    fn denormalize_for_native(&self, layout: &str, value: rt::Value) -> rt::Value {
        self.codec.denormalize_for_native(layout, value)
    }
    fn call_extern(&self, site: faux_exec::external::Call<'_>, args: &[rt::Value]) -> Option<Result<rt::Value, String>> {
        self.host.call_extern(site, args)
    }
    fn push_host_request(&mut self, request: faux_vm::HostRequest) {
        self.host.effect(MixedEffect::HostRequest(request));
    }
    fn events(&self, world: &rt::Fast, layout: &str) -> Vec<rt::Value> {
        match self.host.visible_events(layout) {
            Some(events) => events.map(|value| self.codec.to_value(layout, value)).collect(),
            None => self.entities.events(world, self.host.segment(), layout),
        }
    }
    fn emit(&mut self, world: &mut rt::Fast, layout: &str, value: rt::Value) {
        self.entities.emit(world, self.host.segment(), layout, value);
        self.host.announce();
    }
    fn spawn(&mut self, world: &mut rt::Fast) -> Result<u64, u32> {
        let entity = self.entities.spawn(world).map_err(exec_status)?;
        assert!(self.entities.direct(), "区域内出生的实体号与世界出生号失去对应");
        Ok(entity)
    }
    fn destroy(&mut self, world: &mut rt::Fast, entity: u64) -> Result<(), u32> {
        self.entities.destroy(world, entity);
        Ok(())
    }
    fn attach(&mut self, world: &mut rt::Fast, entity: u64, _: u32, name: &str, layout: &str, words: *const u64, texts: &TextPool<'_>)
        -> Result<(), u32>
    {
        let words = unsafe { std::slice::from_raw_parts(words, self.codec.words(layout)) };
        let value = self.codec.decode(layout, &self.codec.unflatten(layout, &mut words.iter().copied(), texts));
        self.entities.attach(world, entity, name, &value).map_err(exec_status)
    }
}

// 虚拟机在参数全部核对后才会发布任务。桥接错误同样经原生状态码
// 退回当前调用点，由外层撤销本段的写入、排队和效果。
fn enqueue(
    context: &mut MixedNativeContext<'_, '_>,
    entry: &MixedEntry,
    args: Vec<MixedArgument>,
    delay: Option<i32>,
) -> u32 {
    match context.enqueue(entry, args, delay) {
        Ok(Ok(())) => 0,
        Ok(Err(fault)) => bridge_fault(fault),
        Err(_) => super::super::HOST_ERROR,
    }
}

unsafe extern "C" fn bridge(
    context: *mut c_void,
    region: u64,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    let call = unsafe { &mut *context.cast::<Call<'_, '_, '_>>() };
    let linked = call.dispatch[&(region as usize)].clone();
    match pc as i64 as i128 {
        LEAVE | RESUME => return 0,
        WORDS | ARRAY_WORDS => {
            let place = &call.places[left as usize];
            let rt::Root::Resource(id) = place.root else { return 5; };
            let world = match call.context.world().resource_storage(place) {
                Ok(world) => world.cast(),
                Err(fault) => return world_fault(fault),
            };
            let root = NativeRoot { born: 0, install: 0, id, kind: 1 };
            let mut base = ptr::null_mut();
            let mut len = 0;
            let status = unsafe {
                if pc as i64 as i128 == WORDS { n3_v1_words(world, root, 0, 0, &mut base) }
                else { n3_v1_array(world, root, 0, 0, &mut base, &mut len) }
            };
            if status != 0 { return 5; }
            unsafe { out.write(base as usize as u64) };
            return 0;
        }
        OVERLAP => {
            return if call.places[left as usize].overlaps(&call.places[right as usize]) {
                7
            } else {
                0
            };
        }
        TABLE_READ_PAIR => {
            use super::super::region::read_pair_ordered;
            let [start, _, distance_requested] = unsafe { extra.cast::<[usize; 3]>().read() };
            let StepPlan::Field { id, .. } = linked.steps[start] else {
                unreachable!("成对读取起点不是字段投影")
            };
            let roots = [&call.places[left as usize], &call.places[right as usize]];
            let slots = roots.map(|place| match place.root {
                rt::Root::Component(born, ..) => call.context.world().component_slot(born)
                    .map_err(|_| rt::Fault::InvalidLocation),
                _ => Err(rt::Fault::InvalidLocation),
            });
            let meter = unsafe { &mut *call.meter };
            let (budget, fuel) = call.context.meter();
            [*budget, *fuel] = *meter;
            let fields = call.linked.fields.get().unwrap();
            let metered = call.context.metered();
            let mut distance_slots = slots.clone().into_iter();
            if distance_requested != 0
                && let Some(StepPlan::Call { name, next: false, .. }) = linked.steps.get(start + 4)
                && let Some(distance) = fields.distances.get(name)
                && distance.meters[usize::from(metered)]
                && let rt::Root::Component(_, component, _) = roots[0].root
                && let Some((status, value)) = fields.pairs.distance(roots, component, id,
                    |_| distance_slots.next().unwrap(), metered,
                    |fields, data| call.context.with_region(fields, distance.entry, data))
            {
                let (budget, fuel) = call.context.meter();
                *meter = [*budget, *fuel];
                return match status {
                    0 => { unsafe { out.write(value) }; TABLE_DISTANCE_DONE as u32 }
                    1 | 3 => status,
                    4..=9 => {
                        let mut call_site = call.linked.step_sites[start + 4].clone();
                        call_site.ordinal += 1;
                        let site = match status { 4 | 5 => call_site, 6 | 7 => distance.abs[0].clone(), _ => distance.abs[1].clone() };
                        let kind = if status % 2 == 0 { Fault::Abandoned } else { Fault::FuelExhausted };
                        call.failure = Some(call.context.failure(kind, site));
                        11
                    }
                    _ => unreachable!("距离区域退出状态不符：{status}"),
                };
            }
            let mut slots = slots.into_iter();
            let value = fields.pairs.read(roots, id,
                |_| slots.next().unwrap(),
                |fields, entry, data| call.context.with_region(fields, entry, data),
            ).unwrap_or_else(|| {
                let world = call.context.world();
                read_pair_ordered(roots, id, |root, step| world.project(root, step), |place| world.read(place))
            });
            let (budget, fuel) = call.context.meter();
            *meter = [*budget, *fuel];
            return match value {
                Ok(values) => { unsafe { out.cast::<[u64; 2]>().write(values.map(|value| call.value(value))) }; 0 }
                Err(status) => status,
            };
        }
        HOSTED_CALL => {
            // 本体原生调用者直接调了本函数的 `_hosted` 桩：调用费已扣。本会话挑中了区域入口就直接用调用者的字进区域，
            // 否则沿本函数的冻结入口进入（与读表调用同）。`linked` 是被调者自己。
            let [meter, window] = unsafe { extra.cast::<[usize; 2]>().read() };
            let meter = unsafe { &mut *(meter as *mut [u64; 2]) };
            let window = unsafe { std::slice::from_raw_parts(window as *const u64, linked.params.len()) };
            let (budget, fuel) = call.context.meter();
            [*budget, *fuel] = *meter;
            let outcome = match linked.hosted.get().unwrap() {
                Some(hosted) if call.context.direct_entities() => {
                    let values = &call.values;
                    let places = &call.places;
                    let outcome = hosted.run(call.context, |codec, layouts, params, texts, borrowed| {
                        for (i, ((ty, word), layout)) in linked.params.iter().zip(window).zip(layouts).enumerate() {
                            match ty {
                                Operand::Word(_) => params.push(*word),
                                Operand::Composite(_) => codec.flatten(layout, &values[*word as usize], params, texts),
                                Operand::Place => borrowed.push((i, places[*word as usize].clone())),
                            }
                        }
                    });
                    outcome.map(|value| match (&linked.result, value) {
                        (Operand::Word(_), rt::Value::Word(word)) => word,
                        (_, value) => call.value(value),
                    })
                }
                _ => {
                    let args = linked.params.iter().zip(window).map(|(ty, word)| ty.decode(*word, call)).collect();
                    match call.context.enter(linked.itself.get().unwrap(), args) {
                        Ok(Ok(MixedVmOutcome::Returned(value))) => Ok(call.encode(&linked.result, &value)),
                        Ok(Err(failure)) => Err(failure),
                        Err(_) | Ok(Ok(MixedVmOutcome::Suspended(_))) =>
                            Err(call.context.failure(Fault::HostError, linked.step_sites[0].clone())),
                    }
                }
            };
            let (budget, fuel) = call.context.meter();
            *meter = [*budget, *fuel];
            return match outcome {
                Ok(word) => {
                    unsafe { out.write(word) };
                    0
                }
                Err(failure) => {
                    call.failure = Some(failure);
                    11
                }
            };
        }
        FRAME_CALL | TABLE_CALL => {
            let StepPlan::Call {
                name: _,
                args,
                result,
                next,
            } = &linked.steps[left as usize]
            else {
                unreachable!("混合桥调用位点不符")
            };
            let [meter, _, window, _] = unsafe { extra.cast::<[usize; 4]>().read() };
            let meter = unsafe { &mut *(meter as *mut [u64; 2]) };
            let window = unsafe { std::slice::from_raw_parts(window as *const u64, args.len()) };
            let args = args
                .iter()
                .zip(window)
                .map(|(ty, word)| ty.decode(*word, call))
                .collect();
            let (budget, fuel) = call.context.meter();
            [*budget, *fuel] = *meter;
            let entry = linked.callees.get().unwrap()[left as usize]
                .as_ref()
                .unwrap();
            let defer = pc as i64 as i128 == FRAME_CALL;
            let _span = linked.machine_edges[left as usize].as_ref().and_then(|(destination, profile)| {
                if let Some(to_jit) = destination { faux_vm::count::machine_edge(*to_jit); }
                if defer {
                    call.context.measure_child(profile);
                    None
                } else {
                    Some(profile.enter())
                }
            });
            if defer {
                call.deferred = Some((left as usize, args));
                // 复用保存逻辑槽的出口。驱动收到 Call 而非 Suspended，工作仍在本段。
                return 10;
            }
            let outcome = if *next {
                call.context.enter_next(entry, args)
            } else {
                call.context.enter(entry, args)
            }
            .unwrap_or_else(|_| Err(call.context.failure(Fault::HostError, linked.step_sites[left as usize].clone())));
            let (budget, fuel) = call.context.meter();
            *meter = [*budget, *fuel];
            return match outcome {
                Ok(MixedVmOutcome::Returned(value)) => {
                    unsafe { out.write(call.encode(result, &value)) };
                    0
                }
                Ok(MixedVmOutcome::Suspended(child)) => {
                    call.child = Some(child);
                    10
                }
                Err(failure) => {
                    call.failure = Some(failure);
                    11
                }
            };
        }
        _ => {}
    }
    let value = match &linked.steps[pc as usize] {
        StepPlan::Yield | StepPlan::Call { .. } => {
            let layout = linked.saved.as_ref().unwrap();
            let (mask, _) = &layout.points[&(pc as usize)];
            let window = linked.params.iter().enumerate().map(|(index, ty)| {
                let word = unsafe { extra.add(layout.slots.len() + index).read() };
                match ty {
                    Operand::Word(_) => Parked::Word(word),
                    Operand::Composite(_) => Parked::Value(call.values[word as usize].clone()),
                    Operand::Place => Parked::Place(call.places[word as usize].clone()),
                }
            }).chain(std::iter::once(Parked::Word(pc + 1)))
                .chain(layout.slots.iter().enumerate().map(|(index, (ty, _))| {
                    if !mask[index] { return Parked::Word(u64::MAX); }
                    let word = unsafe { extra.add(index).read() };
                    let h = word as usize;
                    match ty {
                        Ty::Value(key) if scalar(&linked.layouts[key]) => Parked::Word(word),
                        Ty::Value(_) | Ty::Maybe(_) => Parked::Value(call.values[h].clone()),
                        Ty::Inout(_) | Ty::ReadOnly(_) => Parked::Place(call.places[h].clone()),
                        Ty::InputCursor(_) => Parked::Inputs(call.inputs[h].clone()),
                        Ty::FrozenCursor(_) => Parked::Frozen(call.frozen[h].0, call.frozen[h].1),
                        Ty::ArrayCursor(..) => Parked::Array(call.places[call.arrays[h].0].clone(), call.arrays[h].1),
                        Ty::EntityCursor(_) | Ty::QueryCursor(..) | Ty::Cursor(_) => Parked::Query(call.queries[h].clone()),
                    }
                })).collect();
            call.parked = Some(window);
            return 0;
        }
        StepPlan::Constant(value) => *value,
        StepPlan::Const { layout, value } => match &call.linked.layouts[layout] {
            // 注册表条目编号要在会话编号表里解析；标量按语义位宽截断。
            Layout::RegistryId(_) => call.codec().entry(value.as_str().unwrap()).into(),
            layout if scalar(layout) => encode_word(layout, value),
            _ => call.value(call.codec().to_value(layout, value)),
        },
        StepPlan::Resource(id) => call.place(rt::Place {
            root: rt::Root::Resource(*id),
            path: vec![],
        }),
        StepPlan::OpenQuery { required, without, pairs } => {
            let required = required.iter().map(String::as_str).collect::<Vec<_>>();
            let without = without.iter().map(String::as_str).collect::<Vec<_>>();
            let mut world = call.context.world();
            let cursor = if *pairs { world.query_pairs(&required, &without) } else { world.query(&required, &without) }.expect("已链接的查询项不存在");
            let handle = call.queries.len() as u64;
            call.queries.push(cursor);
            handle
        }
        StepPlan::AdvanceEntity => {
            let entity = call.context.world().advance(&mut call.queries[left as usize]).unwrap();
            call.optional(entity.map(rt::Value::Word))
        }
        StepPlan::Row => {
            let Some([Some((_, mut places)), _]) = call.context.world().advance_rows(&mut call.queries[left as usize]).unwrap() else { return 8; };
            call.place(places.pop().unwrap())
        }
        StepPlan::AdvanceQuery(outputs, width) => {
            let Some(rows) = call.context.world().advance_rows(&mut call.queries[left as usize]).unwrap() else { return 8; };
            for output in outputs {
                let index = match output { QueryOutput::Entity(index) | QueryOutput::Required(index, _) | QueryOutput::Optional(index, _) => *index };
                let (entity, places) = rows[index / width].as_ref().unwrap();
                let word = match output {
                    QueryOutput::Entity(_) => *entity,
                    QueryOutput::Required(_, required) => call.place(places[*required].clone()),
                    QueryOutput::Optional(_, key) => {
                        let world = call.context.world();
                        let value = world.component(*entity, key).ok().map(|place| world.read(&place).unwrap());
                        call.optional(value)
                    }
                };
                unsafe { out.add(index).write(word) };
            }
            return 0;
        }
        StepPlan::Equal(operand, negate) => (call.read_value(operand, left) == call.read_value(operand, right)) as u64 ^ u64::from(*negate),
        StepPlan::Snapshot => match call.context.capture_snapshot() {
            Ok(handle) => handle,
            Err(_) => return super::super::HOST_ERROR,
        },
        StepPlan::OpenArray => {
            let place = left as usize;
            if let Err(fault) = call.context.world().collection_len(&call.places[place]) { return world_fault(fault); }
            let handle = call.arrays.len();
            call.arrays.push((place, 0));
            handle as u64
        }
        StepPlan::AdvanceArray => {
            let (place, index) = call.arrays[left as usize];
            let world = call.context.world();
            let len = match world.collection_len(&call.places[place]) {
                Ok(len) => len,
                Err(fault) => return world_fault(fault),
            };
            if index >= len { return 8; }
            let place = match world.project(&call.places[place], rt::Step::Index(index)) {
                Ok(place) => place,
                Err(fault) => return world_fault(fault),
            };
            call.arrays[left as usize].1 += 1;
            call.place(place)
        }
        StepPlan::Host(kind, args, output) => {
            use Builtin::*;
            let decode = |index: usize, raw| {
                let MixedArgument::Value(value) = args[index].decode(raw, call) else { unreachable!() };
                value
            };
            let first = decode(0, left);
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            let value = match kind {
                EntryName | SaveSlot | IssueTicket => first,
                TextCodes => faux_exec::builtin::codes(&first),
                TextFromCodes => faux_exec::builtin::from_codes(&first),
                Print => { call.context.effect(MixedEffect::Print(text(&first))); json!({}) }
                WriteSave => {
                    let slot = text(&decode(1, right));
                    let handle = unsafe { extra.read() };
                    let snap = call.context.take_snapshot(handle).map(Box::new);
                    call.context.effect(MixedEffect::Save(text(&first), slot, snap));
                    json!({})
                }
                TextLength => json!(first.as_str().unwrap().chars().count() as i32),
                TextTake => json!(first.as_str().unwrap().chars().take((right as i32).max(0) as usize).collect::<String>()),
                TextDrop => json!(first.as_str().unwrap().chars().skip((right as i32).max(0) as usize).collect::<String>()),
                TextContains => json!(first.as_str().unwrap().contains(decode(1, right).as_str().unwrap())),
                TextConcat => json!(text(&first) + &text(&decode(1, right))),
                Format => {
                    let number = match &args[0] { Operand::Word(layout) => Number::of(layout), _ => None };
                    match number {
                        Some(Number::Integer { .. }) => json!(first.to_string()),
                        Some(number) => {
                            let Ok(digits) = usize::try_from(right as i32) else { return 1; };
                            if digits as u64 > unsafe { extra.read() } { return 3; }
                            let raw = match number {
                                Number::Fix => first.as_i64().unwrap() as f64 / (1u64 << 32) as f64,
                                Number::F32 => f32::from_bits(first.as_u64().unwrap() as u32) as f64,
                                Number::F64 => f64::from_bits(first.as_u64().unwrap()),
                                _ => unreachable!(),
                            };
                            json!(format!("{raw:.digits$}"))
                        }
                        None if first.is_string() => first,
                        None => json!(first.as_bool().unwrap().to_string()),
                    }
                }
                PanelText | FillCell => {
                    let second = decode(1, right);
                    let value = if *kind == FillCell {
                        let color = decode(2, unsafe { extra.read() });
                        let fields = ["0", "1", "2"].map(|field| Number::F64.to_dump(&color[field]));
                        json!({"call":faux_exec::ir::OVERLAY_FILL_CELL,"args":[first,second,fields]})
                    } else { json!({"call":faux_exec::ir::OVERLAY_PANEL_TEXT,"args":[first,second]}) };
                    call.context.effect(MixedEffect::Overlay(faux_vm::Overlay::Call(value)));
                    json!({})
                }
                ColorRgb | ColorMix => {
                    let third = unsafe { extra.read() };
                    let narrow = |bits| f32::from_bits(bits as u32) as f64;
                    let fields = if *kind == ColorRgb {
                        [narrow(left), narrow(right), narrow(third)]
                    } else {
                        let other = decode(1, right);
                        let weight = narrow(third);
                        ["0", "1", "2"].map(|field| {
                            let lhs = f64::from_bits(first[field].as_u64().unwrap());
                            let rhs = f64::from_bits(other[field].as_u64().unwrap());
                            lhs + (rhs - lhs) * weight
                        })
                    }.map(f64::to_bits);
                    json!({"0":fields[0],"1":fields[1],"2":fields[2]})
                }
                Abs => {
                    let Operand::Word(layout) = &args[0] else { unreachable!() };
                    let Ok(value) = Number::of(layout).unwrap().abs(&first) else { return 1; };
                    value
                }
                _ => unreachable!("宿主操作尚未链接"),
            };
            let value = call.codec().to_value(output, &value);
            match value { rt::Value::Word(word) => word, value => call.value(value) }
        }
        StepPlan::ExternCall {
            name,
            params,
            args,
            dst_layout,
            result,
            is_unit,
        } => {
            let mut arg_values = Vec::with_capacity(args.len());
            for (index, (arg_layout, operand)) in params.iter().zip(args).enumerate() {
                let raw = unsafe { *extra.add(index) };
                let value = call.read_value(operand, raw);
                arg_values.push(call.codec().normalize_extern_value(arg_layout, value));
            }
            let site = faux_exec::external::Call { name, params, result: dst_layout };
            match call.context.call_extern(site, &arg_values) {
                Some(Ok(val)) => {
                    if !call.context.value_fits(&val, dst_layout) {
                        return super::super::HOST_ERROR;
                    }
                    let native_val = call.codec().denormalize_for_native(dst_layout, val);
                    match result {
                        Operand::Word(_) => {
                            let rt::Value::Word(bits) = native_val else {
                                return super::super::HOST_ERROR;
                            };
                            bits
                        }
                        Operand::Composite(_) => call.value(native_val),
                        Operand::Place => unreachable!("外部调用返回值不是位置"),
                    }
                }
                Some(Err(_)) => return super::super::HOST_ERROR,
                None => {
                    if *is_unit {
                        call.context
                            .effect(MixedEffect::HostRequest(faux_vm::HostRequest::new(
                                name.clone(), arg_values, params.clone(), dst_layout,
                            )));
                        call.value(rt::Value::Record(BTreeMap::new()))
                    } else {
                        return super::super::HOST_ERROR;
                    }
                }
            }
        }
        StepPlan::Queue { args, delayed, .. } => {
            let args = args.iter().enumerate().map(|(index, operand)| {
                operand.decode(unsafe { extra.add(index).read() }, call)
            }).collect();
            let entry = linked.callees.get().unwrap()[pc as usize].as_ref().unwrap();
            return enqueue(call.context, entry, args, delayed.then_some(left as i32));
        }
        StepPlan::Emit(layout, operand) => {
            let MixedArgument::Value(value) = operand.decode(left, call) else { unreachable!() };
            call.context.emit(layout, &value);
            return 0;
        }
        StepPlan::Events(layout, output) => {
            let events = call.context.events(layout);
            call.value(call.codec().to_value(output, &events))
        }
        StepPlan::OpenInputs(layout) => {
            let codec = call.codec();
            let values = call.context.inputs(layout).map(|value| codec.to_value(layout, value)).collect::<Vec<_>>();
            let handle = call.inputs.len();
            call.inputs.push(values.into_iter());
            handle as u64
        }
        StepPlan::AdvanceInput(operand) => {
            let Some(value) = call.inputs[left as usize].next() else { return 8; };
            match (operand, value) {
                (None, _) => return 0,
                (Some(Operand::Word(_)), rt::Value::Word(word)) => word,
                (Some(Operand::Composite(_)), value) => call.value(value),
                _ => unreachable!("输入值与执行形不符"),
            }
        }
        StepPlan::ProbeIndex(layout) => match call.probe(left, index(layout, right).map(rt::Step::Index)) {
            Ok(handle) => handle,
            Err(status) => return status,
        },
        StepPlan::ProbeKey(key) => {
            let key = key.decode(call, right);
            match call.probe(left, Some(rt::Step::Key(key))) {
                Ok(handle) => handle,
                Err(status) => return status,
            }
        }
        StepPlan::Array(kind, operand) => {
            let operand = operand.as_ref().map(|operand| call.read_value(operand, right));
            let place = &call.places[left as usize];
            let mut world = call.context.world();
            let value = match kind {
                Builtin::ArrayLength | Builtin::MapLength => match world.collection_len(place) {
                    Ok(len) => match u32::try_from(len) {
                        Ok(len) => Ok((Some(u64::from(len)), None)),
                        Err(_) => return 1,
                    },
                    Err(fault) => Err(fault),
                },
                Builtin::ArrayContains => world.array_contains(place, operand.as_ref().unwrap()).map(|value| (Some(u64::from(value)), None)),
                Builtin::ArrayFirst => world.array_first(place).map(|value| (None, value)),
                Builtin::ArrayPop => world.array_pop(place).map(|value| (None, value)),
                Builtin::ArrayPush => world.array_push(place, operand.unwrap()).map(|()| (None, None)),
                Builtin::ArrayClear => world.edit(place, &rt::Edit::Clear).map(|_| (None, None)),
                _ => unreachable!(),
            };
            match value {
                Ok((Some(word), _)) => word,
                Ok((None, value)) if matches!(kind, Builtin::ArrayFirst | Builtin::ArrayPop) => call.optional(value),
                Ok((None, _)) => call.value(rt::Value::Record(Default::default())),
                Err(fault) => return world_fault(fault),
            }
        }
        StepPlan::MapRemove(key) => {
            let edit = rt::Edit::Remove(key.decode(call, right));
            let removed = call
                .context
                .world()
                .edit(&call.places[left as usize], &edit);
            match removed {
                Ok(value) => call.optional(value),
                Err(fault) => return world_fault(fault),
            }
        }
        StepPlan::PackSum(tag, operand) => call.value(rt::Value::Case(*tag, Box::new(call.read_value(operand, left)))),
        StepPlan::IsCase(tag) => u64::from(matches!(&call.values[left as usize], rt::Value::Case(actual, _) if actual == tag)),
        StepPlan::Spawn => match call.context.world().spawn() {
            Ok(entity) => entity,
            Err(fault) => return bridge_fault(fault),
        },
        StepPlan::Destroy => { call.context.world().destroy(left); return 0; }
        StepPlan::Attach(key, operand, entity) => {
            let MixedArgument::Value(value) = operand.decode(right, call) else { unreachable!() };
            return match entity {
                Some(born) => call.context.world().install_fixed(*born, key, &value),
                None => call.context.world().attach(left, key, &value),
            }.err().map_or(0, bridge_fault);
        }
        StepPlan::Detach(key, entity) => return match entity {
            Some(born) => call.context.world().detach_fixed(*born, key),
            None => call.context.world().detach(left, key),
        }.err().map_or(0, bridge_fault),
        StepPlan::OpenFrozen(_) => {
            let handle = call.frozen.len();
            call.frozen.push((pc as usize, 0));
            handle as u64
        }
        StepPlan::AdvanceFrozen(operand) => {
            let (origin, index) = &mut call.frozen[left as usize];
            let StepPlan::OpenFrozen(values) = &linked.steps[*origin] else { unreachable!() };
            let Some(value) = values.get(*index) else { return 8; };
            *index += 1;
            match (operand, value) {
                (None, _) => return 0,
                (Some(Operand::Word(_)), rt::Value::Word(word)) => *word,
                (Some(Operand::Composite(_)), value) => call.value(value.clone()),
                _ => unreachable!("冻结表值与执行形不符"),
            }
        }
        StepPlan::Adjust(src, dst, terms, conditional) => {
            // 原生 scratch 与解释器 flags 都由这条指令的条件表确定长度。
            if right != conditional.len() as u64 || (right != 0 && extra.is_null()) {
                return 5;
            }
            let [Some(delta), Some(scale), floor, cap] = terms.as_ref() else { unreachable!() };
            let value = decode_word(src, left);
            let active = conditional.iter().enumerate().filter(|(i, _)| unsafe { *extra.add(*i) } != 0)
                .map(|(_, term)| term.clone());
            match Number::of(src).unwrap().adjust_enabled(&value, delta, scale, floor.clone(), cap.clone(), active) {
                Ok(value) => encode_word(dst, &value),
                Err(_) => return 1,
            }
        }
        StepPlan::TryRead => {
            let value = call.context.world().read(&call.places[left as usize]).ok();
            call.value(value.map_or_else(|| rt::Value::Record(Default::default()), |v| rt::Value::Case(0, Box::new(v))))
        }
        StepPlan::EntityComponent(name, probe, fixed) => match call.context.world().component(fixed.unwrap_or(left), name) {
            Ok(place) => call.place(place),
            Err(_) => return if *probe { 8 } else { 5 },
        },
        StepPlan::ProbeComponent(name) => {
            let world = call.context.world();
            let value = world.component(left, name).ok().map(|place| world.read(&place).unwrap());
            call.optional(value)
        }
        StepPlan::Field { id, result } => {
            if right == 1 {
                let rt::Value::Record(fields) = &call.values[left as usize] else {
                    unreachable!("字段源值不是记录")
                };
                match (result.as_ref().unwrap(), &fields[id]) {
                    (Operand::Word(_), rt::Value::Word(word)) => {
                        unsafe { out.write(*word) };
                        return 0;
                    }
                    (Operand::Composite(_), value) => {
                        let handle = call.value(value.clone());
                        unsafe { out.write(handle) };
                        return 0;
                    }
                    _ => unreachable!("字段值与执行形不符"),
                }
            }
            if right == 2
                && let Some(result) = call.region_word(left, Some(*id), None)
            {
                return match result {
                    Ok(value) => {
                        unsafe { out.write(value) };
                        0
                    }
                    Err(_) => 5,
                };
            }
            let world = call.context.world();
            let Ok(projected) = world.project(&call.places[left as usize], rt::Step::Field(*id))
            else {
                return 5;
            };
            match right {
                0 => call.place(projected),
                2 => match world.load_place_word(&projected) {
                    Ok(value) => value,
                    Err(_) => return 5,
                },
                _ => unreachable!("混合字槽桥不接私有记录"),
            }
        }
        StepPlan::Case(tag) => match call.project(left, rt::Step::Case(*tag)) {
            Ok(handle) => handle,
            Err(_) => return 5,
        },
        StepPlan::Index(layout) => {
            let Some(index) = index(layout, right) else {
                return super::super::STACK_INDEX_BOUNDS;
            };
            match call.project(left, rt::Step::Index(index)) {
                Ok(handle) => handle,
                Err(_) => return call.missing(left, super::super::STACK_INDEX_BOUNDS),
            }
        }
        StepPlan::Key(key) => match call.project(left, rt::Step::Key(key.decode(call, right))) {
            Ok(handle) => handle,
            Err(_) => return call.missing(left, super::super::MISSING_KEY),
        },
        StepPlan::KeyPlace(key) => {
            let key = key.decode(call, right);
            let place = call.context.world().key_place(&call.places[left as usize], key);
            match place {
                Ok(place) => call.place(place),
                Err(fault) => return world_fault(fault),
            }
        }
        StepPlan::ProbePlace(step) => {
            let step = match step {
                ProbeStep::Here => None,
                ProbeStep::Field(id) => Some(rt::Step::Field(*id)),
                ProbeStep::Case(tag) => Some(rt::Step::Case(*tag)),
                ProbeStep::Index(layout) => match index(layout, right) {
                    Some(index) => Some(rt::Step::Index(index)),
                    None => return 8,
                },
                ProbeStep::Key(key) => Some(rt::Step::Key(key.decode(call, right))),
            };
            let source = call.places[left as usize].clone();
            let found = match step {
                None => call.context.world().check_place(&source).map(|()| source),
                Some(step) => call.context.world().project(&source, step),
            };
            match found {
                Ok(place) => call.place(place),
                Err(_) => return 8,
            }
        }
        StepPlan::MapKeys(array) => {
            let stored = call.context.world().map_keys(&call.places[left as usize]);
            match stored {
                Ok(stored) => call.value(call.codec().sorted_keys(array, stored)),
                Err(fault) => return world_fault(fault),
            }
        }
        StepPlan::RegistryLookup { rows, result } => {
            let value = &rows[&(left as u32)];
            match (result, value) {
                (Operand::Word(_), rt::Value::Word(word)) => *word,
                (Operand::Composite(_), value) => call.value(value.clone()),
                _ => unreachable!("注册表行值与布局不符"),
            }
        }
        StepPlan::Local { layout, input } => {
            let MixedArgument::Value(value) = input.decode(left, call) else {
                unreachable!("局部位置初始值不是值")
            };
            let Ok(place) = call.context.local_place(layout, &value) else {
                return super::super::HOST_ERROR;
            };
            call.place(place)
        }
        StepPlan::PackRecord(fields) => {
            let fields = fields
                .iter()
                .enumerate()
                .map(|(index, (id, operand))| {
                    (*id, call.read_value(operand, unsafe { *extra.add(index) }))
                })
                .collect();
            call.value(rt::Value::Record(fields))
        }
        StepPlan::Read(Operand::Word(_)) => {
            match call.region_word(left, None, None).unwrap_or_else(|| {
                call.context
                    .world()
                    .load_place_word(&call.places[left as usize])
            }) {
                Ok(value) => value,
                Err(_) => return 5,
            }
        }
        StepPlan::TakeLocal(layout, operand) => {
            match call.context.take_local(&call.places[left as usize], layout) {
                Ok(value) => call.encode(operand, &value),
                Err(fault) => return bridge_fault(fault),
            }
        }
        StepPlan::Read(Operand::Composite(_)) => {
            let value = call.context.world().read(&call.places[left as usize]);
            match value {
                Ok(value) => call.value(value),
                Err(_) => return 5,
            }
        }
        StepPlan::Write(Operand::Word(_)) => {
            if let Some(result) = call.region_word(left, None, Some(right)) {
                return if result.is_ok() { 0 } else { 5 };
            }
            return if call
                .context
                .world()
                .store_place_word(&call.places[left as usize], right)
                .is_ok()
            {
                0
            } else {
                5
            };
        }
        StepPlan::Write(Operand::Composite(_)) => {
            let edit = rt::Edit::Write(call.values[right as usize].clone());
            return match call
                .context
                .world()
                .edit(&call.places[left as usize], &edit)
            {
                Ok(_) => 0,
                Err(_) => 5,
            };
        }
        StepPlan::Edit(operation) => {
            let edit = match operation {
                ContainerEdit::Put(key, operand) => rt::Edit::Put(
                    key.decode(call, right),
                    call.read_value(operand, unsafe { extra.read() }),
                ),
                ContainerEdit::Remove(key) => rt::Edit::Remove(key.decode(call, right)),
                ContainerEdit::Insert(layout, operand) => {
                    let Some(index) = index(layout, right) else {
                        return 5;
                    };
                    rt::Edit::Insert(index, call.read_value(operand, unsafe { extra.read() }))
                }
                ContainerEdit::Erase(layout) => {
                    let Some(index) = index(layout, right) else {
                        return 5;
                    };
                    rt::Edit::Erase(index)
                }
                ContainerEdit::Sort => rt::Edit::Sort,
                ContainerEdit::Clear => rt::Edit::Clear,
            };
            return match call
                .context
                .world()
                .edit(&call.places[left as usize], &edit)
            {
                Ok(_) => 0,
                Err(fault) => world_fault(fault),
            };
        }
        _ => unreachable!("混合桥操作位点不符"),
    };
    unsafe { out.write(value) };
    0
}

#[cfg(test)]
mod tests;
