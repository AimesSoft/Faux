//! 优化形到托管区域 C 的发射器。

use super::{Emitter, Lowering, Slot, StaticData, WorldPlace, intern, int_type, float_double, order_key, wide};
use faux_exec::{
    abi::{Id, Layout, Ty},
    ir::{Op as ExecOp, Program, Step},
    model::Fault,
    number::{Number, NumericOp, Overflow},
};
use faux_mid::ir::*;
use faux_runtime::{Kind, RuntimeIds};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Debug)]
struct PlaceRep {
    slot: Slot,
    alive: Option<String>,
    whole: bool,
}

#[derive(Clone, Debug)]
enum Rep {
    Scalar(String),
    Place(PlaceRep),
    Opaque(Slot),
}

/// 把文本里整词的 `name` 换成 `new`；没有出现时没有结果。
fn rename_word(text: &str, name: &str, new: &str) -> Option<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    let mut found = false;
    while let Some(at) = rest.find(name) {
        let end = at + name.len();
        let whole = !rest[..at].ends_with(word) && !rest[end..].starts_with(word);
        out.push_str(&rest[..at]);
        out.push_str(if whole { new } else { name });
        found |= whole;
        rest = &rest[end..];
    }
    out.push_str(rest);
    found.then_some(out)
}

impl Rep {
    fn scalar(&self) -> Result<&str, String> {
        match self {
            Self::Scalar(value) => Ok(value),
            other => Err(format!("SSA 标量用了非标量表示：{other:?}")),
        }
    }

    fn place(&self) -> Result<&PlaceRep, String> {
        match self {
            Self::Place(place) => Ok(place),
            other => Err(format!("SSA 位置用了非位置表示：{other:?}")),
        }
    }

}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PhiMeta {
    Words,
    World { kind: Kind, path: Vec<u32> },
    Table { rows: usize },
    Cursor(usize),
    Frozen { items: usize },
    Element(usize),
    Buffer(usize),
    BufferElement(usize),
    TableRef { function: String, pc: usize, path: usize },
    FrozenRef { function: String, pc: usize },
    Input,
    Key { kind: Kind, path: Vec<u32> },
    ArrayCursor(usize),
}

struct PhiInfo {
    meta: PhiMeta,
    alive: bool,
    whole: bool,
}

impl Emitter<'_> {
    /// 逐层查看经过的布局，查到的都记为依赖。
    fn region_flat(&self, layout: &str) -> bool {
        match self.layout(layout) {
            Layout::Record(fields) => fields.values().all(|field| self.region_flat(field)),
            Layout::Array(_) | Layout::FixedArray(..) | Layout::Map(..)
            | Layout::Sum(_) | Layout::Text | Layout::SaveTicket => false,
            _ => true,
        }
    }

    fn resource_root_linkable(&self, layout: &str) -> bool {
        match self.layout(layout) {
            Layout::Record(fields) => {
                // 先看不会被模组扩展的成员：有一个成立就不必查看（也不依赖）记录与和型成员。
                let nested = |field: &&String| {
                    matches!(self.program.config.layouts[*field], Layout::Record(_) | Layout::Sum(_))
                };
                fields.is_empty()
                    || fields.values().filter(|field| !nested(field))
                        .chain(fields.values().filter(nested))
                        .any(|field| self.resource_root_linkable(field))
            }
            Layout::Array(_) | Layout::FixedArray(..) => true,
            Layout::Sum(fields) => fields.values().all(|field| self.region_flat(field)),
            _ => self.region_flat(layout),
        }
    }
}

struct Edge {
    from: BlockId,
    to: BlockId,
    args: Option<Vec<ValueId>>,
    exit: Option<Exit>,
}

mod physical;

struct OptimizedEmitter<'a> {
    legacy: Emitter<'a>,
    function: &'a Function,
    body: String,
    declared: String,
    phis: BTreeMap<ValueId, PhiInfo>,
    rows: Vec<Vec<(u64, Value)>>,
    frozen: Vec<Vec<Value>>,
    paths: Vec<Vec<String>>,
    functions: Vec<String>,
    phys: physical::Physical,
    /// 封闭镜像里有区域入口的函数；调用它们以外的函数不能编成区域内调用。共享镜像由会话选版决定，不限。
    callees: Option<&'a BTreeSet<String>>,
    /// 带断言陷阱：已证明的断言与省去的访问检查在原处复验。
    traps: bool,
    /// 要发射的指令结果；其余没有效果的指令（只被断言用到的条件及其上游）不发射。
    needed: BTreeSet<ValueId>,
}

impl Lowering {
    pub(crate) fn compile_optimized(
        program: &Program,
        module: &Module,
        ids: &RuntimeIds,
        target: &str,
        index: usize,
        root: bool,
        tabled: bool,
        callees: Option<&BTreeSet<String>>,
        shared: &mut StaticData,
    ) -> Result<Self, String> {
        let symbol = format!("n6_hosted_{index}");
        let mut probe_data = shared.clone();
        let physical = super::super::physical_enabled();
        let (phis, rows, frozen, paths, functions, probe_physical) = {
            let mut probe = OptimizedEmitter::new(program, module, ids, target, index, root, tabled,
                &mut probe_data.strings, probe_data.sites.len())?;
            probe.phys.enabled = physical;
            probe.callees = callees;
            probe.emit_duplicated()?;
            (probe.phis, probe.rows, probe.frozen, probe.paths, probe.functions, probe.phys)
        };
        let mut emitter = OptimizedEmitter::new(program, module, ids, target, index, root, tabled,
            &mut shared.strings, shared.sites.len())?;
        emitter.phis = phis;
        emitter.rows = rows;
        emitter.frozen = frozen;
        emitter.paths = paths;
        emitter.functions = functions;
        emitter.phys.enabled = physical;
        emitter.callees = callees;
        // 展开进本入口的被调者：会话选版要求它们的执行形没被改过。
        emitter.legacy.image.frames.clone_from(&emitter.function.frames);
        emitter.legacy.image.inlined = emitter.function.frames.iter().skip(1).map(|frame| frame.region.clone()).collect();
        if physical {
            emitter.phys.plan(emitter.function, &probe_physical);
        }
        let source = emitter.emit()?;
        let buf_epochs = if emitter.legacy.image.buffers.is_empty() {
            String::new()
        } else {
            format!("    uint64_t buf_epoch[{}] = {{0}};\n    (void)buf_epoch;\n", emitter.legacy.image.buffers.len())
        };
        emitter.legacy.image.source = format!(
            "\nN6_EXPORT uint32_t {symbol}(const N3RegionContextV2 *ctx, void *data) {{\n    const N6Call *call = data;\n    const N6Entry *entry = call->entry;\n    size_t active = SIZE_MAX;\n    const uint64_t n6_metered = call->metered != 0;\n    (void)n6_metered;\n{buf_epochs}{}{}return N3_OK;\n}}\n",
            emitter.declared, source
        );
        let mut consulted = emitter.legacy.consulted.take();
        let image = &emitter.legacy.image;
        consulted.extend(image.params.iter().chain([&image.result]).cloned());
        consulted.extend(image.installs.iter().map(|(_, _, layout)| layout.clone()));
        consulted.extend(image.array_ops.iter().map(|(_, _, layout)| layout.clone()));
        consulted.extend(image.formats.iter().cloned());
        for ext in &image.externs {
            consulted.extend(ext.arg_layouts.iter().map(|(layout, _)| layout.clone()));
            consulted.insert(ext.ret_layout.clone());
        }
        emitter.legacy.image.layouts = super::shapes(program, consulted, emitter.legacy.peeked.take());
        if tabled {
            emitter.legacy.image.fill(program, ids, emitter.legacy.strings, &mut super::ArrayConstants::default(), &BTreeSet::new())?;
        }
        shared.sites.extend(emitter.legacy.sites);
        Ok(emitter.legacy.image)
    }
}

impl<'a> OptimizedEmitter<'a> {
    fn new(
        program: &'a Program,
        module: &'a Module,
        ids: &'a RuntimeIds,
        target: &'a str,
        index: usize,
        root: bool,
        tabled: bool,
        strings: &'a mut Vec<String>,
        site_base: usize,
    ) -> Result<Self, String> {
        let region = program.regions.get(target).ok_or("没有执行形")?;
        let function = module.functions.get(target).ok_or("没有优化形")?;
        let symbol = format!("n6_hosted_{index}");
        let traps = super::super::assume_traps();
        let mut legacy = Emitter {
            handles: false,
            caches: String::new(),
            calls: false,
            guarded: false,
            facts: Default::default(),
            program,
            ids,
            serial: 0,
            stack: vec![],
            site: String::new(),
            strings,
            site_base,
            sites: vec![],
            consulted: Default::default(),
            peeked: Default::default(),
            image: Lowering {
                target: target.into(),
                root,
                symbol,
                source: String::new(),
                fields: vec![],
                components: vec![],
                sums: vec![],
                arrays: vec![],
                reads_arrays_only: true,
                queries: vec![],
                paths: vec![],
                accesses: vec![],
                array_ops: vec![],
                spans: vec![],
                installs: vec![],
                formats: vec![],
                events: vec![],
                externs: vec![],
                calls: vec![],
                callee_facts: vec![],
                guards: vec![],
                buffers: vec![],
                inputs: None,
                inlined: BTreeSet::new(),
                frames: vec![],
                tabled,
                data: vec![],
                optional_tags: None,
                params: vec![],
                param_words: 0,
                result: region.header.signature.result.clone(),
                result_words: 0,
                layouts: BTreeMap::new(),
            },
        };
        for (_, ty) in &region.header.signature.params {
            let Ty::Value(layout) = ty else { return Err("区域调用入口的参数须为值".into()) };
            legacy.image.param_words += legacy.width(layout)?;
            legacy.image.params.push(layout.clone());
        }
        legacy.image.result_words = legacy.width(&region.header.signature.result)?;
        Ok(Self {
            legacy,
            function,
            body: String::new(),
            declared: String::new(),
            phis: BTreeMap::new(),
            rows: vec![],
            frozen: vec![],
            paths: vec![],
            functions: vec![],
            phys: Default::default(),
            callees: None,
            traps,
            needed: needed_values(function, traps),
        })
    }
}

impl OptimizedEmitter<'_> {
    fn emit(&mut self) -> Result<String, String> {
        let edges = self.edges()?;
        let mut incoming: BTreeMap<BlockId, Vec<usize>> = BTreeMap::new();
        for (index, edge) in edges.iter().enumerate() {
            incoming.entry(edge.to).or_default().push(index);
        }
        for block in &self.function.blocks {
            for (id, ty) in &block.params {
                if matches!(ty, Type::Word(_) | Type::Bits) {
                    let name = self.value_name(*id);
                    writeln!(self.declared, "uint64_t {name};").unwrap();
                } else {
                    writeln!(self.declared, "N6Phi {};", self.phi_name(*id)).unwrap();
                }
            }
        }
        writeln!(self.body, "n6_entry:;\n").unwrap();
        let mut param_index = 0;
        for (param, ty) in &self.function.blocks[0].params {
            if matches!(ty, Type::Word(_) | Type::Bits) {
                writeln!(self.body, "{} = call->params[{param_index}];", self.value_name(*param)).unwrap();
                param_index += 1;
            }
        }
        writeln!(self.body, "goto {};\n", self.block_label(BlockId(0))).unwrap();
        // 值的表示在整个函数里有效：SSA 值的定义支配它的每次使用，C 名字都在函数作用域。
        // 块按逆后序发射：定义先于使用，每个块的前向前驱都已发射，只有回边的前驱在后面。
        let mut env = BTreeMap::new();
        for block in reverse_postorder(self.function) {
            let Some(entries) = incoming.get(&block.id) else { continue };
            let current = entries[0];
            writeln!(self.body, "{}:;\n", self.block_label(block.id)).unwrap();
            for (param, ty) in &block.params {
                let rep = if matches!(ty, Type::Word(_) | Type::Bits) {
                    Rep::Scalar(self.value_name(*param))
                } else {
                    self.load_phi(*param, ty)?
                };
                env.insert(*param, rep);
            }
            if self.phys.enabled {
                let params: Vec<String> = block.params.iter().map(|(id, _)| self.phi_name(*id)).collect();
                self.phys.enter(block.id, entries, &edges, &params);
            }
            self.block(block, &edges, current, &mut env)?;
        }
        writeln!(self.body, "n6_return:;\n").unwrap();
        let body = std::mem::take(&mut self.body);
        Ok(if self.phys.enabled { self.phys.fill(&body) } else { body })
    }

    /// 发射块体与终结指令。效果表登记为回调的指令之后全部地址值失效。
    fn block(&mut self, block: &Block, edges: &[Edge], current: usize, env: &mut BTreeMap<ValueId, Rep>) -> Result<(), String> {
        for inst in &block.body {
            if !self.emits(inst) { continue; }
            let reps = self.inst(inst, env)?;
            if faux_mid::effects::effect(&inst.op).callback {
                self.clobber();
            }
            for ((result, _), rep) in inst.results.iter().zip(reps) {
                env.insert(*result, rep);
            }
        }
        // 终结指令里的回调（调用、原样终结）发生在跳向后继之前；之间不用地址值，在这里杀死即可。
        if faux_mid::effects::term_effect(&block.end.term).callback {
            self.clobber();
        }
        self.term(&block.end, edges, current, env)
    }

    /// 这条指令要不要发射：断言只在带陷阱时；没有效果的指令只在结果有人用时。
    fn emits(&self, inst: &Inst) -> bool {
        match &inst.op {
            Op::Assume(..) => self.traps,
            op if skippable(op) => inst.results.iter().any(|(value, _)| self.needed.contains(value)),
            _ => true,
        }
    }

    fn emit_duplicated(&mut self) -> Result<String, String> {
        let edges = self.edges()?;
        let mut incoming: BTreeMap<BlockId, Vec<usize>> = BTreeMap::new();
        for (index, edge) in edges.iter().enumerate() {
            incoming.entry(edge.to).or_default().push(index);
        }
        let mut env = BTreeMap::new();
        for block in reverse_postorder(self.function) {
            let Some(entries) = incoming.get(&block.id) else { continue };
            for &edge in entries {
                let label = self.edge_label(edge);
                writeln!(self.body, "{label}:;\n").unwrap();
                let mut param_index = 0;
                for (param, ty) in &block.params {
                    let rep = if matches!(ty, Type::Word(_) | Type::Bits) {
                        let name = self.value_name(*param);
                        if edge == 0 {
                            writeln!(self.body, "{name} = call->params[{param_index}];").unwrap();
                            param_index += 1;
                        }
                        Rep::Scalar(name)
                    } else {
                        self.load_phi(*param, ty)?
                    };
                    env.insert(*param, rep);
                }
                if self.phys.enabled {
                    self.phys.enter_probe(block.id);
                }
                self.block(block, &edges, edge, &mut env)?;
            }
        }
        writeln!(self.body, "n6_return:;\n").unwrap();
        Ok(std::mem::take(&mut self.body))
    }

    fn edges(&self) -> Result<Vec<Edge>, String> {
        let mut edges = vec![Edge {
            from: BlockId(0),
            to: BlockId(0),
            args: Some(self.function.blocks[0].params.iter().map(|(id, _)| *id).collect()),
            exit: None,
        }];
        for block in &self.function.blocks {
            let mut push = |target: &Target| {
                edges.push(Edge { from: block.id, to: target.block, args: Some(target.args.clone()), exit: None });
            };
            match &block.end.term {
                Term::Br(_, yes, no) => { push(yes); push(no); }
                Term::Jump(target) | Term::Call { next: target, .. } | Term::Next { next: target, .. } => push(target),
                Term::Yield { .. } => return Err("优化形入口不能让出".into()),
                Term::Ret(_) => (),
                Term::RawTerm { normal, exhausted, .. } => {
                    edges.push(Edge { from: block.id, to: normal.target.block, args: None, exit: Some(normal.clone()) });
                    edges.push(Edge { from: block.id, to: exhausted.target.block, args: None, exit: Some(exhausted.clone()) });
                }
            }
        }
        Ok(edges)
    }

    fn edge_label(&self, edge: usize) -> String {
        if edge == 0 { "n6_b0_entry".into() } else { format!("n6_edge_{edge}") }
    }

    fn block_label(&self, block: BlockId) -> String {
        format!("n6_block_{}", block.0)
    }

    fn value_name(&self, id: ValueId) -> String { format!("n6_v{}", id.0) }
    fn phi_name(&self, id: ValueId) -> String { format!("n6_phi{}", id.0) }

    fn result_name(&mut self, id: ValueId) -> String {
        let name = self.legacy.fresh("ssa");
        format!("{name}_{}", id.0)
    }

    fn site(&mut self, at: Option<At>) -> (usize, u32) {
        match at {
            Some(at) => {
                let site = self.legacy.site_base + intern(&mut self.legacy.sites, at.site.clone());
                (site, at.site.ordinal)
            }
            None => (0, 0),
        }
    }

    fn fault(&mut self, kind: Fault, at: Option<&At>) -> String {
        let (site, ordinal) = self.site(at.cloned());
        let code = match kind {
            Fault::InvalidLocation => "N3_INVALID_LOCATION",
            Fault::OutOfBounds => "N6_OUT_OF_BOUNDS",
            Fault::MissingKey => "N3_INVALID_LOCATION",
            Fault::OverlappingInout => "N6_OVERLAPPING",
            Fault::Overflow => "N6_OVERFLOW",
            Fault::DivideZero => "N6_DIVIDE_ZERO",
            Fault::AlreadyInstalled => "N3_ALREADY_INSTALLED",
            Fault::FuelExhausted => "N6_FUEL",
            Fault::Abandoned => "N6_ABANDONED",
            Fault::Todo => "N6_HOST_ERROR",
            Fault::HostError => "N6_HOST_ERROR",
        };
        format!("n3_region_v2_fault(ctx, {code}, {site}, {ordinal})")
    }

    fn save_phi(&mut self, id: ValueId, rep: &Rep) -> Result<(), String> {
        let name = self.phi_name(id);
        let (meta, alive, whole) = match rep {
            Rep::Scalar(_) => return Err("标量块参数不能走位置槽".into()),
            Rep::Place(place) => (phi_meta(place.slot.clone(), &mut self.rows, &mut self.frozen, &mut self.paths)?, place.alive.is_some(), place.whole),
            Rep::Opaque(slot) => (phi_meta(slot.clone(), &mut self.rows, &mut self.frozen, &mut self.paths)?, false, false),
        };
        if let Some(old) = &self.phis.get(&id) {
            if old.meta != meta || old.alive != alive || old.whole != whole {
                return Err("块参数在原样位置的不同表示之间汇合".into());
            }
        } else {
            self.phis.insert(id, PhiInfo { meta, alive, whole });
        }
        let mut body = String::new();
        match rep {
            Rep::Place(place) => self.save_slot(&place.slot, &name, &mut body),
            Rep::Opaque(slot) => self.save_slot(slot, &name, &mut body),
            Rep::Scalar(_) => unreachable!(),
        }
        if let Rep::Place(place) = rep {
            writeln!(body, "{name}.alive = (uint64_t)(uintptr_t){};", place.alive.as_deref().unwrap_or("NULL")).unwrap();
            writeln!(body, "{name}.whole = {};", u32::from(place.whole)).unwrap();
        }
        self.body.push_str(&body);
        Ok(())
    }

    fn save_slot(&mut self, slot: &Slot, name: &str, body: &mut String) {
        match slot {
            Slot::Words(value) => {
                writeln!(body, "{name}.kind = N6_PHI_WORDS; {name}.words = (uint64_t)(uintptr_t){value};").unwrap();
            }
            Slot::World(place) => {
                let (kind, id) = kind_code(place.kind);
                writeln!(body, "{name}.kind = N6_PHI_WORLD; {name}.a = {kind}; {name}.b = {id}; {name}.c = {}; {name}.words = {}; {name}.path_len = {};",
                    place.entity, place.install, place.path.len()).unwrap();
                for (index, field) in place.path.iter().enumerate() {
                    writeln!(body, "{name}.path[{index}] = {field};").unwrap();
                }
            }
            Slot::Table(key, rows) => {
                let index = intern(&mut self.rows.clone(), rows.clone());
                writeln!(body, "{name}.kind = N6_PHI_TABLE; {name}.a = {key}; {name}.meta = {index};").unwrap();
            }
            Slot::Cursor(index) => {
                writeln!(body, "{name}.kind = N6_PHI_CURSOR; {name}.a = {index};").unwrap();
            }
            Slot::Frozen(position, items) => {
                let index = intern(&mut self.frozen.clone(), items.clone());
                writeln!(body, "{name}.kind = N6_PHI_FROZEN; {name}.a = {position}; {name}.meta = {index};").unwrap();
            }
            Slot::Element(array, element) => {
                writeln!(body, "{name}.kind = N6_PHI_ELEMENT; {name}.a = {array}; {name}.element = {element};").unwrap();
            }
            Slot::Buffer(index) => {
                writeln!(body, "{name}.kind = N6_PHI_BUFFER; {name}.a = {index};").unwrap();
            }
            Slot::BufferElement(buffer, at, epoch) => {
                writeln!(body, "{name}.kind = N6_PHI_BUFFER_ELEMENT; {name}.a = {buffer}; {name}.b = {at}; {name}.c = {epoch};").unwrap();
            }
            Slot::ElementField(..) | Slot::Item(_) | Slot::Walk(..) | Slot::Nest(_) | Slot::NestCursor(..) => unreachable!("优化形的数组值只有帧内缓冲"),
            Slot::TableRef { key, function, pc, path } => {
                let function = function_id(function, &mut self.functions);
                let path = intern(&mut self.paths.clone(), path.clone());
                writeln!(body, "{name}.kind = N6_PHI_TABLE_REF; {name}.a = {key}; {name}.b = {function}; {name}.c = {pc}; {name}.meta = {path};").unwrap();
            }
            Slot::FrozenRef(position, function, pc) => {
                let function = function_id(function, &mut self.functions);
                writeln!(body, "{name}.kind = N6_PHI_FROZEN_REF; {name}.a = {position}; {name}.b = {function}; {name}.c = {pc};").unwrap();
            }
            Slot::Input(position) => {
                writeln!(body, "{name}.kind = N6_PHI_INPUT; {name}.a = {position};").unwrap();
            }
            Slot::Bound(_) | Slot::MapValue(_) => unreachable!("动态位置不跨优化形块边界"),
            Slot::Key(place, key) => {
                let (kind, id) = kind_code(place.kind);
                writeln!(body, "{name}.kind = N6_PHI_KEY; {name}.a = {kind}; {name}.b = {id}; {name}.c = {}; {name}.words = {}; {name}.meta = {key}; {name}.path_len = {};",
                    place.entity, place.install, place.path.len()).unwrap();
                for (index, field) in place.path.iter().enumerate() {
                    writeln!(body, "{name}.path[{index}] = {field};").unwrap();
                }
            }
            Slot::ArrayCursor(array, position) => {
                writeln!(body, "{name}.kind = N6_PHI_ARRAY_CURSOR; {name}.a = {array}; {name}.words = (uint64_t)(uintptr_t)&{position};").unwrap();
            }
        }
    }

    fn load_phi(&self, id: ValueId, ty: &Type) -> Result<Rep, String> {
        let info = self.phis.get(&id).ok_or("块参数没有前驱表示")?;
        let name = self.phi_name(id);
        let slot = match &info.meta {
            PhiMeta::Words => Slot::Words(format!("((uint64_t *)(uintptr_t){name}.words)")),
            PhiMeta::World { kind, path } => Slot::World(WorldPlace {
                kind: *kind,
                path: path.clone(),
                entity: format!("{name}.c"),
                install: format!("{name}.words"),
            }),
            PhiMeta::Table { rows } => Slot::Table(format!("{name}.a"), self.rows[*rows].clone()),
            PhiMeta::Cursor(index) => Slot::Cursor(*index),
            PhiMeta::Frozen { items } => Slot::Frozen(format!("{name}.a"), self.frozen[*items].clone()),
            PhiMeta::Element(array) => Slot::Element(*array, format!("{name}.element")),
            PhiMeta::Buffer(buffer) => Slot::Buffer(*buffer),
            PhiMeta::BufferElement(buffer) => Slot::BufferElement(*buffer, format!("{name}.b"), format!("{name}.c")),
            PhiMeta::TableRef { function, pc, path } => Slot::TableRef {
                key: format!("{name}.a"), function: function.clone(), pc: *pc, path: self.paths[*path].clone(),
            },
            PhiMeta::FrozenRef { function, pc } => Slot::FrozenRef(format!("{name}.a"), function.clone(), *pc),
            PhiMeta::Input => Slot::Input(format!("{name}.a")),
            PhiMeta::Key { kind, path } => Slot::Key(Box::new(WorldPlace {
                kind: *kind, path: path.clone(), entity: format!("{name}.c"), install: format!("{name}.words"),
            }), format!("{name}.meta")),
            PhiMeta::ArrayCursor(array) => Slot::ArrayCursor(*array, format!("*((uint64_t *)(uintptr_t){name}.words)")),
        };
        if let Type::Place(_, _) = ty {
            let alive = info.alive.then(|| format!("((uint64_t *)(uintptr_t){name}.alive)"));
            Ok(Rep::Place(PlaceRep { slot, alive, whole: info.whole }))
        } else {
            Ok(Rep::Opaque(slot))
        }
    }

    fn edge(&mut self, edge: usize, edges: &[Edge], env: &BTreeMap<ValueId, Rep>, raw: Option<(&str, &BTreeMap<String, Slot>)>) -> Result<(), String> {
        let spec = &edges[edge];
        let target = block_of(self.function, spec.to);
        let values = if let Some(args) = &spec.args {
            args.iter().map(|id| env.get(id).cloned().ok_or_else(|| format!("跳转实参缺值 {id}"))).collect::<Result<Vec<_>, _>>()?
        } else {
            let exit = spec.exit.as_ref().ok_or("原样边缺出口")?;
            let (region, slots) = raw.ok_or("原样边缺槽视图")?;
            let mut values = Vec::new();
            for output in &exit.outputs {
                let slot = slots.get(output).ok_or_else(|| format!("原样输出缺槽 {output}"))?;
                let count = self.slot_width(region, output)?;
                match slot {
                    Slot::Words(words) if count > 0 => {
                        for index in 0..count { values.push(Rep::Scalar(format!("({words} + {index})[0]"))); }
                    }
                    Slot::Words(_) => {}
                    _ => values.push(self.slot_rep(region, output, slot.clone())?),
                }
            }
            values.extend(exit.target.args.iter().map(|id| env.get(id).cloned().ok_or_else(|| format!("跳转实参缺值 {id}"))).collect::<Result<Vec<_>, _>>()?);
            values
        };
        if values.len() != target.params.len() { return Err("块参数个数不符".into()); }
        self.assign_params(&target.params, &values)?;
        self.goto(edge, edges);
        Ok(())
    }

    /// 一条边上给块参数赋值。各参数同时取新值：后面的赋值要读前面已经改掉的参数时，读它先存下的旧值。
    fn assign_params(&mut self, params: &[(ValueId, Type)], values: &[Rep]) -> Result<(), String> {
        let mut writes: Vec<(String, &str, String)> = Vec::new();
        for ((param, ty), value) in params.iter().zip(values) {
            let start = self.body.len();
            let (name, kind) = match (ty, value) {
                (Type::Word(_) | Type::Bits, Rep::Scalar(expr)) => {
                    let name = self.value_name(*param);
                    if *expr == name { continue; }
                    writeln!(self.body, "{name} = {expr};").unwrap();
                    (name, "uint64_t")
                }
                (Type::Place(_, _) | Type::Opaque(_), value) => {
                    self.save_phi(*param, value)?;
                    (self.phi_name(*param), "N6Phi")
                }
                _ => return Err("块参数类型不符".into()),
            };
            let text = self.body.split_off(start);
            writes.push((name, kind, text));
        }
        let mut saved = String::new();
        for index in 0..writes.len() {
            let (name, kind) = (writes[index].0.clone(), writes[index].1);
            let old = format!("old_{name}");
            let mut stale = false;
            for (_, _, text) in &mut writes[index + 1..] {
                if let Some(next) = rename_word(text, &name, &old) {
                    *text = next;
                    stale = true;
                }
            }
            if stale { writeln!(saved, "const {kind} {old} = {name};").unwrap(); }
        }
        let text: String = writes.into_iter().map(|(_, _, text)| text).collect();
        if saved.is_empty() {
            self.body.push_str(&text);
        } else {
            writeln!(self.body, "{{ {saved}{text}}}").unwrap();
        }
        Ok(())
    }

    /// 内联帧执行的执行形区域；原样指令的槽名按它的槽表解释。
    fn frame_region(&self, at: &At) -> String {
        self.function.frames[at.frame.0 as usize].region.clone()
    }

    fn slot_width(&self, region: &str, slot: &str) -> Result<usize, String> {
        let ty = super::super::slot_type(&self.legacy.program.regions[region], slot);
        match ty {
            Ty::Value(layout) => Ok(self.legacy.width(layout).unwrap_or(1)),
            _ => Ok(1),
        }
    }

    fn slot_rep(&self, region: &str, slot: &str, value: Slot) -> Result<Rep, String> {
        let ty = super::super::slot_type(&self.legacy.program.regions[region], slot);
        match ty {
            Ty::Inout(_) | Ty::ReadOnly(_) => Ok(Rep::Place(PlaceRep { slot: value, alive: None, whole: false })),
            _ => Ok(Rep::Opaque(value)),
        }
    }

    fn names(&mut self, inst: &Inst) -> Vec<String> {
        inst.results.iter().map(|(id, _)| self.result_name(*id)).collect()
    }

    fn scalar(&mut self, name: &str, expr: &str) -> Rep {
        writeln!(self.declared, "uint64_t {name};").unwrap();
        writeln!(self.body, "{name} = {expr};").unwrap();
        Rep::Scalar(name.to_owned())
    }

    fn number(&self, ty: &Type) -> Result<Number, String> {
        match ty {
            Type::Word(Scalar::Number(number)) => Ok(*number),
            _ => Err("指令结果不是数字".into()),
        }
    }

    fn const_word(&mut self, ty: &Type, value: &Value) -> Result<String, String> {
        Ok(match ty {
            Type::Bits => value.as_u64().ok_or("裸字常量不是整数")?.to_string(),
            Type::Word(Scalar::Bool) => u32::from(value.as_bool().ok_or("布尔常量不是布尔")?).to_string(),
            Type::Word(Scalar::Entity) => value.as_u64().ok_or("实体常量不是整数")?.to_string(),
            Type::Word(Scalar::Text) => intern(&mut self.legacy.strings, value.as_str().ok_or("文本常量不是文本")?.to_owned()).to_string(),
            Type::Word(Scalar::Registry(_)) => {
                let id = self.legacy.ids.entries.resolve(value.as_str().ok_or("注册表常量不是名字")?).ok_or("注册表项未编号")?;
                id.to_string()
            }
            Type::Word(Scalar::Tag(_)) => {
                let id = self.legacy.ids.variants.resolve(value.as_str().ok_or("分支常量不是名字")?).ok_or("分支未编号")?;
                id.to_string()
            }
            Type::Word(Scalar::Snapshot) => return Err("快照不能由常量构造".into()),
            Type::Word(Scalar::Number(number)) => match number {
                Number::F32 => {
                    (value.as_u64().ok_or("浮点常量不是位模式")? as u32).to_string()
                }
                Number::F64 => {
                    let bits = value.as_u64().ok_or("浮点常量不是位模式")?;
                    if bits > i64::MAX as u64 { format!("UINT64_C({bits})") } else { bits.to_string() }
                }
                _ => {
                    let number = value.as_u64().or_else(|| value.as_i64().map(|number| number as u64)).ok_or("数字常量不是整数字")?;
                    if number > i64::MAX as u64 { format!("UINT64_C({number})") } else { number.to_string() }
                }
            },
            _ => return Err("常量结果不是标量".into()),
        })
    }

    fn compare(&self, number: Number, op: NumericOp, left: &str, right: &str) -> String {
        let token = match op {
            NumericOp::Eq => "==", NumericOp::Ne => "!=", NumericOp::Lt => "<",
            NumericOp::Le => "<=", NumericOp::Gt => ">", NumericOp::Ge => ">=", _ => unreachable!(),
        };
        match number {
            Number::F32 | Number::F64 => format!("({} {token} {})", float_double(number, left), float_double(number, right)),
            Number::Integer { bits, signed, .. } => format!("(({}){left} {token} ({}){right})", int_type(bits, signed), int_type(bits, signed)),
            Number::Fix => format!("((int64_t){left} {token} (int64_t){right})"),
        }
    }

    fn disjoint(&mut self, values: &[ValueId], env: &BTreeMap<ValueId, Rep>) -> Result<String, String> {
        let mut terms = vec!["1".to_owned()];
        for (index, left) in values.iter().enumerate() {
            for right in &values[..index] {
                let left = env.get(left).ok_or("门禁缺位置")?.place()?;
                let right = env.get(right).ok_or("门禁缺位置")?.place()?;
                terms.push(format!("(!({}))", overlap_expr(&left.slot, &right.slot)?));
            }
        }
        Ok(terms.join(" && "))
    }

    fn read_values(&mut self, place: &PlaceRep, layout: &str, count: usize, at: Option<&At>) -> Result<Vec<String>, String> {
        let (site, ordinal) = self.site(at.cloned());
        let temporary = self.legacy.fresh("read");
        writeln!(self.declared, "uint64_t {temporary}[{}];", count.max(1)).unwrap();
        match &place.slot {
            Slot::Words(words) => {
                for index in 0..count { writeln!(self.body, "{temporary}[{index}] = ({words} + {index})[0];").unwrap(); }
            }
            Slot::World(world) if self.phys_applies(world, layout) => self.phys_read_world(world, layout, &temporary)?,
            Slot::World(world) => {
                self.legacy.read_world(&mut self.body, world, layout, &temporary, site, ordinal)?;
                // 文本经宿主取句柄。
                if self.legacy.contains_text(layout) { self.clobber(); }
            }
            Slot::Element(array, element) if self.phys.enabled => self.phys_read_element(*array, element, &temporary, count),
            Slot::Element(array, element) => {
                writeln!(self.body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_array_read(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                super::copy(&mut self.body, &temporary, "address", count);
                writeln!(self.body, "}}").unwrap();
            }
            Slot::BufferElement(buffer, position, epoch) => {
                self.assume(format_args!("buf_epoch[{buffer}] == {epoch} && (uint64_t){position} < call->buffers[{buffer}].len"));
                for index in 0..count { writeln!(self.body, "{temporary}[{index}] = call->buffers[{buffer}].words[(size_t){position} * {count} + {index}];").unwrap(); }
            }
            Slot::Table(key, rows) => self.legacy.select(&mut self.body, key, rows, layout, &temporary)?,
            Slot::TableRef { key, function, pc, path } => self.legacy.table_row(&mut self.body, key, function, *pc, path, layout, &temporary)?,
            Slot::Buffer(buffer) => {
                let target = self.legacy.buffer(layout)?;
                let width = self.legacy.image.buffers[target];
                self.host(format_args!("N6_COPY_BUFFER({target}, {buffer}, {width}, {site}, {ordinal});"));
                return Ok(vec![]);
            }
            other => return Err(format!("该位置不能读成标量：{other:?}")),
        }
        Ok((0..count).map(|index| format!("{temporary}[{index}]")).collect())
    }

    fn write_values(&mut self, place: &PlaceRep, layout: &str, values: &[String], at: Option<&At>) -> Result<(), String> {
        let (site, ordinal) = self.site(at.cloned());
        let temporary = self.legacy.fresh("write");
        writeln!(self.declared, "uint64_t {temporary}[{}];", values.len().max(1)).unwrap();
        for (index, value) in values.iter().enumerate() { writeln!(self.body, "{temporary}[{index}] = {value};").unwrap(); }
        match &place.slot {
            Slot::Words(words) => {
                for index in 0..values.len() { writeln!(self.body, "({words} + {index})[0] = {temporary}[{index}];").unwrap(); }
            }
            Slot::World(world) if self.phys_applies(world, layout) => self.phys_write_world(world, layout, &temporary, site, ordinal)?,
            Slot::World(world) => {
                // 旧写入口的写屏障与文本写回都在里面回调，不重取这里的地址值。
                self.legacy.write_world(&mut self.body, world, layout, &temporary, site, ordinal)?;
                self.clobber();
            }
            Slot::Element(array, element) => {
                self.legacy.image.reads_arrays_only = false;
                if self.phys.enabled {
                    self.phys_write_element(*array, element, &temporary, values.len(), site, ordinal);
                    return Ok(());
                }
                writeln!(self.body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_array_write(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                super::copy(&mut self.body, "address", &temporary, values.len());
                writeln!(self.body, "}}").unwrap();
            }
            Slot::BufferElement(buffer, position, epoch) => {
                self.assume(format_args!("buf_epoch[{buffer}] == {epoch} && (uint64_t){position} < call->buffers[{buffer}].len"));
                for index in 0..values.len() { writeln!(self.body, "call->buffers[{buffer}].words[(size_t){position} * {} + {index}] = {temporary}[{index}];", values.len()).unwrap(); }
            }
            other => return Err(format!("该位置不能写入：{other:?}")),
        }
        Ok(())
    }

    fn inst(&mut self, inst: &Inst, env: &BTreeMap<ValueId, Rep>) -> Result<Vec<Rep>, String> {
        let names = self.names(inst);
        let get = |id: ValueId| env.get(&id).ok_or_else(|| format!("指令缺操作数 {id}"));
        let scalar = |id: ValueId| get(id).and_then(|value| match value {
            Rep::Scalar(value) => Ok(value.clone()),
            _ => Err(format!("指令 {:?} 的操作数 {id} 不是标量", inst.op)),
        });
        let at = inst.at.as_ref();
        use Op::*;
        match &inst.op {
            Const(value) => {
                let expr = self.const_word(&inst.results[0].1, value)?;
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Literal(region, step, leaf) => {
                // 整个字面量占一张表，各叶都是一字，按叶序取；布局随表登记，装载时按它平铺。
                let pc = *step as usize;
                let layout = match &self.legacy.program.regions[region].steps[pc].op {
                    ExecOp::Const(dst, _) => match super::super::slot_type(&self.legacy.program.regions[region], dst) {
                        Ty::Value(layout) => layout.clone(),
                        _ => return Err("字面量的槽不是值".into()),
                    },
                    _ => "i32".into(),
                };
                self.legacy.width(&layout)?;
                let table = self.legacy.datum(super::Datum::Constant { function: region.clone(), pc, layout });
                Ok(vec![self.scalar(&names[0], &format!("entry->tables[{table}][{leaf}]"))])
            }
            Icmp(op, left, right) => {
                let number = self.operand_number(*left, env)?;
                let expr = self.compare(number, numeric_op(*op), &scalar(*left)?, &scalar(*right)?);
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Arith(op, policy, left, right) => {
                let number = self.operand_number(*left, env)?;
                let expr = self.arithmetic(number, *op, *policy, &scalar(*left)?, &scalar(*right)?)?;
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            OvArith(op, left, right) => {
                let number = self.operand_number(*left, env)?;
                let (value, ok) = self.checked_arithmetic(number, *op, &scalar(*left)?, &scalar(*right)?)?;
                Ok(vec![self.scalar(&names[0], &value), self.scalar(&names[1], &ok)])
            }
            FitI32(value) => {
                let number = self.operand_number(*value, env)?;
                let exact = wide(number, &scalar(*value)?)?;
                Ok(vec![self.scalar(&names[0], &format!("({exact} >= INT32_MIN && {exact} <= INT32_MAX)"))])
            }
            NarrowI32(value) => Ok(vec![self.scalar(&names[0], &format!("(uint64_t)(int64_t)(int32_t){}", scalar(*value)?))]),
            IndexInBounds(index, len, inclusive) => {
                let number = self.operand_number(*index, env)?;
                let index = wide(number, &scalar(*index)?)?;
                let len = format!("(uint64_t){}", scalar(*len)?);
                let op = if *inclusive { "<=" } else { "<" };
                Ok(vec![self.scalar(&names[0], &format!("({index} >= 0 && {index} {op} (__int128){len})"))])
            }
            Select(test, yes, no) => Ok(vec![self.scalar(&names[0], &format!("({} ? {} : {})", scalar(*test)?, scalar(*yes)?, scalar(*no)?))]),
            BorrowRead(value) => Ok(vec![get(*value)?.clone()]),
            PackOptional(values) => {
                let [some, none] = self.legacy.optional_tags()?;
                let mut words = vec![self.scalar(&names[0], &if values.is_some() { some.to_string() } else { none.to_string() })];
                for (index, name) in names[1..].iter().enumerate() {
                    let expr = values.as_ref().and_then(|values| values.get(index)).map(|id| scalar(*id)).transpose()?.unwrap_or_else(|| "0".to_owned());
                    words.push(self.scalar(name, &expr));
                }
                Ok(words)
            }
            IsCase(value, tag) => {
                let tag = self.legacy.ids.variants.resolve(tag).ok_or("分支未编号")?;
                Ok(vec![self.scalar(&names[0], &format!("({} == {tag})", scalar(*value)?))])
            }
            // 裸字已是该叶的那个字（会话布局下的规范字），在已知分支下按叶的类型解释不改变字本身。
            Payload(value, ..) => Ok(vec![self.scalar(&names[0], &scalar(*value)?)]),
            Min(left, right) | Max(left, right) => {
                let number = self.operand_number(*left, env)?;
                let (left, right) = (scalar(*left)?, scalar(*right)?);
                let (left_key, right_key) = (order_key(number, &left), order_key(number, &right));
                let take_left = matches!(inst.op, Min(..));
                let expr = if take_left { format!("({left_key} < {right_key} ? {left} : {right})") } else { format!("({left_key} > {right_key} ? {left} : {right})") };
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Clamp(value, low, high) => {
                let number = self.operand_number(*value, env)?;
                let (value, low, high) = (scalar(*value)?, scalar(*low)?, scalar(*high)?);
                let lower = format!("({} > {} ? {} : {})", order_key(number, &value), order_key(number, &low), value, low);
                let expr = format!("({} > {} ? {} : {lower})", order_key(number, &lower), order_key(number, &high), high);
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Floor(value) => {
                let number = self.operand_number(*value, env)?;
                if number != Number::Fix { return Err("Floor 仅支持定点数".into()); }
                Ok(vec![self.scalar(&names[0], &format!("({} & UINT64_C(18446744069414584320))", scalar(*value)?))])
            }
            SinTurns(value) => Ok(vec![self.scalar(&names[0], &format!("n6_sin_turns({})", scalar(*value)?))]),
            Disjoint(values) => {
                let expr = self.disjoint(values, env)?;
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            EqBits(left, right) => Ok(vec![self.scalar(&names[0], &format!("({} == {})", scalar(*left)?, scalar(*right)?))]),
            Fcmp(op, left, right) => {
                let number = self.operand_number(*left, env)?;
                Ok(vec![self.scalar(&names[0], &self.compare(number, numeric_op(*op), &scalar(*left)?, &scalar(*right)?))])
            }
            TotalCmp(op, left, right) => {
                let number = self.operand_number(*left, env)?;
                let token = match op { Cmp::Eq => "==", Cmp::Ne => "!=", Cmp::Lt => "<", Cmp::Le => "<=", Cmp::Gt => ">", Cmp::Ge => ">=" };
                Ok(vec![self.scalar(&names[0], &format!("({} {token} {})", order_key(number, &scalar(*left)?), order_key(number, &scalar(*right)?)))])
            }
            Farith(op, left, right) => {
                let number = self.operand_number(*left, env)?;
                let (left, right) = (float_double(number, &scalar(*left)?), float_double(number, &scalar(*right)?));
                let token = match op { FloatOp::Add => "+", FloatOp::Sub => "-", FloatOp::Mul => "*", FloatOp::Div => "/", FloatOp::Rem => return Err("浮点余数尚未发射".into()) };
                let expr = format!("({left} {token} {right})");
                let expr = if number == Number::F32 { format!("n6_f64_to_f32_u64({expr})") } else { format!("n6_f64_to_u64({expr})") };
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Fconvert(value) => {
                let source = self.operand_number(*value, env)?;
                let target = self.number(&inst.results[0].1)?;
                let expr = self.float_convert(source, target, &scalar(*value)?)?;
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Check(kind, value) => {
                let fault = self.fault(*kind, at);
                writeln!(self.body, "if (!{}) return {fault};", scalar(*value)?).unwrap();
                Ok(vec![])
            }
            // 断言的条件已由凭据证明（校验器在最终形上复核），只在带陷阱时发射并复验。
            Assume(_, value, _) => {
                writeln!(self.body, "N6_ASSUME({});", scalar(*value)?).unwrap();
                Ok(vec![])
            }
            Charge(class) => {
                let (site, ordinal) = self.site(at.cloned());
                let force = match class { ChargeClass::Forced => 1, ChargeClass::Owned => 1, ChargeClass::Inherited => 0 };
                writeln!(self.body, "N6_CHARGE({site}, {ordinal}, {force});").unwrap();
                Ok(vec![])
            }
            MeterGuard(budget, owned, inherited) => {
                let expr = format!("(*ctx->budget >= {} && *ctx->fuel >= {} + (call->metered ? {} : 0))", scalar(*budget)?, scalar(*owned)?, scalar(*inherited)?);
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            // 余额局部化：观察者之间两本账在 C 局部里，观察者前写回、后重读；故障出口不写回（整帧作废）。
            ReadLedger => Ok(vec![self.scalar(&names[0], "*ctx->budget"), self.scalar(&names[1], "*ctx->fuel")]),
            WriteLedger(budget, fuel) => {
                writeln!(self.body, "*ctx->budget = {}; *ctx->fuel = {};", scalar(*budget)?, scalar(*fuel)?).unwrap();
                Ok(vec![])
            }
            ChargeLocal(class, budget, fuel) => {
                let (site, ordinal) = self.site(at.cloned());
                let force = match class { ChargeClass::Forced | ChargeClass::Owned => "1", ChargeClass::Inherited => "n6_metered" };
                let (budget, fuel) = (scalar(*budget)?, scalar(*fuel)?);
                writeln!(self.declared, "uint64_t {}, {};", names[0], names[1]).unwrap();
                writeln!(self.body, "if (!{budget}) return n3_region_v2_fault(ctx, N6_ABANDONED, {site}, {ordinal});").unwrap();
                writeln!(self.body, "{} = {budget} - 1;", names[0]).unwrap();
                writeln!(self.body, "if ({force}) {{ if (!{fuel}) return n3_region_v2_fault(ctx, N6_FUEL, {site}, {ordinal}); {} = {fuel} - 1; }} else {} = {fuel};", names[1], names[1]).unwrap();
                Ok(vec![Rep::Scalar(names[0].clone()), Rep::Scalar(names[1].clone())])
            }
            // 批量预检覆盖的计费：守卫成立的一侧余额必然够，直接扣减；带陷阱时原处复验。
            DebitLocal(class, budget, fuel, _) => {
                let force = match class { ChargeClass::Forced | ChargeClass::Owned => "1", ChargeClass::Inherited => "n6_metered" };
                let (budget, fuel) = (scalar(*budget)?, scalar(*fuel)?);
                writeln!(self.declared, "uint64_t {}, {};", names[0], names[1]).unwrap();
                self.assume(format_args!("{budget} != 0 && (!{force} || {fuel} != 0)"));
                writeln!(self.body, "{} = {budget} - 1; {} = {fuel} - {force};", names[0], names[1]).unwrap();
                Ok(vec![Rep::Scalar(names[0].clone()), Rep::Scalar(names[1].clone())])
            }
            MeterGuardLocal(budget, owned, inherited, live_budget, live_fuel) => {
                // 燃料上界的和饱和：任何一步溢出就当守卫不成立。
                let need = self.legacy.fresh("need");
                let wrapped = self.legacy.fresh("wrapped");
                writeln!(self.declared, "uint64_t {need}; int {wrapped};").unwrap();
                writeln!(self.body, "{wrapped} = __builtin_add_overflow((uint64_t){}, n6_metered ? (uint64_t){} : 0, &{need});", scalar(*owned)?, scalar(*inherited)?).unwrap();
                let expr = format!("(!{wrapped} && {} >= {} && {} >= {need})", scalar(*live_budget)?, scalar(*budget)?, scalar(*live_fuel)?);
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Resource(name) => {
                let kind = Kind::Resource(self.legacy.ids.resources.resolve(name).ok_or("资源未编号")?);
                Ok(vec![Rep::Place(PlaceRep { slot: Slot::World(WorldPlace { kind, path: vec![], entity: "0".into(), install: "1".into() }), alive: None, whole: false })])
            }
            Component(entity, name) => {
                let id = self.legacy.ids.components.resolve(name).ok_or("组件未编号")?;
                let column = self.legacy.component(Kind::Component(id))?;
                let row = self.legacy.fresh("born");
                let install = self.legacy.fresh("stamp");
                writeln!(self.declared, "uint64_t {row}, {install};").unwrap();
                writeln!(self.body, "{row} = n6_row(call, {});", scalar(*entity)?).unwrap();
                if self.phys.enabled {
                    let place = WorldPlace { kind: Kind::Component(id), path: vec![], entity: row.clone(), install: install.clone() };
                    let stamp = self.phys_stamp(&place)?;
                    writeln!(self.body, "{install} = {stamp};").unwrap();
                } else {
                    writeln!(self.body, "{install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {row}));").unwrap();
                }
                Ok(vec![Rep::Place(PlaceRep { slot: Slot::World(WorldPlace { kind: Kind::Component(id), path: vec![], entity: row, install }), alive: None, whole: false })])
            }
            Local(values) => {
                let layout = place_layout(&inst.results[0].1);
                let width = self.legacy.width(layout)?;
                let local = self.legacy.fresh("local");
                let alive = self.legacy.fresh("alive");
                writeln!(self.declared, "uint64_t {local}[{}]; uint64_t {alive};", width.max(1)).unwrap();
                writeln!(self.body, "{alive} = 1;").unwrap();
                for (index, value) in values.iter().enumerate() { writeln!(self.body, "{local}[{index}] = {};", scalar(*value)?).unwrap(); }
                Ok(vec![Rep::Place(PlaceRep { slot: Slot::Words(local), alive: Some(format!("&{alive}")), whole: true })])
            }
            Valid(value) => {
                let place = get(*value)?.place()?;
                let layout = self.place_layout_of(*value, env)?;
                let expr = self.valid(place, &layout, at)?;
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            CanTakeLocal(value) => {
                let place = get(*value)?.place()?;
                let expr = place.alive.as_ref().map(|alive| format!("({} && *{})", u32::from(place.whole), alive)).unwrap_or_else(|| "0".into());
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Len(value) => {
                let place = get(*value)?.place()?;
                let expr = match &place.slot {
                    Slot::Buffer(buffer) => format!("call->buffers[{buffer}].len"),
                    Slot::World(world) => {
                        let parent = self.place_layout_of(*value, env)?;
                        if matches!(self.legacy.layout(&parent), Layout::Map(..)) {
                            let path = intern(&mut self.legacy.image.paths, (world.kind, world.path.clone()));
                            let len = self.legacy.fresh("length");
                            let (site, ordinal) = self.site(at.cloned());
                            writeln!(self.declared, "uint64_t {len};").unwrap();
                            writeln!(self.body, "N6_HOST(11, {path}, {}, {}, 0, 0, &{len}, {site}, {ordinal});", world.entity, world.install).unwrap();
                            return Ok(vec![self.scalar(&names[0], &len)]);
                        }
                        let (Layout::Array(_) | Layout::FixedArray(..)) = self.legacy.layout(&parent) else { return Err("Len 的父位置不是集合".into()) };
                        let Kind::Resource(resource) = world.kind else { return Err("Len 仅支持资源集合".into()) };
                        let array = self.legacy.array(resource, &world.path, &parent)?;
                        let len = self.legacy.fresh("len");
                        writeln!(self.declared, "size_t {len};").unwrap();
                        let (site, ordinal) = self.site(at.cloned());
                        if self.phys.enabled {
                            self.phys_len(array, &len);
                        } else {
                            writeln!(self.body, "N6_STATUS(n3_region_v2_array_len(ctx, entry->arrays[{array}], &{len}), {site}, {ordinal});").unwrap();
                        }
                        format!("{len}")
                    }
                    other => return Err(format!("Len 不支持该位置：{other:?}")),
                };
                Ok(vec![self.scalar(&names[0], &expr)])
            }
            Tag(value) => {
                let place = get(*value)?.place()?;
                let layout = self.place_layout_of(*value, env)?;
                let values = self.read_values(place, &layout, 1, at)?;
                Ok(vec![self.scalar(&names[0], &values[0])])
            }
            Installed(entity, name) => {
                let id = self.legacy.ids.components.resolve(name).ok_or("组件未编号")?;
                let column = self.legacy.component(Kind::Component(id))?;
                Ok(vec![self.scalar(&names[0], &format!("(n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, n6_row(call, {}))) != 0)", scalar(*entity)?))])
            }
            Alive(entity) => Ok(vec![self.scalar(&names[0], &format!("(n6_row(call, {}) != 0)", scalar(*entity)?))]),
            Load(value) => {
                let place = get(*value)?.place()?;
                let layout = self.place_layout_of(*value, env)?;
                let width = self.legacy.width(&layout)?;
                let values = self.read_values(place, &layout, width, at)?;
                Ok(names.iter().zip(values).map(|(name, value)| self.scalar(name, &value)).collect())
            }
            ProjField(value, field) => {
                let place = get(*value)?.place()?.clone();
                let layout = self.place_layout_of(*value, env)?;
                let slot = match place.slot {
                    Slot::World(mut world) => { world.path.push(self.legacy.ids.fields.resolve(field).ok_or("字段未编号")?); Slot::World(world) }
                    Slot::Words(words) => {
                        let offset = self.legacy.offset(&layout, field)?;
                        Slot::Words(format!("({words} + {offset})"))
                    }
                    other => return Err(format!("字段投影不支持该位置：{other:?}")),
                };
                Ok(vec![Rep::Place(PlaceRep { slot, alive: place.alive, whole: false })])
            }
            ProjCase(_value, _) => return Err("世界和型分支投影尚未发射".into()),
            ProjIndex(value, index) => {
                let place = get(*value)?.place()?.clone();
                let layout = self.place_layout_of(*value, env)?;
                let index = scalar(*index)?;
                let slot = match place.slot {
                    Slot::World(world) => {
                        let Kind::Resource(resource) = world.kind else { return Err("下标投影仅支持资源数组".into()) };
                        let array = self.legacy.array(resource, &world.path, &layout)?;
                        let element = self.legacy.fresh("element");
                        writeln!(self.declared, "N3RegionElementV2 {element};").unwrap();
                        let (site, ordinal) = self.site(at.cloned());
                        if self.phys.enabled {
                            self.phys_index(array, &element, &index);
                        } else {
                            writeln!(self.body, "N6_STATUS(n3_region_v2_array_index(ctx, entry->arrays[{array}], (int32_t){index}, &{element}), {site}, {ordinal});").unwrap();
                        }
                        Slot::Element(array, element)
                    }
                    Slot::Buffer(buffer) => {
                        let at = self.legacy.fresh("at");
                        let epoch = self.legacy.fresh("epoch");
                        writeln!(self.declared, "int64_t {at}; uint64_t {epoch};").unwrap();
                        writeln!(self.body, "{at} = (int64_t){index}; {epoch} = buf_epoch[{buffer}];").unwrap();
                        Slot::BufferElement(buffer, at, epoch)
                    }
                    other => return Err(format!("下标投影不支持该位置：{other:?}")),
                };
                Ok(vec![Rep::Place(PlaceRep { slot, alive: place.alive, whole: false })])
            }
            ProjKey(value, key) => {
                let place = get(*value)?.place()?.clone();
                let Slot::World(world) = place.slot else { return Err("键投影仅支持世界表".into()) };
                Ok(vec![Rep::Place(PlaceRep { slot: Slot::Key(Box::new(world), scalar(*key)?), alive: place.alive, whole: false })])
            }
            Store(place, values) => {
                let layout = self.place_layout_of(*place, env)?;
                let place = get(*place)?.place()?;
                let values = values.iter().map(|id| scalar(*id)).collect::<Result<Vec<_>, _>>()?;
                self.write_values(place, &layout, &values, at)?;
                Ok(vec![])
            }
            Clear(value) => {
                let layout = self.place_layout_of(*value, env)?;
                let Slot::World(world) = &get(*value)?.place()?.slot else { return Err("区域清空仅支持世界数组".into()) };
                let Layout::Array(_) = self.legacy.layout(&layout) else { return Err("区域清空需要动态数组".into()) };
                let path = intern(&mut self.legacy.image.paths, (world.kind, world.path.clone()));
                let (site, ordinal) = self.site(at.cloned());
                self.host(format_args!("N6_HOST(12, {path}, {}, {}, 0, 0, NULL, {site}, {ordinal});", world.entity, world.install));
                Ok(vec![])
            }
            Push(value, items) => {
                let layout = self.place_layout_of(*value, env)?;
                let Slot::World(world) = get(*value)?.place()?.slot.clone() else { return Err("区域追加仅支持世界数组".into()) };
                let Layout::Array(element) = self.legacy.layout(&layout).clone() else { return Err("区域追加需要动态数组".into()) };
                let width = self.legacy.width(&element)?;
                let item = self.legacy.fresh("item");
                writeln!(self.declared, "uint64_t {item}[{}];", width.max(1)).unwrap();
                for (index, id) in items.iter().enumerate() { writeln!(self.body, "{item}[{index}] = {};", scalar(*id)?).unwrap(); }
                let (site, ordinal) = self.site(at.cloned());
                // 资源上元素平铺的数组在区内追加（尾页快路径，满页经回调）；其余经宿主操作 13。
                let array = match world.kind {
                    Kind::Resource(resource) => self.legacy.array(resource, &world.path, &layout).ok(),
                    _ => None,
                };
                if array.is_some() { self.legacy.image.reads_arrays_only = false; }
                match array {
                    Some(array) if self.phys.enabled => self.phys_push(array, &item, site, ordinal),
                    Some(array) => {
                        writeln!(self.body, "N6_STATUS(n3_region_v2_array_push(ctx, entry->arrays[{array}], {item}), {site}, {ordinal});").unwrap();
                        self.clobber();
                    }
                    None => {
                        let op = intern(&mut self.legacy.image.array_ops, (world.kind, world.path.clone(), element));
                        self.host(format_args!("N6_HOST_IN(13, {op}, {}, {}, 0, 0, NULL, {item}, {site}, {ordinal});", world.entity, world.install));
                    }
                }
                Ok(vec![])
            }
            TakeLocal(value) => {
                let place = get(*value)?.place()?.clone();
                let layout = self.place_layout_of(*value, env)?;
                let width = self.legacy.width(&layout)?;
                let values = self.read_values(&place, &layout, width, at)?;
                if let Some(alive) = &place.alive { writeln!(self.body, "*{alive} = 0;").unwrap(); }
                Ok(names.iter().zip(values).map(|(name, value)| self.scalar(name, &value)).collect())
            }
            Destroy(entity) => {
                let (site, ordinal) = self.site(at.cloned());
                self.host(format_args!("N6_HOST(3, 0, {}, 0, 0, 0, NULL, {site}, {ordinal});", scalar(*entity)?));
                Ok(vec![])
            }
            Spawn => {
                let (site, ordinal) = self.site(at.cloned());
                writeln!(self.declared, "uint64_t {};", names[0]).unwrap();
                self.host(format_args!("N6_HOST(8, 0, 0, 0, 0, 0, &{}, {site}, {ordinal});", names[0]));
                Ok(vec![Rep::Scalar(names[0].clone())])
            }
            ExternCall(name, args, ret_layout) => {
                let mut arg_layouts = Vec::new();
                let mut total = 0;
                for arg in args {
                    for id in arg {
                        let layout = self.value_layout(*id, env)?;
                        let width = self.legacy.width(&layout)?;
                        arg_layouts.push((layout, width));
                        total += width;
                    }
                }
                let ret_width = self.legacy.width(ret_layout)?;
                let is_unit = matches!(self.legacy.layout(ret_layout), Layout::Record(fields) if fields.is_empty());
                let index = intern(&mut self.legacy.image.externs, super::ExternPlan {
                    name: name.clone(), arg_layouts: arg_layouts.clone(), ret_layout: ret_layout.clone(), ret_width,
                    is_unit, metered: false,
                });
                let input = self.legacy.fresh("extern_in");
                let output = self.legacy.fresh("extern_out");
                writeln!(self.declared, "uint64_t {input}[{}]; uint64_t {output}[{}];", total.max(1), ret_width.max(1)).unwrap();
                let mut offset = 0;
                for arg in args { for id in arg { writeln!(self.body, "{input}[{offset}] = {};", scalar(*id)?).unwrap(); offset += 1; } }
                let (site, ordinal) = self.site(at.cloned());
                self.host(format_args!("N6_HOST_IN(20, {index}, 0, 0, {total}, 0, {output}, {input}, {site}, {ordinal});"));
                Ok(names.iter().enumerate().map(|(index, name)| self.scalar(name, &format!("{output}[{index}]"))).collect())
            }
            RawOp { raw, outputs } => self.raw_op(raw, outputs, inst.at.as_ref(), &names, env),
            // 内联帧的进入与离开在原生代码里没有动作：被调者的局部位置不会在返回后再被访问。
            EnterInline(_) | LeaveInline(_) => Ok(vec![]),
            other => Err(format!("优化形指令尚未发射 {}", other_name(other))),
        }
    }

    fn operand_number(&self, id: ValueId, _env: &BTreeMap<ValueId, Rep>) -> Result<Number, String> {
        match self.value_type(id).ok_or("操作数缺类型")? {
            Type::Word(Scalar::Number(number)) => Ok(*number),
            _ => Err("操作数不是数字".into()),
        }
    }

    fn value_type(&self, id: ValueId) -> Option<&Type> {
        for block in &self.function.blocks {
            if let Some((_, ty)) = block.params.iter().find(|(value, _)| *value == id) { return Some(ty); }
            if let Some((_, ty)) = block.body.iter().flat_map(|inst| &inst.results).find(|(value, _)| *value == id) { return Some(ty); }
        }
        None
    }

    fn value_layout(&self, id: ValueId, env: &BTreeMap<ValueId, Rep>) -> Result<String, String> {
        let _ = env;
        for block in &self.function.blocks {
            if let Some((_, ty)) = block.params.iter().find(|(value, _)| *value == id) { return type_layout(ty); }
            if let Some((_, ty)) = block.body.iter().flat_map(|inst| &inst.results).find(|(value, _)| *value == id) { return type_layout(ty); }
        }
        Err(format!("值 {id} 缺类型"))
    }

    fn place_layout_of(&self, id: ValueId, env: &BTreeMap<ValueId, Rep>) -> Result<String, String> {
        let _ = env;
        for block in &self.function.blocks {
            if let Some((_, Type::Place(_, layout))) = block.params.iter().find(|(value, _)| *value == id) { return Ok(layout.clone()); }
            if let Some((_, Type::Place(_, layout))) = block.body.iter().flat_map(|inst| &inst.results).find(|(value, _)| *value == id) { return Ok(layout.clone()); }
        }
        Err(format!("值 {id} 不是位置"))
    }

    fn arithmetic(&mut self, number: Number, op: ArithOp, policy: OnOverflow, left: &str, right: &str) -> Result<String, String> {
        if let Number::Integer { bits, signed, overflow: _ } = number {
            let (low, high) = if signed { (format!("INT{bits}_MIN"), format!("INT{bits}_MAX")) } else { ("0".into(), format!("UINT{bits}_MAX")) };
            let exact_left = wide(number, left)?;
            let exact_right = wide(number, right)?;
            let exact = self.legacy.fresh("exact");
            writeln!(self.declared, "__int128 {exact};").unwrap();
            return Ok(match op {
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul => {
                    let token = match op { ArithOp::Add => "+", ArithOp::Sub => "-", _ => "*" };
                    if policy == OnOverflow::Wrap {
                        canonical(number, &format!("(uint{bits}_t)({left} {token} {right})"))
                    } else {
                        writeln!(self.body, "{exact} = {exact_left} {token} {exact_right};").unwrap();
                        canonical(number, &format!("({exact} < (__int128){low} ? (__int128){low} : {exact} > (__int128){high} ? (__int128){high} : {exact})"))
                    }
                }
                ArithOp::Div | ArithOp::Rem => {
                    let token = if op == ArithOp::Div { "/" } else { "%" };
                    writeln!(self.body, "if (!{right}) __builtin_trap();").unwrap();
                    let normal = format!("(({}){left} {token} ({}){right})", int_type(bits, signed), int_type(bits, signed));
                    if signed && matches!(op, ArithOp::Div) {
                        let fallback = match policy {
                            OnOverflow::Wrap => format!("({}){left}", int_type(bits, signed)),
                            OnOverflow::Saturate => format!("INT{bits}_MAX"),
                        };
                        format!("(({}){right} == -1 ? {fallback} : {})", int_type(bits, signed), canonical(number, &normal))
                    } else if signed {
                        format!("(({}){right} == -1 ? ({})0 : {})", int_type(bits, signed), int_type(bits, signed), canonical(number, &normal))
                    } else {
                        canonical(number, &normal)
                    }
                }
                ArithOp::Shl => {
                    let count = format!("((__int128){exact_right} & 127)");
                    writeln!(self.body, "{exact} = (__int128)((unsigned __int128){exact_left} << {count});").unwrap();
                    if policy == OnOverflow::Wrap {
                        canonical(number, &format!("(uint{bits}_t)(unsigned __int128){exact}"))
                    } else {
                        let valid = format!("({exact_right} >= 0 && {exact_right} <= 127 && ({exact} >> {count}) == {exact_left})");
                        canonical(number, &format!("(!{valid} || {exact} > (__int128){high} ? (__int128){high} : {exact} < (__int128){low} ? (__int128){low} : {exact})"))
                    }
                }
                ArithOp::Shr => {
                    let count = format!("({exact_right} < 0 ? 0 : {exact_right} > 127 ? 127 : {exact_right})");
                    writeln!(self.body, "{exact} = {exact_left} >> {count};").unwrap();
                    canonical(number, &exact)
                }
            });
        }
        if number != Number::Fix { return Err("算术不是整数或定点数".into()); }
        let exact = self.legacy.fresh("exact");
        writeln!(self.declared, "__int128 {exact};").unwrap();
        let (left, right) = (format!("(int64_t){left}"), format!("(int64_t){right}"));
        Ok(match op {
            ArithOp::Add | ArithOp::Sub => {
                let token = if op == ArithOp::Add { "+" } else { "-" };
                writeln!(self.body, "{exact} = {left} {token} {right};").unwrap();
                format!("(uint64_t)(int64_t){exact}")
            }
            ArithOp::Mul => {
                writeln!(self.body, "{exact} = ((__int128){left} * {right}) >> 32;").unwrap();
                format!("(uint64_t)(int64_t){exact}")
            }
            ArithOp::Div => {
                writeln!(self.body, "if (!{right}) __builtin_trap();").unwrap();
                writeln!(self.body, "{exact} = ((__int128){left} * ((__int128)1 << 32)) / {right};").unwrap();
                format!("(uint64_t)(int64_t){exact}")
            }
            ArithOp::Rem => {
                writeln!(self.body, "if (!{right}) __builtin_trap();").unwrap();
                format!("({right} == -1 ? UINT64_C(0) : (uint64_t)({left} % {right}))")
            }
            _ => return Err("定点数不支持移位".into()),
        })
    }

    fn checked_arithmetic(&mut self, number: Number, op: ArithOp, left: &str, right: &str) -> Result<(String, String), String> {
        // 加减乘在语义类型上按溢出标志算：精确结果落在类型内与不溢出等价；`fix` 的加减是 64 位有符号整数加减。
        let typed = match number {
            Number::Integer { bits, signed, .. } => Some(int_type(bits, signed)),
            Number::Fix if matches!(op, ArithOp::Add | ArithOp::Sub) => Some("int64_t".to_owned()),
            _ => None,
        };
        if let Some(ty) = typed && matches!(op, ArithOp::Add | ArithOp::Sub | ArithOp::Mul) {
            let result = self.legacy.fresh("checked");
            let ok = self.legacy.fresh("ok");
            writeln!(self.declared, "{ty} {result}; uint64_t {ok};").unwrap();
            let builtin = match op { ArithOp::Add => "add", ArithOp::Sub => "sub", _ => "mul" };
            writeln!(self.body, "{ok} = !__builtin_{builtin}_overflow(({ty}){left}, ({ty}){right}, &{result});").unwrap();
            return Ok((canonical(number, &result), ok));
        }
        let exact = self.legacy.fresh("checked");
        let ok = self.legacy.fresh("ok");
        writeln!(self.declared, "__int128 {exact}; uint64_t {ok};").unwrap();
        if let Number::Integer { bits, signed, .. } = number {
            let (low, high) = if signed { (format!("INT{bits}_MIN"), format!("INT{bits}_MAX")) } else { ("0".into(), format!("UINT{bits}_MAX")) };
            let exact_left = wide(number, left)?;
            let exact_right = wide(number, right)?;
            let fits = format!("({exact} >= (__int128){low} && {exact} <= (__int128){high})");
            if op == ArithOp::Shl {
                writeln!(self.body, "{exact} = (__int128)((unsigned __int128){exact_left} << ({exact_right} & 127));").unwrap();
                writeln!(self.body, "{ok} = ({exact_right} >= 0 && {exact_right} <= 127 && ({exact} >> {exact_right}) == {exact_left} && {fits});").unwrap();
                let value = self.legacy.canonical(bits, signed, &format!("({ok} ? {exact} : 0)"));
                return Ok((value, ok));
            }
            let (compute, condition) = match op {
                ArithOp::Add => (format!("{exact} = {exact_left} + {exact_right};"), "1".to_owned()),
                ArithOp::Sub => (format!("{exact} = {exact_left} - {exact_right};"), "1".to_owned()),
                ArithOp::Mul => (format!("{exact} = {exact_left} * {exact_right};"), "1".to_owned()),
                ArithOp::Div | ArithOp::Rem => {
                    let token = if op == ArithOp::Div { "/" } else { "%" };
                    let compute = format!("{exact} = {exact_left} {token} {exact_right};");
                    let condition = if signed && op == ArithOp::Div {
                        format!("({right} != 0 && !(({}){left} == INT{bits}_MIN && ({}){right} == -1))", int_type(bits, signed), int_type(bits, signed))
                    } else { format!("{right} != 0") };
                    (compute, condition)
                }
                ArithOp::Shl => unreachable!(),
                ArithOp::Shr => {
                    let count = format!("({exact_right} < 0 ? 0 : {exact_right} > 127 ? 127 : {exact_right})");
                    (format!("{exact} = {exact_left} >> {count};"), "1".to_owned())
                }
            };
            writeln!(self.body, "if ({condition}) {{ {compute} {ok} = {fits}; }} else {{ {exact} = 0; {ok} = 0; }}").unwrap();
            let value = self.legacy.canonical(bits, signed, &format!("({ok} ? {exact} : 0)"));
            return Ok((value, ok));
        }
        if number != Number::Fix { return Err("检查算术不是整数或定点数".into()); }
        let (left, right) = (format!("(int64_t){left}"), format!("(int64_t){right}"));
        let (compute, condition) = match op {
            ArithOp::Add => (format!("{exact} = {left} + {right};"), "1".to_owned()),
            ArithOp::Sub => (format!("{exact} = {left} - {right};"), "1".to_owned()),
            ArithOp::Mul => (format!("{exact} = ((__int128){left} * {right}) >> 32;"), "1".to_owned()),
            ArithOp::Div => (format!("{exact} = ((__int128){left} * ((__int128)1 << 32)) / {right};"), format!("{right} != 0")),
            ArithOp::Rem => (format!("{exact} = {right} == -1 ? 0 : {left} % {right};"), format!("{right} != 0")),
            _ => return Err("定点数不支持移位".into()),
        };
        writeln!(self.body, "if ({condition}) {{ {compute} {ok} = ({exact} >= INT64_MIN && {exact} <= INT64_MAX); }} else {{ {exact} = 0; {ok} = 0; }}").unwrap();
        Ok((format!("(uint64_t)(int64_t)({ok} ? {exact} : 0)"), ok))
    }

    fn float_convert(&self, source: Number, target: Number, value: &str) -> Result<String, String> {
        if source == target { return Ok(value.to_owned()); }
        if matches!(target, Number::F32 | Number::F64) {
            let expr = match source {
                Number::Integer { bits, signed, .. } => {
                    let cast = format!("(({}){value})", int_type(bits, signed));
                    if target == Number::F32 { format!("(float){cast}") } else { format!("(double){cast}") }
                }
                Number::Fix => format!("((double)(int64_t){value} / 4294967296.0)"),
                Number::F32 => format!("n6_f32_to_f64({value})"),
                Number::F64 => format!("n6_u64_to_f64({value})"),
            };
            return Ok(if target == Number::F32 { format!("n6_f64_to_f32_u64({expr})") } else { format!("n6_f64_to_u64({expr})") });
        }
        if matches!(source, Number::F32 | Number::F64) {
            let exact = format!("n6_f64_to_i128_sat(trunc({}))", float_double(source, value));
            return Ok(match target {
                Number::Fix => format!("(uint64_t)n6_f64_to_i64_sat(round({} * 4294967296.0))", float_double(source, value)),
                Number::Integer { bits, signed, overflow } => {
                    let value = match overflow {
                        Overflow::Wrap => exact,
                        Overflow::Saturate => {
                            let (low, high) = if signed { (format!("INT{bits}_MIN"), format!("INT{bits}_MAX")) }
                                else { ("0".into(), format!("UINT{bits}_MAX")) };
                            format!("({exact} < (__int128){low} ? (__int128){low} : {exact} > (__int128){high} ? (__int128){high} : {exact})")
                        }
                        Overflow::Check => return Err("检查转换不能走无失败发射".into()),
                    };
                    canonical(target, &value)
                }
                _ => return Err("转换目标不是数字".into()),
            });
        }
        let exact = wide(source, value)?;
        Ok(match target {
            Number::Fix => format!("(uint64_t)(int64_t)({exact} * INT64_C(4294967296))"),
            Number::Integer { .. } => canonical(target, &exact),
            _ => return Err("转换目标不是数字".into()),
        })
    }

    fn valid(&mut self, place: &PlaceRep, layout: &str, at: Option<&At>) -> Result<String, String> {
        Ok(match &place.slot {
            Slot::Words(_) => place.alive.as_deref().map(|alive| format!("(*{alive} != 0)")).unwrap_or_else(|| "1".into()),
            Slot::World(world) => {
                if world.path.is_empty() && matches!(world.kind, Kind::Component(_)) {
                    match world.kind {
                        Kind::Component(component) => {
                            if self.phys.enabled {
                                return self.phys_valid_root(world);
                            }
                            let column = intern(&mut self.legacy.image.components, component);
                            format!("({install} != 0 && n3_region_v2_component(ctx, entry->components[{column}], n3_region_v2_entity(ctx, {entity})) == {install})", entity = world.entity, install = world.install)
                        }
                        _ => unreachable!(),
                    }
                } else if let Kind::Resource(resource) = world.kind {
                    if !self.legacy.resource_root_linkable(layout) {
                        let path = intern(&mut self.legacy.image.paths, (Kind::Resource(resource), vec![]));
                        let output = self.legacy.fresh("root_valid");
                        let (site, ordinal) = self.site(at.cloned());
                        writeln!(self.declared, "uint64_t {output};").unwrap();
                        self.host(format_args!("N6_HOST(23, {path}, 0, 0, 0, 0, &{output}, {site}, {ordinal});"));
                        return Ok(output);
                    }
                    if self.phys.enabled {
                        return self.phys_valid_root(world);
                    }
                    let field = intern(&mut self.legacy.image.fields, (Kind::Resource(resource), vec![], None));
                    format!("(n3_region_v2_check_root(ctx, entry->fields[{field}], n3_region_v2_entity(ctx, 0), 1) == N3_OK)")
                } else {
                    let field = self.legacy.field(world, layout)?;
                    if self.phys.enabled {
                        return self.phys_valid_root(world);
                    }
                    format!("(n3_region_v2_check_root(ctx, {field}, n3_region_v2_entity(ctx, {}), {}) == N3_OK)", world.entity, world.install)
                }
            }
            Slot::Element(array, element) if self.phys.enabled => self.phys_element_valid(*array, element),
            Slot::Element(array, element) => format!("(n3_region_v2_check_array_element(ctx, entry->arrays[{array}], {element}) == N3_OK)"),
            Slot::BufferElement(buffer, at, epoch) => format!("(buf_epoch[{buffer}] == {epoch} && (uint64_t){at} < call->buffers[{buffer}].len)"),
            Slot::Buffer(_) => "1".into(),
            Slot::Key(_, _) => "1".into(),
            other => return Err(format!("Valid 不支持该位置：{other:?}")),
        })
    }

    fn term(&mut self, end: &Terminator, edges: &[Edge], current: usize, env: &BTreeMap<ValueId, Rep>) -> Result<(), String> {
        match &end.term {
            Term::Br(test, _, _) => {
                // 两条边各有落脚处：给后继的块参数赋值，再跳过去。两处之间物理化状态相同。
                let test = env.get(test).ok_or("分支缺条件")?.scalar()?.to_owned();
                let yes = self.find_edge(edges, current, 0);
                let no = self.find_edge(edges, current, 1);
                let (yes_label, no_label) = (self.legacy.fresh("n6_yes"), self.legacy.fresh("n6_no"));
                writeln!(self.body, "if ({test}) goto {yes_label}; else goto {no_label};\n{yes_label}:;").unwrap();
                let state = self.phys.state();
                self.edge(yes, edges, env, None)?;
                self.phys.restore(state);
                writeln!(self.body, "{no_label}:;").unwrap();
                self.edge(no, edges, env, None)
            }
            Term::Jump(_) => self.edge(self.find_edge(edges, current, 0), edges, env, None),
            Term::Ret(values) => {
                for (index, id) in values.iter().enumerate() {
                    let value = env.get(id).ok_or("返回值缺值")?.scalar()?;
                    writeln!(self.body, "call->result[{index}] = {value};").unwrap();
                }
                writeln!(self.body, "goto n6_return;\n").unwrap();
                Ok(())
            }
            Term::Call { callee, args, state, .. } | Term::Next { lower: callee, window: args, state, .. } => {
                if state.is_some() { return Err("区域调用入口不能让出".into()); }
                // 静态调用图上递归的调用不走入口槽：C 栈深度除计费外没有界。
                if reaches(self.legacy.program, callee, &self.legacy.image.target) {
                    return Err(format!("递归调用 {callee} 不走区域内直接调用"));
                }
                if self.callees.is_some_and(|callees| !callees.contains(callee)) {
                    return Err(format!("区域调用 {callee} 没有区域入口"));
                }
                let call_index = match self.legacy.image.calls.iter().position(|old| old == callee) {
                    Some(index) => index,
                    None => {
                        let fact = callee_fact(self.legacy.program, callee).ok_or("被调者没有 Callee 事实")?;
                        self.legacy.image.calls.push(callee.clone());
                        self.legacy.image.callee_facts.push(fact);
                        self.legacy.image.calls.len() - 1
                    }
                };
                let region = &self.legacy.program.regions[callee];
                let mut width = 0;
                for (_, ty) in &region.header.signature.params {
                    let Ty::Value(layout) = ty else { return Err("区域调用仅支持值参数".into()) };
                    width += self.legacy.width(layout)?;
                }
                let result_width = self.legacy.width(&region.header.signature.result)?;
                let input = self.legacy.fresh("call_args");
                let output = self.legacy.fresh("call_result");
                writeln!(self.declared, "uint64_t {input}[{}]; uint64_t {output}[{}];", width.max(1), result_width.max(1)).unwrap();
                let mut offset = 0;
                for (param, _) in &region.header.signature.params {
                    for id in &args[param] {
                        let value = env.get(id).ok_or("调用实参缺值")?.scalar()?;
                        writeln!(self.body, "{input}[{offset}] = {value};").unwrap();
                        offset += 1;
                    }
                }
                let (site, ordinal) = self.site(end.at.clone());
                // 被调者的沿袭计费跟随本帧的归属：本帧静态有归属时计燃料，否则沿用本次进入的计量。
                let owned = end.at.as_ref().is_some_and(|at| self.function.frames[at.frame.0 as usize].owner.is_some());
                let metered = if owned { "1" } else { "call->metered" };
                writeln!(self.body, "{{ const N6Slot *slot = entry->slots + {call_index}; const N6Entry *target = slot->entry;").unwrap();
                writeln!(self.body, "N6Buffer nested_buffers[target->buffer_count ? target->buffer_count : 1]; memset(nested_buffers, 0, sizeof(nested_buffers));").unwrap();
                writeln!(self.body, "N6Call nested = {{target, call->births, call->births_len, {input}, {output}, nested_buffers, NULL, 0, 0, {metered}, call->depth + 1, call->heap}};").unwrap();
                writeln!(self.body, "if (target->queries) N6_HOST(21, {call_index}, 0, 0, 0, 0, NULL, {site}, {ordinal});").unwrap();
                writeln!(self.body, "uint32_t nested_status = slot->code(ctx, &nested); if (nested_status) return nested_status;").unwrap();
                writeln!(self.body, "if (target->queries) N6_HOST(22, {call_index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); }}").unwrap();
                let target = self.find_edge(edges, current, 0);
                let spec = &edges[target];
                let target_args = spec.args.as_ref().ok_or("调用边缺实参")?;
                let block = block_of(self.function, spec.to);
                let result_count = self.legacy.width(&region.header.signature.result)?;
                // 调用结果是后继块参数的前缀，边上的实参只对应其余的参数。
                let mut values: Vec<Rep> = (0..result_count).map(|index| Rep::Scalar(format!("{output}[{index}]"))).collect();
                for id in target_args {
                    values.push(env.get(id).cloned().ok_or("调用后实参缺值")?);
                }
                if values.len() != block.params.len() { return Err("调用后块参数个数不符".into()); }
                self.assign_params(&block.params, &values)?;
                self.goto(target, edges);
                Ok(())
            }
            Term::RawTerm { raw, normal, exhausted } => {
                let normal_edge = self.find_raw_edge(edges, current, normal)?;
                let exhausted_edge = self.find_raw_edge(edges, current, exhausted)?;
                self.raw_term(raw, normal, exhausted, normal_edge, exhausted_edge, end.at.as_ref(), env)
            }
            Term::Yield { .. } => Err("优化形入口不能让出".into()),
        }
    }

    /// 沿 `edge` 跳到后继块；物理化时先记下这条边上可用的地址值，需要时预先解析循环里的地址。
    fn goto(&mut self, edge: usize, edges: &[Edge]) {
        if self.phys.enabled {
            let code = self.phys.leave(edge, edges);
            self.body.push_str(&code);
        }
        writeln!(self.body, "goto {};\n", self.block_label(edges[edge].to)).unwrap();
    }

    fn find_edge(&self, edges: &[Edge], current: usize, ordinal: usize) -> usize {
        let from = edges[current].to;
        edges.iter().enumerate().skip(1).filter(|(_, edge)| edge.from == from).nth(ordinal).unwrap().0
    }

    fn find_raw_edge(&self, edges: &[Edge], current: usize, exit: &Exit) -> Result<usize, String> {
        let from = edges[current].to;
        edges.iter().enumerate().find(|(_, edge)| edge.from == from && edge.exit.as_ref() == Some(exit))
            .map(|(index, _)| index).ok_or_else(|| format!("原样出口没有对应边：{exit:?}"))
    }

    fn raw_slots(&mut self, raw: &Raw, env: &BTreeMap<ValueId, Rep>) -> Result<BTreeMap<String, Slot>, String> {
        let mut slots = BTreeMap::new();
        for (slot, values) in &raw.inputs {
            if values.len() != 1 {
                let temporary = self.legacy.fresh("raw_in");
                writeln!(self.declared, "uint64_t {temporary}[{}];", values.len().max(1)).unwrap();
                for (index, id) in values.iter().enumerate() {
                    let value = env.get(id).ok_or("原样输入缺值")?.scalar()?;
                    writeln!(self.body, "{temporary}[{index}] = {value};").unwrap();
                }
                slots.insert(slot.clone(), Slot::Words(temporary));
                continue;
            }
            let rep = env.get(&values[0]).ok_or("原样输入缺值")?.clone();
            slots.insert(slot.clone(), match rep {
                Rep::Scalar(value) => {
                    let temporary = self.legacy.fresh("raw_in");
                    writeln!(self.declared, "uint64_t {temporary}[1];").unwrap();
                    writeln!(self.body, "{temporary}[0] = {value};").unwrap();
                    Slot::Words(temporary)
                }
                Rep::Place(place) => place.slot,
                Rep::Opaque(slot) => slot,
            });
        }
        Ok(slots)
    }

    fn ensure_raw_outputs(&mut self, region: &str, outputs: &[Id], slots: &mut BTreeMap<String, Slot>) -> Result<(), String> {
        for output in outputs {
            if slots.contains_key(output) { continue; }
            let width = self.slot_width(region, output)?;
            let temporary = self.legacy.fresh("raw_out");
            writeln!(self.declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
            slots.insert(output.clone(), Slot::Words(temporary));
        }
        Ok(())
    }

    fn raw_op(&mut self, raw: &Raw, outputs: &[Id], at: Option<&At>, names: &[String], env: &BTreeMap<ValueId, Rep>) -> Result<Vec<Rep>, String> {
        let at = at.ok_or("原样指令缺位点")?;
        let region = self.frame_region(at);
        let mut slots = self.raw_slots(raw, env)?;
        self.ensure_raw_outputs(&region, outputs, &mut slots)?;
        let pc = self.legacy.program.regions[&region].steps.iter().position(|step| step.site == at.site).ok_or("原样位点不属于本区域")?;
        let step = Step { site: at.site.clone(), failure: raw.op.can_fail(), op: raw.op.clone() };
        let label = self.legacy.fresh("raw");
        let target = format!("{label}_stuck");
        self.legacy.step(&mut self.body, &mut self.declared, &mut slots, &region, pc, &step, "call->result", &|_| target.clone(), &label)?;
        self.bind_raw_outputs(&region, outputs, names, &slots)
    }

    fn raw_term(&mut self, raw: &Raw, normal: &Exit, exhausted: &Exit, normal_edge: usize, exhausted_edge: usize,
        at: Option<&At>, env: &BTreeMap<ValueId, Rep>) -> Result<(), String>
    {
        let at = at.ok_or("原样终结缺位点")?;
        let region = self.frame_region(at);
        let mut slots = self.raw_slots(raw, env)?;
        for output in normal.outputs.iter().chain(&exhausted.outputs) {
            if !slots.contains_key(output) {
                let width = self.slot_width(&region, output)?;
                let temporary = self.legacy.fresh("raw_out");
                writeln!(self.declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
                slots.insert(output.clone(), Slot::Words(temporary));
            }
        }
        let pc = self.legacy.program.regions[&region].steps.iter().position(|step| step.site == at.site).ok_or("原样位点不属于本区域")?;
        let step = Step { site: at.site.clone(), failure: raw.op.can_fail(), op: raw.op.clone() };
        let label = self.legacy.fresh("raw");
        let exhausted_label = format!("{label}_exhausted");
        self.legacy.step(&mut self.body, &mut self.declared, &mut slots, &region, pc, &step, "call->result", &|_| exhausted_label.clone(), &label)?;
        let normal_label = format!("{label}_normal");
        writeln!(self.body, "{normal_label}:;\n").unwrap();
        let edges = self.edges()?;
        self.edge(normal_edge, &edges, env, Some((&region, &slots)))?;
        writeln!(self.body, "{exhausted_label}:;\n").unwrap();
        self.edge(exhausted_edge, &edges, env, Some((&region, &slots)))
    }

    fn bind_raw_outputs(&mut self, region: &str, outputs: &[Id], names: &[String], slots: &BTreeMap<String, Slot>) -> Result<Vec<Rep>, String> {
        let mut reps = Vec::new();
        let mut offset = 0;
        for output in outputs {
            let slot = slots.get(output).ok_or("原样输出缺槽")?;
            let width = self.slot_width(region, output)?;
            match slot {
                Slot::Words(words) => {
                    for index in 0..width {
                        let name = names.get(offset).ok_or("原样输出值缺名字")?;
                        reps.push(self.scalar(name, &format!("({words} + {index})[0]")));
                        offset += 1;
                    }
                }
                _ => {
                    let name = names.get(offset).ok_or("原样输出值缺名字")?;
                    let rep = self.slot_rep(region, output, slot.clone())?;
                    let _ = name;
                    reps.push(rep);
                    offset += 1;
                }
            }
        }
        Ok(reps)
    }
}

fn type_layout(ty: &Type) -> Result<String, String> {
    match ty {
        Type::Word(Scalar::Number(Number::Fix)) => Ok("fix".into()),
        Type::Word(Scalar::Number(Number::F32)) => Ok("f32".into()),
        Type::Word(Scalar::Number(Number::F64)) => Ok("f64".into()),
        Type::Word(Scalar::Number(Number::Integer { .. })) => Err("整数叶没有布局名".into()),
        Type::Word(_) | Type::Bits => Err("标量叶没有布局名".into()),
        Type::Place(_, layout) | Type::Opaque(Ty::Value(layout)) => Ok(layout.clone()),
        _ => Err("类型没有布局名".into()),
    }
}

fn place_layout(ty: &Type) -> &str {
    match ty { Type::Place(_, layout) => layout, _ => panic!("位置结果没有布局") }
}

fn canonical(number: Number, expr: &str) -> String {
    match number {
        Number::Integer { bits, signed, .. } => {
            if bits >= 64 { format!("((uint64_t)({expr}))") }
            else if signed { format!("((uint64_t)(int64_t)({}){expr})", int_type(bits, true)) }
            else { format!("((uint64_t)({}){expr})", int_type(bits, false)) }
        }
        _ => format!("((uint64_t)({expr}))"),
    }
}

fn numeric_op(op: Cmp) -> NumericOp {
    match op { Cmp::Eq => NumericOp::Eq, Cmp::Ne => NumericOp::Ne, Cmp::Lt => NumericOp::Lt, Cmp::Le => NumericOp::Le, Cmp::Gt => NumericOp::Gt, Cmp::Ge => NumericOp::Ge }
}

fn other_name(op: &Op) -> &'static str {
    match op {
        Op::HasKey(..) => "HasKey", Op::ArrayContains(..) => "ArrayContains", Op::Push(..) => "Push",
        Op::Pop(..) => "Pop", Op::Insert(..) => "Insert", Op::Erase(..) => "Erase", Op::Sort(..) => "Sort",
        Op::Clear(..) => "Clear", Op::Put(..) => "Put", Op::Remove(..) => "Remove", Op::Attach(..) => "Attach",
        Op::Detach(..) => "Detach", Op::Schedule { .. } => "Schedule", Op::Emit(..) => "Emit",
        Op::Start { .. } => "Start", Op::Print(..) => "Print", Op::FillCell(..) => "FillCell",
        Op::PanelText(..) => "PanelText", Op::HostRequest(..) => "HostRequest", Op::Snapshot => "Snapshot",
        _ => "未知",
    }
}

fn overlap_expr(left: &Slot, right: &Slot) -> Result<String, String> {
    Ok(match (left, right) {
        (Slot::World(left), Slot::World(right)) if left.kind == right.kind && (left.path.starts_with(&right.path) || right.path.starts_with(&left.path)) => match left.kind {
            Kind::Resource(_) => "1".into(),
            Kind::Component(_) => format!("({} == {} && {} == {})", left.entity, right.entity, left.install, right.install),
            Kind::Local(_) => "1".into(),
        },
        (Slot::Words(left), Slot::Words(right)) if super::root(left) == super::root(right) => "1".into(),
        (Slot::Buffer(left), Slot::Buffer(right)) if left == right => "1".into(),
        (Slot::Buffer(left), Slot::BufferElement(right, _, _)) | (Slot::BufferElement(left, _, _), Slot::Buffer(right)) if left == right => "1".into(),
        (Slot::BufferElement(left, li, _), Slot::BufferElement(right, ri, _)) if left == right => format!("({li} == {ri})"),
        _ => "0".into(),
    })
}

fn kind_code(kind: Kind) -> (&'static str, u32) {
    match kind {
        Kind::Local(id) => ("N6_KIND_LOCAL", id),
        Kind::Resource(id) => ("N6_KIND_RESOURCE", id),
        Kind::Component(id) => ("N6_KIND_COMPONENT", id),
    }
}

fn function_id(function: &str, functions: &mut Vec<String>) -> usize {
    if let Some(index) = functions.iter().position(|old| old == function) { return index; }
    functions.push(function.to_owned());
    functions.len() - 1
}

fn phi_meta(slot: Slot, rows: &mut Vec<Vec<(u64, Value)>>, frozen: &mut Vec<Vec<Value>>, paths: &mut Vec<Vec<String>>) -> Result<PhiMeta, String> {
    Ok(match slot {
        Slot::Words(_) => PhiMeta::Words,
        Slot::World(place) => PhiMeta::World { kind: place.kind, path: place.path },
        Slot::Table(_, values) => PhiMeta::Table { rows: intern(rows, values) },
        Slot::Cursor(index) => PhiMeta::Cursor(index),
        Slot::Frozen(_, values) => PhiMeta::Frozen { items: intern(frozen, values) },
        Slot::Element(array, _) => PhiMeta::Element(array),
        Slot::Buffer(buffer) => PhiMeta::Buffer(buffer),
        Slot::BufferElement(buffer, _, _) => PhiMeta::BufferElement(buffer),
        Slot::TableRef { function, pc, path, .. } => PhiMeta::TableRef { function, pc, path: intern(paths, path) },
        Slot::FrozenRef(_, function, pc) => PhiMeta::FrozenRef { function, pc },
        Slot::Input(_) => PhiMeta::Input,
        Slot::Bound(_) | Slot::MapValue(_) => return Err("动态位置跨块需要执行形发射".into()),
        Slot::Key(place, _) => PhiMeta::Key { kind: place.kind, path: place.path },
        Slot::ArrayCursor(array, _) => PhiMeta::ArrayCursor(array),
        Slot::ElementField(..) | Slot::Item(_) | Slot::Walk(..) | Slot::Nest(_) | Slot::NestCursor(..) => unreachable!("优化形的数组值只有帧内缓冲"),
    })
}

/// 静态调用图上 `from` 能否经普通调用或进入下层到达 `to`。
pub(super) fn reaches(program: &Program, from: &str, to: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![from.to_owned()];
    while let Some(name) = pending.pop() {
        if name == to { return true; }
        if !seen.insert(name.clone()) { continue; }
        let Some(region) = program.regions.get(&name) else { continue };
        pending.extend(region.header.lower.iter().cloned());
        pending.extend(region.steps.iter().filter_map(|step| match &step.op {
            faux_exec::ir::Op::Call(_, target, _) => Some(target.clone()),
            _ => None,
        }));
    }
    false
}

/// 被调者的 `Callee` 事实：签名与是否可能挂起。会话选版按同一函数在会话程序上重算比较。
pub(crate) fn callee_fact(program: &Program, callee: &str) -> Option<String> {
    use faux_exec::abi::{Domain, EntryKey, EntryKind, Fact, Meter};
    let key = EntryKey { region: callee.to_owned(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind: EntryKind::Call };
    faux_pipeline::premises::fact_value(program, &Fact::Callee(key))
}

/// 从入口块可达的块，按逆后序。
fn reverse_postorder(function: &Function) -> Vec<&Block> {
    let index: BTreeMap<BlockId, usize> = function.blocks.iter().enumerate().map(|(index, block)| (block.id, index)).collect();
    let mut seen = vec![false; function.blocks.len()];
    let mut order = vec![];
    let mut stack = vec![(0, 0)];
    seen[0] = true;
    while let Some((block, next)) = stack.pop() {
        if let Some(successor) = physical::successors(&function.blocks[block].end.term).get(next) {
            stack.push((block, next + 1));
            let successor = index[successor];
            if !seen[successor] {
                seen[successor] = true;
                stack.push((successor, 0));
            }
        } else {
            order.push(&function.blocks[block]);
        }
    }
    order.reverse();
    order
}

/// 没有效果、结果无人使用就不必发射的指令：纯计算、位置的根与投影、世界读。
fn skippable(op: &Op) -> bool {
    use faux_mid::effects::Family;
    let effect = faux_mid::effects::effect(op);
    matches!(effect.family, Family::Pure | Family::Float | Family::Root | Family::WorldRead)
        && !effect.fails && effect.writes.is_empty() && !effect.callback && !effect.fresh
}

/// 要发射的指令结果：被终结指令、有效果的指令或另一条要发射的指令用到的值。断言只在带陷阱时
/// 算使用，所以只为断言算的条件（连同它上游的有效性读）在发布构建里整条不发射。
fn needed_values(function: &Function, traps: bool) -> BTreeSet<ValueId> {
    let mut definitions = BTreeMap::new();
    let mut pending = vec![];
    for block in &function.blocks {
        pending.extend(faux_mid::verify::term_uses(&block.end.term));
        for inst in &block.body {
            for (value, _) in &inst.results { definitions.insert(*value, inst); }
            let live = match &inst.op { Op::Assume(..) => traps, op => !skippable(op) };
            if live { pending.extend(faux_mid::verify::op_uses(&inst.op)); }
        }
    }
    let mut needed = BTreeSet::new();
    while let Some(value) = pending.pop() {
        if needed.insert(value) && let Some(inst) = definitions.get(&value) && skippable(&inst.op) {
            pending.extend(faux_mid::verify::op_uses(&inst.op));
        }
    }
    needed
}

/// 块号对应的块；遍会删块，块号不一定等于下标。
fn block_of(function: &Function, id: BlockId) -> &Block {
    function.blocks.iter().find(|block| block.id == id).expect("跳转目标块存在")
}
