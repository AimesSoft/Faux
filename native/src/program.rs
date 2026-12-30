use crate::{
    ir::{self, Cell, Fun, Module, Sig, Val, int},
    number::{self, Mode, Num},
};
use faux_exec::{
    abi::{Layout, Ty},
    ir::{Builtin, IntArithmetic, Op, Program, Region, Site},
    number::{Number, NumericOp, Overflow},
};
use std::collections::{BTreeMap, BTreeSet};

pub mod publication;
pub mod region;
mod distance;
use distance::{distance_call, distance_shape};
mod hosted;
mod frames;
mod partial;
pub mod run;
mod stack;

pub(crate) fn interpreted_tasks(program: &Program) -> BTreeSet<String> {
    let sleeping = sleepers(program);
    let mut started = BTreeSet::new();
    let mut called = BTreeSet::new();
    for region in program.regions.values() {
        for step in &region.steps {
            match &step.op {
                Op::Start(name, _) | Op::Schedule(name, ..) => {
                    started.insert(name.clone());
                }
                Op::Call(_, name, _) => {
                    called.insert(name.clone());
                }
                Op::Next(..) => {
                    called.extend(region.header.lower.clone());
                }
                _ => {}
            }
        }
    }
    started
        .into_iter()
        .filter(|name| {
            sleeping.contains(name)
                && !called.contains(name)
                && program.regions[name]
                    .steps
                    .iter()
                    .all(|step| match &step.op {
                        Op::Yield
                        | Op::Mark
                        | Op::Charge(_)
                        | Op::Jump(_)
                        | Op::Back(_)
                        | Op::Branch(..)
                        | Op::Int(..)
                        | Op::Const(..)
                        | Op::Copy(..)
                        | Op::Numeric(..)
                        | Op::Local(..)
                        | Op::ReadOnlyLocal(..)
                        | Op::Resource(..)
                        | Op::Field(..)
                        | Op::Read(..)
                        | Op::Write(..)
                        | Op::ProbeComponentPlace(..)
                        | Op::Return(_) => true,
                        Op::Call(_, target, _) => !sleeping.contains(target),
                        Op::Builtin(dst, Builtin::Min | Builtin::Max, _, _) => matches!(
                            &program.config.layouts
                                [layout_id(slot_type(&program.regions[name], dst))],
                            Layout::I32
                        ),
                        _ => false,
                    })
        })
        .collect()
}

const WORD: ir::Ty = ir::Ty::I(64);
const STATUS: ir::Ty = ir::Ty::I(32);
const PTR: ir::Ty = ir::Ty::Ptr;
const LEAVE: i128 = -1;
const OVERLAP: i128 = -2;
const WORDS: i128 = -3;
const ARRAY_WORDS: i128 = -4;
const RESUME: i128 = -5;
const TABLE_CALL: i128 = -6;
const TABLE_READ_PAIR: i128 = -7;
const HOSTED_CALL: i128 = -8;
/// 交出本层的同步调用，让当前工作循环继续执行子帧，不占用宿主递归栈。
const FRAME_CALL: i128 = -9;
const TABLE_DISTANCE_DONE: i32 = 16;
const STACK_INDEX_BOUNDS: u32 = 17;
/// 容器位置有效，映射里没有这个键。
const MISSING_KEY: u32 = 18;
pub(crate) const HOST_ERROR: u32 = 12;

fn sleeping(region: &Region) -> bool {
    region.steps.iter().any(|step| matches!(step.op, Op::Yield))
}

pub(crate) fn sleepers(program: &Program) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    loop {
        let size = set.len();
        for (name, region) in &program.regions {
            if sleeping(region)
                || region.steps.iter().any(|step| match &step.op {
                    Op::Call(_, target, _) => set.contains(target),
                    Op::Next(..) => region
                        .header
                        .lower
                        .as_ref()
                        .is_some_and(|target| set.contains(target)),
                    _ => false,
                })
            {
                set.insert(name.clone());
            }
        }
        if size == set.len() {
            return set;
        }
    }
}

fn saved_slots(region: &Region) -> BTreeMap<String, Ty> {
    region
        .header
        .slots
        .clone()
        .into_iter()
        .chain(region.header.signature.params.iter().cloned())
        .collect()
}

fn word(value: usize) -> Val {
    int(64, value as i128)
}
fn abi() -> Sig {
    Sig(STATUS, [vec![PTR; 7], vec![WORD]].concat())
}
fn bridge_abi() -> Sig {
    Sig(STATUS, vec![PTR, WORD, WORD, WORD, WORD, PTR, PTR])
}
fn runtime_ids(program: &Program) -> faux_runtime::RuntimeIds {
    let config = &program.config;
    faux_runtime::RuntimeIds {
        components: config.components.keys().cloned().collect(),
        resources: config.resources.keys().cloned().collect(),
        fields: config
            .layouts
            .values()
            .filter_map(|layout| match layout {
                Layout::Record(fields) => Some(fields.keys().cloned()),
                _ => None,
            })
            .flatten()
            .collect(),
        variants: config
            .layouts
            .values()
            .filter_map(|layout| match layout {
                Layout::Sum(cases) => Some(cases.keys().cloned()),
                _ => None,
            })
            .flatten()
            .collect(),
        entries: config
            .layouts
            .values()
            .filter_map(|layout| match layout {
                Layout::RegistryId(entries) => Some(entries.iter().cloned()),
                _ => None,
            })
            .flatten()
            .collect(),
    }
}

const HOT_LOAD: usize = 0;
const HOT_STORE: usize = 1;
const HOT_FIELD: usize = 2;
const HOT_COMPONENT: usize = 3;
fn hot_abi() -> Sig {
    Sig(STATUS, vec![PTR, WORD, WORD, WORD, PTR])
}
fn slot_type<'a>(region: &'a Region, id: &str) -> &'a Ty {
    region.header.slots.get(id).unwrap_or_else(|| {
        &region
            .header
            .signature
            .params
            .iter()
            .find(|(key, _)| key == id)
            .unwrap()
            .1
    })
}
fn layout_id(ty: &Ty) -> &str {
    match ty {
        Ty::Value(id) | Ty::Inout(id) | Ty::ReadOnly(id) | Ty::Maybe(id) => id,
        _ => unreachable!("游标不是值布局"),
    }
}
fn scalar(layout: &Layout) -> bool {
    matches!(
        layout,
        Layout::Bool
            | Layout::Entity
            | Layout::I32
            | Layout::I64
            | Layout::Number(_)
            | Layout::RegistryId(_)
            | Layout::Snapshot
    )
}
fn numeric(layout: &Layout) -> Option<Num> {
    Some(match Number::of(layout)? {
        Number::Integer {
            bits,
            signed,
            overflow,
        } => Num::Int(
            bits.into(),
            signed,
            match overflow {
                Overflow::Check => Mode::Check,
                Overflow::Wrap => Mode::Wrap,
                Overflow::Saturate => Mode::Sat,
            },
        ),
        Number::Fix => Num::Fix,
        Number::F32 => Num::F32,
        Number::F64 => Num::F64,
    })
}
fn operand(fun: &mut Fun, value: Val, num: Num) -> Val {
    if num == Num::F32 {
        let narrowed = fun.cast("trunc", &value, ir::Ty::I(32));
        return fun.bits(&narrowed, ir::Ty::F32);
    }
    if num == Num::F64 {
        return fun.bits(&value, ir::Ty::F64);
    }
    if num.ty() == WORD {
        value
    } else {
        fun.cast("trunc", &value, num.ty())
    }
}
fn widen(fun: &mut Fun, mut value: Val) -> Val {
    value = match value.ty {
        ir::Ty::F32 => fun.bits(&value, ir::Ty::I(32)),
        ir::Ty::F64 => fun.bits(&value, WORD),
        _ => value,
    };
    if value.ty == WORD {
        value
    } else {
        fun.cast("zext", &value, WORD)
    }
}
/// 整数在共享世界里的规范字：该值的 64 位补码——有符号的符号扩展，无符号的零扩展。
/// 所有整数布局（含 `Layout::I32`）的常量、算术结果、写回世界的字和按字相等比较都按它。
pub(crate) fn canonical_word(bits: u8, signed: bool, raw: u64) -> u64 {
    if signed {
        let shift = 64 - u32::from(bits);
        (((raw << shift) as i64) >> shift) as u64
    } else {
        raw & (u64::MAX >> (64 - u32::from(bits)))
    }
}
/// 整数结果按规范字扩成 64 位字：有符号符号扩展，无符号零扩展。
fn widen_number(fun: &mut Fun, mut value: Val, num: Num) -> Val {
    value = match value.ty {
        ir::Ty::F32 => fun.bits(&value, ir::Ty::I(32)),
        ir::Ty::F64 => fun.bits(&value, WORD),
        _ => value,
    };
    if value.ty == WORD {
        return value;
    }
    let signed = matches!(num, Num::Int(_, true, _));
    fun.cast(if signed { "sext" } else { "zext" }, &value, WORD)
}

fn successors(op: &Op, pc: usize, sites: &BTreeMap<Site, usize>) -> Vec<usize> {
    let target = |id: &str| sites[&id.parse::<Site>().unwrap()];
    match op {
        Op::Return(_) | Op::Todo => vec![],
        Op::Jump(to) | Op::Back(to) => vec![target(to)],
        Op::Branch(_, yes, no) => vec![target(yes), target(no)],
        Op::AdvanceFrozen(_, _, end)
        | Op::AdvanceInput(_, _, end)
        | Op::ProbeComponentPlace(_, _, _, _, end)
        | Op::ProbePlace(_, _, _, end)
        | Op::AdvanceQuery(_, _, end)
        | Op::AdvanceArray(_, _, end)
        | Op::Row(_, _, end) => vec![pc + 1, target(end)],
        _ => vec![pc + 1],
    }
}

enum Offset<'a> {
    Field(usize),
    Index(&'a str),
}

fn adjacent_projection<'a>(
    program: &Program,
    region: &'a Region,
    predecessors: &[Vec<usize>],
    pc: usize,
) -> Option<(&'a str, Offset<'a>)> {
    let (Op::Read(_, place) | Op::Write(place, _)) = &region.steps[pc].op else {
        return None;
    };
    if pc < 2 || predecessors[pc] != [pc - 1] || predecessors[pc - 1] != [pc - 2] {
        return None;
    }
    let Op::Resource(base, resource) = &region.steps[pc - 2].op else {
        return None;
    };
    let layout = &program.config.layouts[&program.config.resources[resource].0];
    let offset = match (&region.steps[pc - 1].op, layout) {
        (Op::Field(dst, source, field), Layout::Record(fields))
            if dst == place
                && source == base
                && fields
                    .values()
                    .all(|id| scalar(&program.config.layouts[id])) =>
        {
            Offset::Field(fields.keys().position(|name| name == field)?)
        }
        (Op::Index(dst, source, index), Layout::Array(item) | Layout::FixedArray(item, _))
            if dst == place && source == base && scalar(&program.config.layouts[item]) =>
        {
            Offset::Index(index)
        }
        _ => return None,
    };
    Some((base, offset))
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Image {
    pub ll: String,
    /// 只在生成 JIT 代码时记录。候选只需要标量调用窗口，实际目标须在会话链接时核实。
    #[serde(skip)]
    pub(crate) scalar_entries: BTreeMap<usize, bool>,
    /// 这些普通入口在调用处保存活槽，子调用在同一执行循环中压帧。
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) heap_calls: BTreeSet<String>,
    pub symbols: BTreeMap<String, usize>,
    pub sites: Vec<Site>,
    direct_ids: Option<faux_runtime::RuntimeIds>,
    region_fields: bool,
    sealed_pairs: bool,
    hosted: Vec<hosted::Lowering>,
    #[serde(default)]
    hosted_data: hosted::StaticData,
    shared: Option<SharedRegions>,
    /// 没有用上优化形、退回执行形发射器的区域版本。
    #[serde(default)]
    pub fallbacks: Vec<Fallback>,
}

/// 区域入口的一个版本没能从优化形发射，改用执行形发射器：结果相同，代码慢得多，所以要报出来。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fallback {
    pub function: String,
    /// `full` 全速版，`table` 读表版。
    pub version: String,
    pub reason: String,
}

impl Fallback {
    fn new(function: &str, tabled: bool, reason: String) -> Self {
        Self { function: function.into(), version: if tabled { "table" } else { "full" }.into(), reason }
    }
}

/// 共享世界镜像的区域入口。区域代码全部在构建时从本体程序编出，本体编号烘成常量，
/// 和给 iOS 出的目标文件同一来源；会话装载时只核对编号、按发布结果挑入口，不生成机器码。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SharedRegions {
    /// 构建时用的本体编号；会话编号表的本体段须与它逐项一致。
    base: faux_runtime::RuntimeIds,
    /// 每个能降级的函数：`[全速版, 读表版, 调用处带检查的读表版]` 在 `Image::hosted` 里的序号。
    versions: BTreeMap<String, [Option<usize>; 3]>,
    /// 展开标量中间层、保留叶调用槽的读表入口，仍要逐一检查被展开的函数。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    partial: BTreeMap<String, usize>,
    /// 构建时不能降级的函数及第一处拒绝。
    unlowered: BTreeMap<String, String>,
    /// 本会话挑中的入口：函数 → `Image::hosted` 序号。
    enabled: BTreeMap<String, usize>,
    /// 挑中的入口里展开过、但本会话要改由解释器执行的被调者。
    #[serde(default)]
    patched: BTreeSet<String>,
}

#[test]
fn shared_table_keeps_one_copy_of_numeric_intrinsics() {
    let convert = "declare i128 @llvm.fptosi.sat.i128.f64(double)\n";
    let rounding = "declare double @llvm.round.f64(double)\n";
    let mut both = format!("{convert}define void @region0() {{ ret void }}\n");
    append_module(&mut both, &format!("{convert}{rounding}define void @region1() {{ ret void }}\n"));
    assert_eq!(both, format!("{convert}define void @region0() {{ ret void }}\n{rounding}define void @region1() {{ ret void }}\n"));
}

impl Image {
    /// 静态链接须保留所有候选入口，包括本次会话未选中的版本。
    pub fn hosted_symbols(&self) -> impl Iterator<Item = (&str, &str)> {
        self.hosted.iter().map(|entry| (entry.symbol.as_str(), entry.target.as_str()))
    }

    pub fn hosted_source(&self) -> Option<(&'static str, String)> {
        (!self.hosted.is_empty()).then(|| (include_str!("../../runtime/include/n3.h"),
            self.hosted.iter().fold(hosted::prelude().to_owned(), |source, entry| source + &entry.source)))
    }

    /// 同一份区域代码，按源码长度均分成至多 `parts` 个能各自编译的文件。入口之间互不引用，怎么分都一样。
    pub fn hosted_units(&self, parts: usize) -> Vec<String> {
        let mut entries: Vec<_> = self.hosted.iter().map(|entry| entry.source.as_str()).collect();
        entries.sort_by_key(|source| std::cmp::Reverse(source.len()));
        let mut units = vec![String::new(); parts.clamp(1, entries.len().max(1))];
        for source in entries {
            let smallest = units.iter_mut().min_by_key(|unit| unit.len()).unwrap();
            smallest.push_str(source);
        }
        units.into_iter().filter(|unit| !unit.is_empty()).map(|unit| hosted::prelude().to_owned() + &unit).collect()
    }

    /// 走区域路径的函数名：封闭镜像按入口序号列全部入口，共享世界镜像列本会话挑中的。
    pub fn hosted_entries(&self) -> Vec<&str> {
        match &self.shared {
            Some(shared) => shared.enabled.keys().map(String::as_str).collect(),
            None => self.hosted.iter().map(|entry| entry.target.as_str()).collect(),
        }
    }

    /// 共享世界镜像本会话挑中的入口用的是不是读表版。
    pub fn hosted_tabled(&self, name: &str) -> Option<bool> {
        let shared = self.shared.as_ref()?;
        shared.enabled.get(name).map(|&index| self.hosted[index].tabled)
    }

    /// 兼容旧调用者。原生桥的可用性已在选版时检查，发布后的计划可以直接传给会话。
    pub fn interpret_bridged(&self, plan: &faux_exec::abi::SessionPlan) -> faux_exec::abi::SessionPlan {
        plan.clone()
    }

    /// 用冻结计划绑定镜像符号，并为已选的原生入口匹配区域实现。
    /// 没有区域实现的原生入口保留原生桥，解释入口不参与链接。
    pub fn bind_shared_plan(
        &mut self,
        program: &Program,
        plan: &faux_exec::abi::SessionPlan,
        table: &BTreeMap<String, usize>,
    ) -> Result<Vec<(String, String)>, String> {
        self.bind_with_delta(program, plan, table, &BTreeMap::new())
    }

    pub(crate) fn bind_with_delta(
        &mut self,
        program: &Program,
        plan: &faux_exec::abi::SessionPlan,
        table: &BTreeMap<String, usize>,
        delta: &BTreeMap<String, usize>,
    ) -> Result<Vec<(String, String)>, String> {
        use faux_exec::abi::Binding;
        let mut symbols = BTreeMap::new();
        for (key, binding) in &plan.entries {
            if let Binding::Signed(symbol) | Binding::Bridge(symbol) = binding {
                let index = self.symbols.get(&key.region).into_iter().chain(table.get(&key.region)).chain(delta.get(&key.region))
                    .find(|index| *symbol == format!("region{index}"))
                    .ok_or_else(|| format!("原生符号 {symbol} 不属于区域 {}", key.region))?;
                if symbols.insert(key.region.clone(), *index).is_some_and(|old| old != *index) {
                    return Err(format!("同一区域绑定了不同原生符号：{}", key.region));
                }
            }
        }
        let sealed = std::mem::replace(&mut self.symbols, symbols);
        Ok(self.select_shared_hosted(program, plan, &sealed, table))
    }

    /// 共享世界镜像构建时用的本体编号；会话须按它分段编号（本体段在前）。
    pub fn base_ids(&self) -> Option<&faux_runtime::RuntimeIds> {
        self.shared.as_ref().map(|shared| &shared.base)
    }

    /// 共享世界会话按发布结果从构建时编好的区域入口里挑选，不生成代码。入口自己和它展开的每个被调者，
    /// 其全部入口都必须绑定在同一个本体原生符号上：`sealed` 里的全速版，或 `table` 里的读表版；
    /// 有读表版参与时用该函数的读表版入口，常量、字面量和冻结表在装载时从会话程序填表。
    /// 入口代码依赖的布局形状须在会话程序里未变。`program` 是本会话装载后的程序。
    /// 返回未挑中的函数及原因。
    pub fn select_shared_hosted(&mut self, program: &Program, plan: &faux_exec::abi::SessionPlan,
        sealed: &BTreeMap<String, usize>, table: &BTreeMap<String, usize>) -> Vec<(String, String)>
    {
        use faux_exec::abi::{Binding, EntryKind};
        let Some(shared) = &mut self.shared else { return vec![] };
        // Some(false) 全速版，Some(true) 读表版，None 其余（VM、桥接或各入口不一致）。
        let version = |name: &str| -> Option<bool> {
            let mut symbols = plan.entries.iter().filter(|(key, _)| key.region == name)
                .map(|(_, binding)| match binding { Binding::Signed(symbol) => Some(symbol.as_str()), _ => None });
            let first = symbols.next()??;
            if !symbols.all(|symbol| symbol == Some(first)) { return None; }
            let at = |index: Option<&usize>| index.is_some_and(|index| first == format!("region{index}"));
            if at(sealed.get(name)) { Some(false) } else if at(table.get(name)) { Some(true) } else { None }
        };
        let sleeping = sleepers(program);
        let candidates = plan.entries.iter()
            .filter(|(key, _)| matches!(key.kind, EntryKind::Root | EntryKind::Call))
            .map(|(key, _)| key.region.clone()).collect::<BTreeSet<_>>();
        shared.enabled.clear();
        shared.patched.clear();
        let mut rejected = Vec::new();
        for name in &candidates {
            let pick = || -> Result<usize, String> {
                if sleeping.contains(name) { return Err("可让出".into()); }
                if self.heap_calls.contains(name) { return Err("调用环需要保有逻辑帧的原生入口".into()); }
                let own = version(&name).ok_or("未绑定本体原生版")?;
                let versions = shared.versions.get(name)
                    .ok_or_else(|| shared.unlowered.get(name).cloned().unwrap_or_else(|| "构建时没有区域版".into()))?;
                let fits = |index: Option<usize>| -> Result<usize, String> {
                    let index = index.ok_or("没有可用的区域版")?;
                    let lowering = &self.hosted[index];
                    for callee in &lowering.inlined {
                        let callee_tabled = version(callee).ok_or_else(|| format!("展开的被调者 {callee} 未绑定本体原生版"))?;
                        if callee_tabled && !lowering.tabled { return Err("读表版不能降级".into()); }
                    }
                    lowering.layouts_hold(program)?;
                    // 区域内调用经入口槽，被调者换版或改由解释器执行都不牵连调用者；只要求被调者的签名与可否挂起没变。
                    for (callee, expected) in lowering.calls.iter().zip(&lowering.callee_facts)
                        .chain(lowering.guards.iter().map(|(callee, fact)| (callee, fact))) {
                        if hosted::optimized::callee_fact(program, callee).as_ref() != Some(expected) {
                            return Err(format!("区域调用 {callee} 的被调者前提不成立（签名或可否挂起已变）"));
                        }
                    }
                    Ok(index)
                };
                // 全速版失效时先查保留了中间层的入口。中间层本身失效则用逐次查表的版本。
                let tabled = || fits(shared.partial.get(name).copied())
                    .or_else(|_| fits(versions[1]))
                    .or_else(|error| fits(versions[2]).map_err(|_| error));
                if own { tabled() } else { fits(versions[0]).or_else(|_| tabled()) }
            };
            match pick() {
                Ok(index) => {
                    let guards = self.hosted[index].guards.iter().map(|(callee, _)| callee);
                    shared.patched.extend(guards.filter(|callee| version(callee).is_none()).cloned());
                    shared.enabled.insert(name.clone(), index);
                }
                Err(reason) => rejected.push((name.clone(), reason)),
            }
        }
        self.recheck_guard_locals(program, &mut rejected);
        rejected
    }

    /// 旧目录中排在 inout 之前的 ref 可能在数组分离前取到地址。
    /// 仅当这样的借用实际跨实现时，改用同镜像中保留逻辑位置的原生入口。
    pub(crate) fn recheck_guard_locals(&mut self, program: &Program, rejected: &mut Vec<(String, String)>) {
        let Some(shared) = &mut self.shared else { return };
        shared.enabled.retain(|name, index| {
            let Some(lowering) = self.hosted.get(*index) else {
                rejected.push((name.clone(), "缺少已选区域的入口".into()));
                return false;
            };
            if lowering.stable_guard_locals || !lowering.layouts.values().any(|ty| matches!(ty, Layout::Array(_))) {
                return true;
            }
            for (callee, _) in &lowering.guards {
                if !shared.patched.contains(callee) { continue; }
                let Some(region) = program.regions.get(callee) else {
                    rejected.push((name.clone(), format!("旧守卫的被调者 {callee} 不存在")));
                    return false;
                };
                let mut read = false;
                for (_, ty) in &region.header.signature.params {
                    if read && matches!(ty, Ty::Inout(_)) {
                        rejected.push((name.clone(), format!("旧守卫 {callee} 不能稳定转发局部数组中的别名")));
                        return false;
                    }
                    read |= matches!(ty, Ty::ReadOnly(_));
                }
            }
            true
        });
    }

    pub fn sealed_region_source(&self) -> Option<(&'static str, &'static str)> {
        self.sealed_pairs.then_some((
            include_str!("../../runtime/include/n3.h"),
            include_str!("program/paired_region.c"),
        ))
    }

    pub fn direct_ids(&self) -> Option<&faux_runtime::RuntimeIds> {
        self.direct_ids.as_ref()
    }

    pub fn append_table(&mut self, table: Image) {
        self.region_fields = table.region_fields;
        self.sites.extend(table.sites);
        append_module(&mut self.ll, &table.ll);
    }

    /// 附加共享世界区域字段访问助手（供 `MixedTable` 链接 `n6_region_load`/`store`/`read4`）。
    pub fn attach_region_fields(&mut self) {
        if !self.region_fields {
            self.ll.push_str(&region::field_image());
            self.region_fields = true;
        }
    }

    pub fn has_region_fields(&self) -> bool {
        self.region_fields
    }

    /// 构造用于 AOT 预编译制品包导出的精简副本：剥离仅编译期使用的 LLVM IR (`ll`)
    /// 与每个区域入口的 C 源码 (`hosted[i].source`)，避免在 `bundle.json` 中携带数 MB 冗余文本。
    pub fn stripped_for_bundle(&self) -> Self {
        let mut copy = self.clone();
        copy.ll.clear();
        // 仅物化本次 JIT 批次时使用，与目录反序列化时的空表一致。
        copy.scalar_entries.clear();
        for entry in &mut copy.hosted {
            entry.source.clear();
        }
        copy
    }
}

pub fn numbered_ids(ids: &faux_runtime::RuntimeIds) -> [Vec<&str>; 5] {
    [&ids.components, &ids.resources, &ids.fields, &ids.entries, &ids.variants]
        .map(|table| (0..=u32::MAX).map_while(|id| table.identity(id)).collect())
}

fn slot_uses(region: &Region) -> BTreeMap<String, usize> {
    fn count(value: serde_json::Value, uses: &mut BTreeMap<String, usize>) {
        match value {
            serde_json::Value::String(name) => *uses.entry(name).or_default() += 1,
            serde_json::Value::Array(items) => items.into_iter().for_each(|item| count(item, uses)),
            serde_json::Value::Object(fields) => {
                for (name, item) in fields {
                    *uses.entry(name).or_default() += 1;
                    count(item, uses);
                }
            }
            _ => {}
        }
    }
    let mut uses = BTreeMap::new();
    for step in &region.steps {
        count(serde_json::to_value(&step.op).unwrap(), &mut uses);
    }
    uses
}

fn record_pair<'a>(
    program: &Program, region: &'a Region, pc: usize,
    predecessors: &[Vec<usize>], uses: &BTreeMap<String, usize>,
) -> Option<([&'a str; 2], [&'a str; 2])> {
    let [first, second, third, fourth] = region.steps.get(pc..pc + 4)? else { return None };
    let (Op::Field(a, left, field), Op::Read(x, p), Op::Field(b, right, other), Op::Read(y, q)) =
        (&first.op, &second.op, &third.op, &fourth.op) else { return None };
    let layout = layout_id(slot_type(region, x));
    let Layout::Record(fields) = &program.config.layouts[layout] else { return None };
    (a == p && b == q && field == other && uses[a] == 2 && uses[b] == 2
        && x != right && a != right && b != x && x != y
        && layout_id(slot_type(region, y)) == layout
        && fields.len() == 2 && fields.values().all(|id| scalar(&program.config.layouts[id]))
        && (1..=3).all(|offset| predecessors[pc + offset] == [pc + offset - 1]))
        .then_some(([left, right], [x, y]))
}

fn immediate_words(
    program: &Program,
    region: &Region,
    predecessors: &[Vec<usize>],
) -> BTreeSet<usize> {
    let uses = slot_uses(region);
    region
        .steps
        .windows(2)
        .enumerate()
        .filter_map(|(pc, steps)| {
            let (Op::Field(field, _, _), Op::Read(dst, source)) = (&steps[0].op, &steps[1].op)
            else {
                return None;
            };
            (field == source
                && predecessors[pc + 1] == [pc]
                && uses[field] == 2
                && region.header.slots.contains_key(field)
                && scalar(&program.config.layouts[layout_id(slot_type(region, dst))]))
            .then_some(pc)
        })
        .collect()
}

fn private_slots(region: &Region) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut candidates = BTreeSet::new();
    let mut exposed = BTreeSet::new();
    let mut writes = BTreeSet::new();
    let mut fields = BTreeMap::new();
    fn collect(value: serde_json::Value, names: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::String(name) => {
                names.insert(name);
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    collect(item, names);
                }
            }
            serde_json::Value::Object(fields) => {
                for (name, item) in fields {
                    names.insert(name);
                    collect(item, names);
                }
            }
            _ => {}
        }
    }
    for step in &region.steps {
        match &step.op {
            Op::Local(dst, src) | Op::ReadOnlyLocal(dst, src) => {
                candidates.insert(dst.clone());
                exposed.insert(src.clone());
            }
            Op::Field(dst, src, _) => {
                if fields.insert(dst.clone(), src.clone()).is_some() {
                    exposed.insert(dst.clone());
                }
            }
            Op::Read(dst, _) => {
                exposed.insert(dst.clone());
            }
            Op::Write(dst, src) => {
                writes.insert(dst.clone());
                exposed.insert(src.clone());
            }
            other => collect(serde_json::to_value(other).unwrap(), &mut exposed),
        }
    }
    exposed.extend(
        region
            .header
            .signature
            .params
            .iter()
            .map(|(name, _)| name.clone()),
    );
    let projected: BTreeSet<_> = fields.values().cloned().collect();
    for (child, parent) in &fields {
        if exposed.contains(child)
            || writes.contains(child)
            || projected.contains(child)
            || candidates.contains(child)
            || writes.contains(parent)
        {
            exposed.insert(parent.clone());
        }
    }
    candidates.retain(|name| !exposed.contains(name) && !fields.contains_key(name));
    let children = fields
        .into_iter()
        .filter(|(_, parent)| candidates.contains(parent))
        .map(|(child, _)| child)
        .collect();
    (candidates, children)
}

pub fn lower(program: &Program, roots: &[String]) -> Result<Image, String> {
    lower_with_prefix(program, roots, "region", false, None)
}

pub fn lower_all_native(program: &Program, roots: &[String]) -> Result<Image, String> {
    lower_plan(program, roots, "region", false, false, None, None, BTreeSet::new(), true, &BTreeMap::new(), Scope::Standalone)
}

thread_local! {
    static PHYSICAL: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static INLINING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static ASSUME_TRAPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 区域代码是否带断言陷阱。
pub(crate) fn assume_traps() -> bool {
    ASSUME_TRAPS.with(std::cell::Cell::get)
}

/// 在 `f` 内降级出的区域代码带断言陷阱：凭凭据删去的检查、凭已校验的前置事实省去的访问检查
/// 都在原处求值，不成立时整帧以专用故障退出，会话把它报成内部错误。用来核对中端的证明在真实
/// 负载上零触发；只影响当前线程。
pub fn with_assume_traps<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { ASSUME_TRAPS.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(ASSUME_TRAPS.with(|flag| flag.replace(true)));
    f()
}

/// 在 `f` 内降级出的区域代码不展开调用，未内联的调用一律经入口槽；供测试区域内调用与量具对照，
/// 只影响当前线程。
pub fn without_inlining<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { INLINING.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(INLINING.with(|flag| flag.replace(false)));
    f()
}

/// 区域代码是否做物理化：描述符的解析结果在两次回调之间复用。
pub(crate) fn physical_enabled() -> bool {
    PHYSICAL.with(std::cell::Cell::get)
}

/// 在 `f` 内降级出的区域代码不做物理化，每次访问都从区域上下文解析描述符，供量具做前后对照；
/// 只影响当前线程。
pub fn without_physicalization<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { PHYSICAL.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(PHYSICAL.with(|flag| flag.replace(false)));
    f()
}

/// 全速版单个函数展开后的普通指令上限：更大的被调者留在入口槽后面。事实分析的代价随函数体量
/// 超线性增长，整份展开会让装载期的中端各遍跑到分钟级。
const INLINE_CALLER_LIMIT: usize = 4000;

/// 所有独立入口都绑定到原生版的区域，供字节码装载器跳过独立优化。
pub fn native_regions(plan: &faux_exec::abi::SessionPlan) -> BTreeSet<String> {
    use faux_exec::abi::Binding;
    let mut native = BTreeSet::new();
    let mut code = BTreeSet::new();
    for (key, binding) in &plan.entries {
        match binding {
            Binding::Signed(_) | Binding::Bridge(_) => {
                native.insert(key.region.clone());
            }
            Binding::CheckedCode(name) => code.extend([key.region.clone(), name.clone()]),
        }
    }
    native.retain(|name| !code.contains(name));
    native
}

/// 区域代码的优化形：全速版按体量上限展开非递归调用，读表版只展开小叶函数；再把局部提升成
/// SSA 值，全速版折叠常量（读表版的常量与表内容可被补丁改，从字表读，不折叠）；之后合并重复读、
/// 转发存后读，凭结构性恒真、值域与仍然成立的事实把检查改成断言，把两本账放进观察者之间的
/// SSA 值；全速版再给没有观察者的计数循环做带守卫的快版（批量预检、下标对长度）。各遍自己校验
/// 输入输出，最后整体再过一次校验器。
pub fn optimized_module(program: &Program, tabled: bool) -> Result<faux_mid::ir::Module, String> {
    let options = if tabled { faux_mid::inline::Options::replaceable(INLINE_CALLER_LIMIT) } else { faux_mid::inline::Options::capped(INLINE_CALLER_LIMIT) };
    let build = if tabled { faux_mid::build::open_module } else { faux_mid::build::module };
    let module = build(program).map_err(|error| format!("无法构建优化形：{error}"))?;
    let module = if INLINING.with(std::cell::Cell::get) {
        faux_mid::inline::step(&module, options).map_err(|error| format!("内联失败：{error}"))?.module
    } else {
        module
    };
    optimize_inlined(module, tabled)
}

fn optimize_inlined(module: faux_mid::ir::Module, tabled: bool) -> Result<faux_mid::ir::Module, String> {
    let module = faux_mid::promote::step(&module).map_err(|error| format!("局部提升失败：{error}"))?.module;
    let mut module = if tabled {
        module
    } else {
        faux_mid::fold::step(&module, &faux_exec::abi::Names::new(), faux_mid::fold::Options::closed())
            .map_err(|error| format!("折叠失败：{error}"))?
    };
    faux_mid::narrow::run(&mut module);
    faux_mid::memory::eliminate(&mut module);
    faux_mid::checks::eliminate(&mut module);
    faux_mid::meter::localize(&mut module);
    // 循环版本化凭的计费上界与下标区间来自常量；读表版的常量可被补丁改，不做。
    if !tabled {
        let versioned = faux_mid::version::run(&mut module);
        faux_mid::checks::eliminate_in(&mut module, &versioned);
    }
    faux_mid::verify::verify(&module).map_err(|errors| format!("优化形校验失败：{errors:?}"))?;
    faux_mid::meter::verify(&module).map_err(|errors| format!("余额局部化校验失败：{errors:?}"))?;
    Ok(module)
}

/// 全速版和读表版的优化形，互不依赖，能开线程时同时做。
fn optimized_modules(program: &Program) -> Result<[faux_mid::ir::Module; 2], String> {
    if cfg!(target_family = "wasm") {
        return Ok([optimized_module(program, false)?, optimized_module(program, true)?]);
    }
    let inlining = INLINING.with(std::cell::Cell::get);
    std::thread::scope(|scope| {
        let tabled = scope.spawn(move || {
            INLINING.with(|flag| flag.set(inlining));
            optimized_module(program, true)
        });
        let closed = optimized_module(program, false);
        let tabled = tabled.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Ok([closed?, tabled?])
    })
}

/// 封闭全原生镜像，`targets` 走区域路径：段根直接进入；其余是同步调用入口，
/// 旧路径的调用者经宿主桥进入同一个区域实现，参数和返回值须为定长值。
pub fn lower_all_native_hosted(program: &Program, roots: &[String], targets: &[String]) -> Result<Image, String> {
    let ids = runtime_ids(program);
    let module = optimized_module(program, false)?;
    let sleeping = sleepers(program);
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for target in targets {
        if seen.insert(target.clone()) { entries.push(target.clone()); }
    }
    let mut cursor = 0;
    while cursor < entries.len() {
        let target = entries[cursor].clone();
        cursor += 1;
        for step in &program.regions[&target].steps {
            let Op::Call(_, callee, _) = &step.op else { continue };
            if seen.contains(callee) { continue; }
            let mut probe = hosted::StaticData::default();
            let compiled = hosted::Lowering::compile_optimized(program, &module, &ids, callee, 0, false, false, None, &mut probe)
                .or_else(|_| hosted::Lowering::compile(program, &ids, callee, 0, false, false, false, false, &mut probe));
            if compiled.is_ok() {
                seen.insert(callee.clone());
                entries.push(callee.clone());
            }
        }
    }
    // 区域内调用只进有区域入口、不读本帧事件的被调者（事件按段根的布局平铺）。编不出入口的被调者
    // 退出入口表，读事件的退出可调集合，之后整体重编，调用它们的入口改走展开全部被调者的旧发射器。
    let mut callable: BTreeSet<String> = entries.iter().cloned().collect();
    loop {
        let mut calls = BTreeMap::new();
        let mut lowered = Vec::new();
        let mut hosted_data = hosted::StaticData::default();
        let mut dropped = None;
        let mut fallbacks = Vec::new();
        for (index, target) in entries.iter().enumerate() {
            if sleeping.contains(target) {
                return Err(format!("区域入口不能让出：{target}"));
            }
            let root = roots.contains(target);
            let strings = hosted_data.strings.len();
            let sites = hosted_data.sites.len();
            let compiled = hosted::Lowering::compile_optimized(program, &module, &ids, target, index, root, false, Some(&callable), &mut hosted_data)
                .or_else(|reason| {
                    hosted_data.strings.truncate(strings);
                    hosted_data.sites.truncate(sites);
                    hosted::Lowering::compile(program, &ids, target, index, root, false, false, false, &mut hosted_data)
                        .inspect(|_| fallbacks.push(Fallback::new(target, false, reason)))
                });
            let entry = match compiled {
                Ok(entry) => entry,
                Err(error) if targets.contains(target) => return Err(format!("无法降低区域入口 {target}：{error}")),
                Err(_) => {
                    dropped = Some(target.clone());
                    break;
                }
            };
            if !root {
                calls.insert(target.clone(), index);
            }
            lowered.push(entry);
        }
        if let Some(target) = dropped {
            entries.retain(|entry| *entry != target);
            callable.remove(&target);
            continue;
        }
        let readers: Vec<String> = lowered.iter().filter(|entry| entry.inputs.is_some() && callable.contains(&entry.target))
            .map(|entry| entry.target.clone()).collect();
        if !readers.is_empty() {
            for reader in readers { callable.remove(&reader); }
            continue;
        }
        let mut image = lower_plan(program, roots, "region", false, false, None, None, BTreeSet::new(), true, &calls, Scope::Standalone)?;
        image.hosted = lowered;
        image.hosted_data = hosted_data;
        image.fallbacks = fallbacks;
        return Ok(image);
    }
}

/// 自动选出的区域路径：能整体降级的段根直接进区域；仍走旧路径的函数所调用的同步函数，
/// 能降级的成为调用入口，否则留在旧路径并继续看它的被调者。`legacy` 记旧路径函数及第一处拒绝。
pub struct HostedSelection {
    pub roots: Vec<String>,
    pub calls: Vec<String>,
    pub legacy: Vec<(String, String)>,
}

pub fn select_hosted(program: &Program, roots: &[String]) -> HostedSelection {
    let ids = runtime_ids(program);
    let module = optimized_module(program, false).expect("有效执行形应能构建优化形");
    let sleeping = sleepers(program);
    let mut selection = HostedSelection { roots: vec![], calls: vec![], legacy: vec![] };
    let mut seen = BTreeSet::new();
    let mut pending = Vec::new();
    let probe = |name: &str, root: bool, selection: &mut HostedSelection| {
        let reason = if sleeping.contains(name) {
            "可让出".to_owned()
        } else {
            match hosted::Lowering::compile_optimized(program, &module, &ids, name, 0, root, false, None, &mut hosted::StaticData::default()) {
                Ok(_) => return true,
                Err(error) => match hosted::Lowering::compile(program, &ids, name, 0, root, false, false, false, &mut hosted::StaticData::default()) {
                    Ok(_) => return true,
                    Err(_) => error,
                },
            }
        };
        selection.legacy.push((name.to_owned(), reason));
        false
    };
    for root in roots {
        if seen.insert(root.clone()) {
            if probe(root, true, &mut selection) { selection.roots.push(root.clone()); } else { pending.push(root.clone()); }
        }
    }
    while let Some(name) = pending.pop() {
        for step in &program.regions[&name].steps {
            let (Op::Call(_, target, _) | Op::Start(target, _) | Op::Schedule(target, ..)) = &step.op else { continue };
            if !seen.insert(target.clone()) { continue; }
            if matches!(step.op, Op::Call(..)) && probe(target, false, &mut selection) {
                selection.calls.push(target.clone());
            } else {
                if matches!(step.op, Op::Start(..) | Op::Schedule(..)) {
                    let reason = if sleeping.contains(target) { "可让出" } else { "排队动作" };
                    selection.legacy.push((target.clone(), reason.into()));
                }
                pending.push(target.clone());
            }
        }
    }
    selection
}

/// 按 `select_hosted` 自动选区域入口的封闭全原生镜像。
pub fn lower_all_native_auto(program: &Program, roots: &[String]) -> Result<(Image, HostedSelection), String> {
    let selection = select_hosted(program, roots);
    let targets = selection.roots.iter().chain(&selection.calls).cloned().collect::<Vec<_>>();
    Ok((lower_all_native_hosted(program, roots, &targets)?, selection))
}

/// 共享世界镜像，只从本体程序构建：每个能整体降级的非让出函数都编出区域入口的全速版和读表版，
/// 编号用本体的；能降级的同步函数另发 `_hosted` 桩，本体原生调用者直接调桩，由会话按发布结果
/// 进区域入口，或经冻结入口表回退；原函数体照常生成。会话装载时只挑选，不再生成代码。
pub fn lower_shared_hosted(program: &Program, roots: &[String], patchable: bool) -> Result<Image, String> {
    lower_hosted_versions(program, roots, patchable, &optimized_modules(program)?)
}

/// 固定程序无需为未来的替换保留读表、守卫或部分内联候选。沿用相同的宿主调用约定，
/// 包括逻辑调用帧和已有包装的计费语义，只生成封闭优化形及其原生桥。
pub(crate) fn lower_fixed_hosted(program: &Program, roots: &[String]) -> Result<Image, String> {
    lower_hosted_versions(program, roots, false, &[optimized_module(program, false)?])
}

fn lower_hosted_versions(
    program: &Program,
    roots: &[String],
    patchable: bool,
    modules: &[faux_mid::ir::Module],
) -> Result<Image, String> {
    let ids = runtime_ids(program);
    let replaceable = modules.len() > 1;
    let sleeping = sleepers(program);
    let mut hosted = Vec::new();
    let mut hosted_data = hosted::StaticData::default();
    let mut versions = BTreeMap::new();
    let mut unlowered = BTreeMap::new();
    let mut fallbacks = Vec::new();
    for name in program.regions.keys() {
        if sleeping.contains(name) {
            unlowered.insert(name.clone(), "可让出".to_owned());
            continue;
        }
        let mut pair = [None; 3];
        for (slot, module) in modules.iter().enumerate() {
            let tabled = slot != 0;
            let strings = hosted_data.strings.len();
            let sites = hosted_data.sites.len();
            let compiled = match hosted::Lowering::compile_optimized(program, module, &ids, name, hosted.len(), false, tabled, None, &mut hosted_data) {
                Ok(entry) => Ok(entry),
                Err(reason) => {
                    hosted_data.strings.truncate(strings);
                    hosted_data.sites.truncate(sites);
                    hosted::Lowering::compile(program, &ids, name, hosted.len(), false, tabled, true, false, &mut hosted_data)
                        .inspect(|_| fallbacks.push(Fallback::new(name, tabled, reason)))
                }
            };
            match compiled {
                Ok(entry) => {
                    pair[usize::from(tabled)] = Some(hosted.len());
                    hosted.push(entry);
                }
                Err(error) => {
                    hosted_data.strings.truncate(strings);
                    hosted_data.sites.truncate(sites);
                    unlowered.entry(name.clone()).or_insert(error);
                }
            }
        }
        // 展开了带位置参数的调用时，再编一份调用处带检查的：被改的只有这些被调者时，本函数仍走原生。
        if replaceable && program.regions[name].steps.iter().any(|step| matches!(&step.op, Op::Call(..))) {
            let (strings, sites) = (hosted_data.strings.len(), hosted_data.sites.len());
            match hosted::Lowering::compile(program, &ids, name, hosted.len(), false, true, true, true, &mut hosted_data) {
                Ok(entry) if !entry.guards.is_empty() => {
                    pair[2] = Some(hosted.len());
                    hosted.push(entry);
                }
                _ => {
                    hosted_data.strings.truncate(strings);
                    hosted_data.sites.truncate(sites);
                }
            }
        }
        if pair != [None; 3] {
            unlowered.remove(name);
            versions.insert(name.clone(), pair);
        }
    }
    let partial = if replaceable {
        partial::compile(program, &ids, &versions, &mut hosted, &mut hosted_data)?
    } else {
        BTreeMap::new()
    };
    let calls = versions.keys().filter(|name| !roots.contains(name))
        .enumerate().map(|(index, name)| (name.clone(), index)).collect();
    let mut image = lower_plan(program, roots, "region", false, patchable, None, None, BTreeSet::new(), false, &calls, Scope::Shared)?;
    image.hosted = hosted;
    image.hosted_data = hosted_data;
    image.fallbacks = fallbacks;
    image.shared = Some(SharedRegions { base: ids, versions, partial, unlowered, enabled: BTreeMap::new(), patched: BTreeSet::new() });
    Ok(image)
}

/// 不带区域入口的共享世界镜像；仍记下本体编号，会话照样按本体段在前编号。
pub fn lower_shared(program: &Program, roots: &[String], patchable: bool) -> Result<Image, String> {
    let mut image = lower_plan(program, roots, "region", false, patchable, None, None, BTreeSet::new(), false, &BTreeMap::new(), Scope::Shared)?;
    image.shared = Some(SharedRegions {
        base: runtime_ids(program), versions: BTreeMap::new(), partial: BTreeMap::new(), unlowered: BTreeMap::new(), enabled: BTreeMap::new(), patched: BTreeSet::new(),
    });
    Ok(image)
}

pub fn lower_patchable(program: &Program, roots: &[String]) -> Result<Image, String> {
    lower_with_prefix(program, roots, "region", true, None)
}

pub fn lower_table(program: &Program, roots: &[String], sealed: &Image) -> Result<Image, String> {
    let mut image = lower_plan(
        program,
        roots,
        "region",
        false,
        true,
        Some((program.regions.len(), sealed.sites.len())),
        None,
        interpreted_tasks(program).into_iter().filter(|name| !sealed.symbols.contains_key(name)).collect(),
        false,
        &BTreeMap::new(),
        if sealed.shared.is_some() { Scope::Shared } else { Scope::Standalone },
    )?;
    image.ll.push_str(&region::field_image());
    image.region_fields = true;
    Ok(image)
}

pub fn lower_alternate(program: &Program, roots: &[String]) -> Result<Image, String> {
    lower_with_prefix(program, roots, "alternate_region", false, None)
}

pub fn lower_static(program: &Program, roots: &[String], alternate: bool) -> Result<Image, String> {
    lower_static_with_ids(program, roots, alternate, &runtime_ids(program))
}

pub fn lower_static_with_ids(
    program: &Program, roots: &[String], alternate: bool, ids: &faux_runtime::RuntimeIds,
) -> Result<Image, String> {
    let prefix = if alternate {
        "alternate_region"
    } else {
        "region"
    };
    lower_with_prefix(program, roots, prefix, false, Some(ids))
}

fn lower_with_prefix(
    program: &Program,
    roots: &[String],
    prefix: &str,
    patchable: bool,
    ids: Option<&faux_runtime::RuntimeIds>,
) -> Result<Image, String> {
    lower_image(program, roots, prefix, ids.is_some(), patchable, None, ids)
}

fn lower_image(
    program: &Program,
    roots: &[String],
    prefix: &str,
    direct: bool,
    patchable: bool,
    table: Option<(usize, usize)>,
    ids: Option<&faux_runtime::RuntimeIds>,
) -> Result<Image, String> {
    lower_plan(program, roots, prefix, direct, patchable, table, ids, interpreted_tasks(program), false, &BTreeMap::new(), Scope::Standalone)
}

/// `hosted_calls` 里的函数只发一个桥接桩：旧路径调用者照原 ABI 调它，桩经宿主桥进入同名区域入口。
#[derive(PartialEq)]
enum Scope { Standalone, Shared, Delta }

/// 仅发射已失效的区域，所有跨区域引用由冻结的调用表链接。
pub(crate) fn lower_delta(program: &Program, roots: &[String], start: usize) -> Result<Image, String> {
    lower_plan(program, roots, "region", false, true, Some((start, 0)), None,
        BTreeSet::new(), false, &BTreeMap::new(), Scope::Delta)
}

fn lower_plan(program: &Program, roots: &[String], prefix: &str, direct: bool, patchable: bool,
    table: Option<(usize, usize)>, ids: Option<&faux_runtime::RuntimeIds>, interpreted: BTreeSet<String>,
    sealed: bool, hosted_calls: &BTreeMap<String, usize>, scope: Scope,
) -> Result<Image, String> {
    program.check()?;
    let sleepers = sleepers(program);
    let heap_calls = if scope == Scope::Standalone { BTreeSet::new() } else { faux_exec::live::recursive(program) };
    let symbols: BTreeMap<_, _> = program
        .regions
        .keys()
        .enumerate()
        .map(|(index, key)| (key.clone(), index + table.map_or(0, |(base, _)| base)))
        .collect();
    let mut module = Module::default();
    let resource_ids = if sealed { Some(runtime_ids(program)) } else { None };
    let resource_slots = ids.or(resource_ids.as_ref()).map(|ids| &ids.resources);
    let has_layers = patchable
        || program
            .regions
            .values()
            .any(|region| region.header.lower.is_some());
    // 共享世界能恢复由先前程序排队的计量动作。即使当前程序没有包装层，
    // 也要接受随动作传入的燃料归属。
    let has_owner = scope == Scope::Shared || patchable
        || program
            .regions
            .values()
            .any(|region| region.header.owner.is_some());
    if direct {
        module.declare("n6_world", bridge_abi());
        module.declare("n6_hot", hot_abi());
    }
    let mut faults = vec![];
    let mut sealed_pairs = false;
    let mut scalar_entries = BTreeMap::new();
    let mut emitted = BTreeSet::new();
    let mut pending = roots.to_vec();
    // 已发布的普通函数可作为显式入口，也可由后续版本第一次引用。
    if scope == Scope::Shared { pending.extend(program.regions.keys().cloned()); }
    pending.sort_unstable();
    while let Some(name) = pending.pop() {
        if interpreted.contains(&name) {
            pending.extend(program.regions[&name].steps.iter().filter_map(|step| {
                if let Op::Call(_, target, _) = &step.op {
                    Some(target.clone())
                } else {
                    None
                }
            }));
            continue;
        }
        if !emitted.insert(name.clone()) {
            continue;
        }
        if let Some(&entry) = hosted_calls.get(&name) {
            // 原生调用者直接调这个桩，桩经宿主桥进区域入口；原函数体照常生成，供外壳回退。
            // 桩不计费、不改两本账；调用费已由调用者在原 Call 位点扣过。
            let mut fun = Fun::new(&format!("{prefix}{}_hosted", symbols[&name]), abi());
            let packet = fun.words(2);
            for (index, arg) in [1, 5].into_iter().enumerate() {
                let cell = fun.offset(&packet, &word(index));
                let pointer = fun.arg(arg);
                let address = fun.cast("ptrtoint", &pointer, WORD);
                fun.store(&cell, &address);
            }
            let args = [fun.arg(0), word(symbols[&name]), int(64, HOSTED_CALL), word(entry), fun.arg(7), fun.arg(4), packet];
            let args = args.iter().collect::<Vec<_>>();
            let bridge = fun.arg(3);
            let status = if direct { fun.call("n6_world", &bridge_abi(), &args) } else { fun.indirect(&bridge, &bridge_abi(), &args) };
            fun.ret(&status);
            module.add(fun);
        }
        let region = program
            .regions
            .get(&name)
            .ok_or_else(|| format!("入口不存在：{name}"))?;
        let sites = region
            .steps
            .iter()
            .enumerate()
            .map(|(pc, step)| (step.site.clone(), pc))
            .collect::<BTreeMap<_, _>>();
        let mut reachable = BTreeSet::new();
        let mut work = vec![0];
        while let Some(pc) = work.pop() {
            if reachable.insert(pc) {
                work.extend(successors(&region.steps[pc].op, pc, &sites));
            }
        }
        let mut predecessors = vec![vec![]; region.steps.len()];
        for &pc in &reachable {
            for next in successors(&region.steps[pc].op, pc, &sites) {
                predecessors[next].push(pc);
            }
        }
        let recursive = heap_calls.contains(&name);
        let framed = recursive || sleepers.contains(&name);
        let stack = if sealed && !has_layers && !framed {
            // 从不露出位置的局部直接存值：从它们读出来的不是位置，不能当作栈布局的来源。
            let (mut kept, fields) = private_slots(region);
            kept.extend(fields);
            stack::Plan::build(program, region, &predecessors, &kept)
        } else {
            stack::Plan::default()
        };
        let mut fun = Fun::new(&format!("{prefix}{}", symbols[&name]), abi());
        let stack_data = stack.roots.iter().chain(&stack.values)
            .map(|(&id, &size)| (id, fun.words(size.max(1))))
            .collect::<BTreeMap<_, _>>();
        let slots = region
            .header
            .slots
            .keys()
            .chain(region.header.signature.params.iter().map(|(key, _)| key))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|key| (key.clone(), fun.slot(WORD)))
            .collect();
        let scratch = fun.words(
            program
                .regions
                .values()
                .map(|callee| callee.header.signature.params.len())
                .chain(region.steps.iter().filter_map(|step| match &step.op {
                    Op::PackRecord(_, fields) => Some(fields.len()),
                    Op::Adjust { conditional, .. } => Some(conditional.len()),
                    Op::AdvanceQuery(_, fields, _) => Some(fields.len()),
                    Op::ExternCall(_, _, args, _) => Some(args.len()),
                    _ => None,
                }))
                .max()
                .unwrap_or(0)
                .max(1),
        );
        let own_activation = fun.words(1);
        let activation = if has_layers {
            let parent = fun.arg(6);
            let independent = fun.cmp("eq", &parent, &ir::null());
            fun.select(&independent, &own_activation, &parent)
        } else {
            own_activation
        };
        let metered = if region.header.owner.is_some() {
            Some(word(1))
        } else if has_owner {
            Some(fun.arg(7))
        } else {
            None
        };
        let mut pairs = BTreeMap::new();
        let mut distances = BTreeMap::new();
        if (table.is_some() || sealed) && !framed {
            let uses = slot_uses(region);
            let (private, private_fields) = private_slots(region);
            let mut next = 0;
            for &pc in &reachable {
                if pc >= next && let Some(pair) = record_pair(program, region, pc, &predecessors, &uses)
                    && pair.0.iter().all(|root| !private.contains(*root) && !private_fields.contains(*root) && !stack.places.contains(root))
                    && pair.1.iter().all(|output| !stack.values.contains_key(output)) {
                    // 融合入口属于预编译镜像。增量调用者保留成对读取，再经冻结调用槽
                    // 进入本版选定的实现，复用旧批次时也可在 AOT 与 JIT 之间重新绑定。
                    if scope != Scope::Delta && table.is_some()
                        && predecessors.get(pc + 4).is_some_and(|pred| pred == &[pc + 3])
                        && pair.1.iter().all(|output| uses[*output] == 2)
                        && let Some(dst) = distance_call(program, region, pc + 4, pair.1)
                        && pc + 5 < region.steps.len()
                    {
                        distances.insert(pc, dst);
                    }
                    pairs.insert(pc, pair);
                    sealed_pairs |= sealed;
                    next = pc + 4;
                }
            }
        }
        let skipped: BTreeSet<_> = pairs.keys().flat_map(|&pc| pc + 1..pc + 4).collect();
        reachable.retain(|pc| !skipped.contains(pc));
        let blocks = reachable.iter()
            .map(|&pc| (pc, fun.block()))
            .collect::<BTreeMap<_, _>>();
        let mut body = Body {
            fun,
            program,
            region,
            slots,
            scratch,
            activation,
            region_index: symbols[&name],
            needs_host: false,
            direct,
            metered,
        };
        let pair_storage = (!pairs.is_empty()).then(|| (body.fun.words(3), body.fun.words(2)));
        for (index, (id, _)) in region.header.signature.params.iter().enumerate() {
            let input = body.fun.arg(5);
            let cell = body.fun.offset(&input, &word(index));
            let val = body.fun.read(&cell);
            body.put(id, &val);
        }
        if framed {
            let params = region.header.signature.params.len();
            let input = body.fun.arg(5);
            let point = body.fun.offset(&input, &word(params));
            let point = body.fun.read(&point);
            let slots = saved_slots(region);
            for (index, id) in slots.keys().enumerate() {
                let cell = body.fun.offset(&input, &word(params + 1 + index));
                let value = body.fun.read(&cell);
                body.put(id, &value);
            }
            let restored = body.fun.block();
            let fresh = body.fun.cmp("eq", &point, &word(0));
            body.fun.branch(&fresh, blocks[&0], restored);
            body.fun.enter(restored);
            body.bridge_status(RESUME, &word(0), &word(0), None, &body.activation.clone());
            for (pc, step) in region.steps.iter().enumerate() {
                if match &step.op {
                    Op::Yield => true,
                    Op::Call(..) | Op::Next(..) if recursive => true,
                    Op::Call(_, target, _) => sleepers.contains(target),
                    Op::Next(..) => sleepers.contains(region.header.lower.as_ref().unwrap()),
                    _ => false,
                } {
                    let next = body.fun.block();
                    let hit = body.fun.cmp("eq", &point, &word(pc + 1));
                    body.fun.branch(&hit, blocks[&(pc + 1)], next);
                    body.fun.enter(next);
                }
            }
            body.fun.ret(&int(32, 9));
        } else {
            body.fun.jump(blocks[&0]);
        }
        let (private, private_fields) = if framed {
            Default::default()
        } else {
            private_slots(region)
        };
        let folded = if framed {
            BTreeSet::new()
        } else {
            immediate_words(program, region, &predecessors)
        };
        let observed = (scope == Scope::Delta && !framed)
            .then(|| faux_exec::live::observed_slots(region));
        let mut reads = BTreeMap::new();
        let mut field_reads = BTreeMap::<(String, String), Val>::new();
        for pc in reachable {
            let step = &region.steps[pc];
            // 仅沿唯一顺序前驱复用成功读取的字；不保存地址。写入、调用、让出、
            // 回边、多入口和未证明纯的操作一律结束证明。重定义源槽也结束证明。
            if pc == 0 || predecessors[pc] != [pc - 1] {
                reads.clear();
                field_reads.clear();
            }
            match &step.op {
                Op::Read(dst, _)
                | Op::Int(dst, _)
                | Op::Const(dst, _)
                | Op::Copy(dst, _)
                | Op::Convert(dst, _)
                | Op::Add(dst, ..)
                | Op::Add64(dst, ..)
                | Op::Numeric(dst, ..)
                | Op::Arithmetic32(dst, ..)
                | Op::Less(dst, ..) => {
                    reads.remove(dst);
                    field_reads.retain(|(base, _), _| base != dst);
                }
                Op::Field(dst, ..) if folded.contains(&pc) => {
                    reads.remove(dst);
                    field_reads.retain(|(base, _), _| base != dst);
                }
                Op::Mark => (),
                _ => {
                    reads.clear();
                    field_reads.clear();
                }
            }
            body.fun.enter(blocks[&pc]);
            let fault = |body: &mut Body<'_>, faults: &mut Vec<Site>, ordinal| {
                let cell = body.fun.output(2, WORD);
                body.fun.fault_site(vec![(
                    cell,
                    word(faults.len() + table.map_or(0, |(_, base)| base)),
                )]);
                faults.push(Site {
                    node: step.site.node.clone(),
                    ordinal: step.site.ordinal + ordinal,
                });
            };
            fault(&mut body, &mut faults, 0);
            let next = successors(&step.op, pc, &sites);
            if body.stack_step(&stack, &stack_data, pc, &step.op) {
                body.fun.jump(blocks[&next[0]]);
                continue;
            }
            if let Some((roots, outputs)) = pairs.get(&pc) {
                let base = faults.len() - 1 + table.map_or(0, |(_, base)| base);
                faults.extend(region.steps[pc + 1..pc + 4].iter().map(|step| step.site.clone()));
                let (packet, pair) = pair_storage.as_ref().unwrap();
                let cell = body.fun.offset(&packet, &word(0));
                body.fun.store(&cell, &word(pc));
                let cell = body.fun.offset(&packet, &word(1));
                let meter = body.fun.arg(1);
                let meter = body.fun.cast("ptrtoint", &meter, WORD);
                body.fun.store(&cell, &meter);
                let cell = body.fun.offset(&packet, &word(2));
                let distance = distances.get(&pc);
                body.fun.store(&cell, &word(usize::from(distance.is_some())));
                let first = body.fun.offset(&pair, &word(0));
                let left = body.get(roots[0]);
                let right = body.get(roots[1]);
                let status = body.bridge_status(TABLE_READ_PAIR, &left, &right, Some(&first), &packet);
                if let Some(dst) = distance {
                    let done = body.fun.cmp("eq", &status, &int(32, TABLE_DISTANCE_DONE.into()));
                    let fused = body.fun.block();
                    let ordinary = body.fun.block();
                    body.fun.branch(&done, fused, ordinary);
                    body.fun.enter(fused);
                    let value = body.fun.read(&first);
                    body.put(dst, &value);
                    body.fun.jump(blocks[&(pc + 5)]);
                    body.fun.enter(ordinary);
                    let failed = body.fun.cmp("eq", &status, &int(32, 11));
                    number::guard(&mut body.fun, &failed, 11);
                }
                let ok = body.fun.cmp("eq", &status, &int(32, 0));
                let loaded = body.fun.block();
                let failed = body.fun.block();
                body.fun.branch(&ok, loaded, failed);
                body.fun.enter(failed);
                let index = body.fun.cast("zext", &status, WORD);
                let site = body.fun.bin("add", &index, &word(base));
                let site = body.fun.bin("sub", &site, &word(1));
                let destination = body.fun.output(2, WORD);
                body.fun.store(&destination, &site);
                body.fun.ret(&int(32, 5));
                body.fun.enter(loaded);
                for (index, dst) in outputs.iter().enumerate() {
                    let cell = body.fun.offset(&pair, &word(index));
                    let value = body.fun.read(&cell);
                    body.put(dst, &value);
                }
                body.fun.jump(blocks[&(pc + 4)]);
                continue;
            }
            if folded.contains(&pc) {
                let Op::Field(dst, src, field) = &step.op else {
                    unreachable!()
                };
                let input = body.get(src);
                let out = body.slots[dst].clone();
                let kind = if private_fields.contains(dst) { 1 } else { 2 };
                if direct && kind == 2 {
                    let key = (src.clone(), field.clone());
                    if let Some(word) = field_reads.get(&key) {
                        body.put(dst, word);
                    } else {
                        body.hot(
                            HOT_FIELD,
                            &input,
                            &word(ids.as_ref().unwrap().fields.resolve(field).unwrap() as usize),
                            Some(&out),
                        );
                        if dst != src {
                            field_reads.insert(key, body.get(dst));
                        }
                    }
                } else {
                    body.bridge(pc as i128, &input, &word(kind), Some(&out));
                }
                body.fun.jump(blocks[&next[0]]);
                continue;
            }
            if pc > 0 && folded.contains(&(pc - 1)) {
                let Op::Read(dst, src) = &step.op else {
                    unreachable!()
                };
                let value = body.get(src);
                body.put(dst, &value);
                body.fun.jump(blocks[&next[0]]);
                continue;
            }
            if table.is_none()
                && let Some((base, offset)) =
                    adjacent_projection(program, region, &predecessors, pc)
            {
                let handle = body.get(base);
                let (op, offset) = match offset {
                    Offset::Field(index) => (WORDS, word(index)),
                    Offset::Index(index) => (ARRAY_WORDS, body.get(index)),
                };
                let out = body.fun.offset(&body.scratch, &word(0));
                body.bridge(op, &handle, &word(0), Some(&out));
                let address = body.fun.read(&out);
                let pointer = body.fun.cast("inttoptr", &address, PTR);
                let cell = body.fun.offset(&pointer, &offset);
                match &step.op {
                    Op::Read(dst, _) => {
                        let value = body.fun.read(&cell);
                        body.put(dst, &value);
                    }
                    Op::Write(_, src) => {
                        let value = body.get(src);
                        body.fun.store(&cell, &value);
                    }
                    _ => unreachable!(),
                }
                body.fun.jump(blocks[&next[0]]);
                continue;
            }
            use Op::*;
            match &step.op {
                Local(dst, src) | ReadOnlyLocal(dst, src) if private.contains(dst) => {
                    let value = body.get(src);
                    body.put(dst, &value);
                }
                Field(dst, src, _) if private_fields.contains(dst) => {
                    let value = body.get(src);
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &value, &word(1), Some(&out));
                }
                Read(dst, src) if private.contains(src) || private_fields.contains(src) => {
                    let value = body.get(src);
                    body.put(dst, &value);
                }
                Write(dst, src) if private.contains(dst) => {
                    let value = body.get(src);
                    body.put(dst, &value);
                }
                Read(dst, src)
                    if direct
                        && scalar(&program.config.layouts[layout_id(slot_type(region, dst))]) =>
                {
                    if let Some(value) = reads.get(src).cloned() {
                        body.put(dst, &value);
                    } else {
                        let place = body.get(src);
                        let out = body.slots[dst].clone();
                        body.hot(HOT_LOAD, &place, &word(0), Some(&out));
                        if src != dst {
                            reads.insert(src.clone(), body.get(dst));
                        }
                    }
                }
                Write(dst, src)
                    if direct
                        && scalar(&program.config.layouts[layout_id(slot_type(region, src))]) =>
                {
                    let place = body.get(dst);
                    let value = body.get(src);
                    body.hot(HOT_STORE, &place, &value, None);
                }
                EntityComponent(dst, src, component, _) if direct => {
                    let born = body.get(src);
                    let out = body.slots[dst].clone();
                    body.hot(
                        HOT_COMPONENT,
                        &born,
                        &word(ids.as_ref().unwrap().components.resolve(component).unwrap() as usize),
                        Some(&out),
                    );
                }
                Yield => {
                    body.suspend(pc);
                    continue;
                }
                Return(src) => {
                    let val = body.get(src);
                    body.fun.store(&body.fun.output(4, WORD), &val);
                    if has_layers {
                        let own = body.fun.cmp("eq", &body.fun.arg(6), &ir::null());
                        let leave = body.fun.block();
                        let done = body.fun.block();
                        body.fun.branch(&own, leave, done);
                        body.fun.enter(leave);
                        body.bridge(LEAVE, &word(0), &word(0), None);
                        body.fun.jump(done);
                        body.fun.enter(done);
                    } else if region
                        .steps
                        .iter()
                        .any(|step| matches!(&step.op, Local(dst,_) | ReadOnlyLocal(dst,_) if !private.contains(dst) && !stack.roots.contains_key(dst.as_str())))
                    {
                        body.bridge(LEAVE, &word(0), &word(0), None);
                    }
                    body.fun.ret(&int(32, 0));
                    continue;
                }
                Branch(test, _, _) => {
                    let test = body.get(test);
                    let yes = body.fun.cmp("ne", &test, &word(0));
                    body.fun.branch(&yes, blocks[&next[0]], blocks[&next[1]]);
                    continue;
                }
                Todo => {
                    body.fun.fail(9);
                    continue;
                }
                Back(_) => {
                    body.charge(false);
                }
                Charge(_) => body.charge(true),
                ChargeNext | GuardInout(..) => {
                    if let GuardInout(slots, _) = &step.op {
                        body.check_overlap(slots.iter().map(String::as_str));
                    }
                    if !matches!(step.op, GuardInout(_, false)) {
                        fault(&mut body, &mut faults, 1);
                        body.charge(true);
                    }
                }
                Jump(_) | Mark => {}
                Int(dst, _) | Const(dst, _) | Copy(dst, _)
                    if observed.as_ref().is_some_and(|live| !live.contains(dst)) => {}
                Int(dst, _) if table.is_some() && scope != Scope::Delta => {
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &word(0), &word(0), Some(&out));
                }
                Int(dst, value) => body.put(dst, &int(64, i128::from(*value))),
                Const(dst, value) if scope == Scope::Delta && scalar(body.layout(dst))
                    && !matches!(body.layout(dst), Layout::RegistryId(_)) => {
                    let bits = run::encode_word(body.layout(dst), value);
                    body.put(dst, &int(64, i128::from(bits)));
                }
                // 注册表编号和聚合仍由会话桥按布局解析。
                Const(dst, _) => {
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &word(0), &word(0), Some(&out));
                }
                Copy(dst, src) => {
                    let value = body.get(src);
                    body.put(dst, &value);
                }
                Add(dst, left, right) | Add64(dst, left, right) => {
                    body.math(dst, NumericOp::Add, left, right)?
                }
                Arithmetic32(dst, op, left, right) => body.math(
                    dst,
                    match op {
                        IntArithmetic::Sub => NumericOp::Sub,
                        IntArithmetic::Mul => NumericOp::Mul,
                        IntArithmetic::Div => NumericOp::Div,
                        IntArithmetic::Rem => NumericOp::Rem,
                    },
                    left,
                    right,
                )?,
                Numeric(dst, op, left, right) => body.math(dst, *op, left, right)?,
                Less(dst, left, right) => body.math(dst, NumericOp::Lt, left, right)?,
                Equal(dst, left, right, negate) if scalar(body.layout(left)) => {
                    let left = body.get(left);
                    let right = body.get(right);
                    let result = body
                        .fun
                        .cmp(if *negate { "ne" } else { "eq" }, &left, &right);
                    body.put_small(dst, result);
                }
                Equal(dst, left, right, _) | ProbeIndex(dst, left, right) => {
                    let left = body.get(left);
                    let right = body.get(right);
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &left, &right, Some(&out));
                }
                Builtin(dst, kind, args, charge)
                    if matches!(
                        kind,
                        crate::program::Builtin::Min
                            | crate::program::Builtin::Max
                            | crate::program::Builtin::Clamp
                            | crate::program::Builtin::Floor
                            | crate::program::Builtin::SinTurns
                            | crate::program::Builtin::CosTurns
                            | crate::program::Builtin::BitAnd
                            | crate::program::Builtin::BitOr
                            | crate::program::Builtin::BitXor
                            | crate::program::Builtin::FixBits
                            | crate::program::Builtin::FixFromBits
                    ) =>
                {
                    if *charge {
                        fault(&mut body, &mut faults, 1);
                        body.charge(false);
                        fault(&mut body, &mut faults, 2);
                    }
                    use crate::program::Builtin::*;
                    let first = body.get(&args[0]);
                    let result = match kind {
                        Floor => body.fun.bin("and", &first, &int(64, -(1i128 << 32))),
                        SinTurns | CosTurns => sine(&mut body.fun, first, *kind == CosTurns),
                        FixBits | FixFromBits => first,
                        // 槽里是规范字，按位运算的结果仍是规范字。
                        BitAnd | BitOr | BitXor => {
                            let second = body.get(&args[1]);
                            let op = match kind { BitAnd => "and", BitOr => "or", _ => "xor" };
                            body.fun.bin(op, &first, &second)
                        }
                        Min | Max | Clamp => {
                            let num = body.num(&args[0])?;
                            let second = body.get(&args[1]);
                            let gt = body.greater(num, &first, &second);
                            let result = if *kind == Min {
                                body.fun.select(&gt, &second, &first)
                            } else {
                                body.fun.select(&gt, &first, &second)
                            };
                            if *kind == Clamp {
                                let high = body.get(&args[2]);
                                let gt = body.greater(num, &result, &high);
                                body.fun.select(&gt, &high, &result)
                            } else {
                                result
                            }
                        }
                        _ => unreachable!(),
                    };
                    body.put_small(dst, result);
                }
                Builtin(dst, kind, args, charge)
                    if matches!(
                        kind,
                        crate::program::Builtin::ArrayPush
                            | crate::program::Builtin::ArrayPop
                            | crate::program::Builtin::ArrayClear
                            | crate::program::Builtin::ArrayLength
                            | crate::program::Builtin::ArrayFirst
                            | crate::program::Builtin::ArrayContains
                            | crate::program::Builtin::MapRemove
                            | crate::program::Builtin::MapLength
                            | crate::program::Builtin::MapKeys
                            | crate::program::Builtin::Abs
                            | crate::program::Builtin::EntryName
                            | crate::program::Builtin::TextCodes
                            | crate::program::Builtin::TextFromCodes
                            | crate::program::Builtin::SaveSlot
                            | crate::program::Builtin::IssueTicket
                            | crate::program::Builtin::WriteSave
                            | crate::program::Builtin::Print
                            | crate::program::Builtin::TextLength
                            | crate::program::Builtin::TextTake
                            | crate::program::Builtin::TextDrop
                            | crate::program::Builtin::TextContains
                            | crate::program::Builtin::TextConcat
                            | crate::program::Builtin::Format
                            | crate::program::Builtin::ColorRgb
                            | crate::program::Builtin::ColorMix
                            | crate::program::Builtin::FillCell
                            | crate::program::Builtin::PanelText
                    ) =>
                {
                    if *charge {
                        fault(&mut body, &mut faults, 1);
                        body.charge(false);
                        fault(&mut body, &mut faults, 2);
                    }
                    let left = body.get(&args[0]);
                    let right = args.get(1).map_or_else(|| word(0), |arg| body.get(arg));
                    let out = body.slots[dst].clone();
                    if *kind == crate::program::Builtin::Format {
                        body.bridge_args(pc as i128, &left, &right, Some(&out), &body.fun.arg(1));
                    } else if let Some(third) = args.get(2) {
                        let third = body.get(third);
                        let scratch = body.scratch.clone();
                        let cell = body.fun.offset(&scratch, &word(0));
                        body.fun.store(&cell, &third);
                        body.bridge_args(pc as i128, &left, &right, Some(&out), &scratch);
                    } else {
                        body.bridge(pc as i128, &left, &right, Some(&out));
                    }
                }
                ExternCall(dst, _, args, charge) => {
                    if *charge {
                        fault(&mut body, &mut faults, 1);
                        body.charge(false);
                        fault(&mut body, &mut faults, 2);
                    }
                    let temporary = body.scratch.clone();
                    for (index, src) in args.iter().enumerate() {
                        let value = body.get(src);
                        let cell = body.fun.offset(&temporary, &word(index));
                        body.fun.store(&cell, &value);
                    }
                    let out = body.slots[dst].clone();
                    body.bridge_args(
                        pc as i128,
                        &word(args.len()),
                        &word(0),
                        Some(&out),
                        &temporary,
                    );
                }
                Convert(dst, src) => {
                    let from = body.num(src)?;
                    let to = body.num(dst)?;
                    let val = body.get(src);
                    let val = operand(&mut body.fun, val, from);
                    let result = number::convert(&mut body.fun, &mut module, from, to, &val);
                    body.put_number(dst, result, to);
                }
                Call(dst, _, args) | Next(dst, args) => {
                    let target = match &step.op {
                        Call(_, target, _) => target,
                        Next(..) => region.header.lower.as_ref().unwrap(),
                        _ => unreachable!(),
                    };
                    let values = program.regions[target]
                        .header
                        .signature
                        .params
                        .iter()
                        .map(|(param, _)| {
                            if let Some(source) = args.get(param) {
                                body.get(source)
                            } else {
                                let index = region
                                    .header
                                    .signature
                                    .params
                                    .iter()
                                    .position(|(name, _)| name == param)
                                    .unwrap();
                                let cell = body.fun.offset(&body.fun.arg(5), &word(index));
                                body.fun.read(&cell)
                            }
                        })
                        .collect::<Vec<_>>();
                    let callee = &program.regions[target];
                    let exclusive = callee
                        .header
                        .signature
                        .params
                        .iter()
                        .zip(&values)
                        .filter(|((_, ty), _)| matches!(ty, Ty::Inout(_)))
                        .map(|(_, val)| val)
                        .collect::<Vec<_>>();
                    for (index, left) in exclusive.iter().enumerate() {
                        for other in &exclusive[..index] {
                            body.bridge(OVERLAP, left, other, None);
                        }
                    }
                    fault(&mut body, &mut faults, 1);
                    body.charge(false);
                    let async_call = sleepers.contains(target);
                    let window = if async_call {
                        let slots = saved_slots(callee);
                        let storage = body.fun.words(values.len() + 1 + slots.len());
                        let point = body.fun.offset(&storage, &word(values.len()));
                        body.fun.store(&point, &word(0));
                        for (index, key) in slots.keys().enumerate() {
                            let cell = body.fun.offset(&storage, &word(values.len() + 1 + index));
                            let value = callee
                                .header
                                .signature
                                .params
                                .iter()
                                .position(|(name, _)| name == key)
                                .map(|i| values[i].clone())
                                .unwrap_or_else(|| int(64, -1));
                            body.fun.store(&cell, &value);
                        }
                        storage
                    } else {
                        body.scratch.clone()
                    };
                    for (index, val) in values.iter().enumerate() {
                        let cell = body.fun.offset(&window, &word(index));
                        body.fun.store(&cell, val);
                    }
                    let result = body.slots[dst].address().clone();
                    let activation = if matches!(step.op, Next(..)) {
                        body.activation.clone()
                    } else {
                        ir::null()
                    };
                    let metered = body.metered.clone().unwrap_or_else(|| word(0));
                    let args = [
                        &body.fun.arg(0),
                        &body.fun.arg(1),
                        &body.fun.arg(2),
                        &body.fun.arg(3),
                        &result,
                        &window,
                        &activation,
                        &metered,
                    ];
                    // 可挂起调用要分别保有每层的逻辑续体，避免依赖机器栈。
                    // 同步调用环的激活由驱动循环持有。环外直接进入环也必须新建调用上下文，
                    // 否则保存的窗口会归到错误的调用者。普通无环调用仍用直接调用或读表。
                    // 包装层还决定后续调用的燃料归属和 next 的直接下层，不能借用外层的上下文。
                    let own_context = scope == Scope::Shared && (async_call || heap_calls.contains(target)
                        || callee.header.owner.is_some() || callee.header.lower.is_some());
                    let status = if recursive || table.is_some() || own_context {
                        let packet = body.fun.words(4);
                        for (index, pointer) in [args[1], args[2], &window, &activation]
                            .into_iter()
                            .enumerate()
                        {
                            let cell = body.fun.offset(&packet, &word(index));
                            let address = body.fun.cast("ptrtoint", pointer, WORD);
                            body.fun.store(&cell, &address);
                        }
                        let out = body.slots[dst].clone();
                        let op = if recursive { FRAME_CALL } else { TABLE_CALL };
                        body.bridge_status(op, &word(pc), &metered, Some(&out), &packet)
                    } else {
                        let stub = if hosted_calls.contains_key(target) { "_hosted" } else { "" };
                        body.fun
                            .call(&format!("{prefix}{}{stub}", symbols[target]), &abi(), &args)
                    };
                    if async_call || recursive {
                        let asleep = body.fun.cmp("eq", &status, &int(32, 10));
                        let save = body.fun.block();
                        let done = body.fun.block();
                        body.fun.branch(&asleep, save, done);
                        body.fun.enter(save);
                        body.suspend(pc);
                        body.fun.enter(done);
                    }
                    body.propagate(status, None);
                    if scope != Scope::Delta { pending.push(target.clone()); }
                }
                Resource(dst, name) if resource_slots.is_some() => body.put(
                    dst,
                    &word(resource_slots.unwrap().resolve(name).unwrap() as usize),
                ),
                Resource(dst, _)
                | Component(dst, ..)
                | Spawn(dst)
                | Snapshot(dst)
                | OpenFrozen(dst, ..)
                | OpenInputs(dst, _)
                | Events(dst, _)
                | OpenEntities(dst, _)
                | Open(dst, _)
                | OpenQuery(dst, _, _) => {
                    if matches!(step.op, Spawn(_)) {
                        body.charge(false);
                        fault(&mut body, &mut faults, 1);
                    }
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &word(0), &word(0), Some(&out));
                }
                Local(dst, src)
                | ReadOnlyLocal(dst, src)
                | Field(dst, src, _)
                | Case(dst, src, _)
                | Read(dst, src)
                | TryRead(dst, src)
                | TakeLocal(dst, src)
                | IsCase(dst, src, _)
                | PackSum(dst, _, src)
                | EntityComponent(dst, src, ..)
                | ProbeComponent(dst, src, ..)
                | RegistryLookup(dst, src, ..)
                | AdvanceEntity(dst, src)
                | OpenArray(dst, src, _) => {
                    let val = body.get(src);
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &val, &word(0), Some(&out));
                }
                Put(place, key, src) | Insert(place, key, src) => {
                    let target = body.get(place);
                    let key = body.get(key);
                    let value = body.get(src);
                    let scratch = body.scratch.clone();
                    let cell = body.fun.offset(&scratch, &word(0));
                    body.fun.store(&cell, &value);
                    body.bridge_args(pc as i128, &target, &key, None, &scratch);
                }
                Remove(place, key) | Erase(place, key) => {
                    let target = body.get(place);
                    let key = body.get(key);
                    body.bridge(pc as i128, &target, &key, None);
                }
                Sort(place) | Clear(place) => {
                    let target = body.get(place);
                    body.bridge(pc as i128, &target, &word(0), None);
                }
                Index(dst, src, index) | Key(dst, src, index) | KeyPlace(dst, src, index) => {
                    let place = body.get(src);
                    let index = body.get(index);
                    let out = body.slots[dst].clone();
                    body.bridge(pc as i128, &place, &index, Some(&out));
                }
                Adjust { dst, src, conditional, .. } => {
                    let value = body.get(src);
                    let out = body.slots[dst].clone();
                    let temporary = body.scratch.clone();
                    for (index, (flag, _)) in conditional.iter().enumerate() {
                        let enabled = body.get(flag);
                        let cell = body.fun.offset(&temporary, &word(index));
                        body.fun.store(&cell, &enabled);
                    }
                    body.bridge_args(pc as i128, &value, &word(conditional.len()), Some(&out), &temporary);
                }
                PackRecord(dst, fields) => {
                    let temporary = body.scratch.clone();
                    for (index, src) in fields.values().enumerate() {
                        let value = body.get(src);
                        let cell = body.fun.offset(&temporary, &word(index));
                        body.fun.store(&cell, &value);
                    }
                    let out = body.slots[dst].clone();
                    body.bridge_args(pc as i128, &word(0), &word(0), Some(&out), &temporary);
                }
                AdvanceFrozen(cursor, Some(dst), _)
                | AdvanceInput(cursor, Some(dst), _)
                | ProbeComponentPlace(dst, cursor, ..)
                | ProbePlace(dst, cursor, ..)
                | Row(dst, cursor, _)
                | AdvanceArray(cursor, dst, _) => {
                    let value = body.get(cursor);
                    let key = match &step.op {
                        Op::ProbePlace(
                            _,
                            _,
                            faux_exec::ir::PlaceProjection::Index(key)
                            | faux_exec::ir::PlaceProjection::Key(key),
                            _,
                        ) => body.get(key),
                        _ => word(0),
                    };
                    let out = body.slots[dst].clone();
                    let status = body.bridge_status(
                        pc as i128,
                        &value,
                        &key,
                        Some(&out),
                        &body.activation.clone(),
                    );
                    let end = body.fun.cmp("eq", &status, &int(32, 8));
                    let good = body.fun.block();
                    body.fun.branch(&end, blocks[&next[1]], good);
                    body.fun.enter(good);
                    body.propagate(status, Some(body.current_site()[0].clone()));
                }
                AdvanceQuery(cursor, bindings, _) => {
                    let value = body.get(cursor);
                    let status = body.bridge_status(
                        pc as i128,
                        &value,
                        &word(0),
                        None,
                        &body.activation.clone(),
                    );
                    let end = body.fun.cmp("eq", &status, &int(32, 8));
                    let good = body.fun.block();
                    body.fun.branch(&end, blocks[&next[1]], good);
                    body.fun.enter(good);
                    body.propagate(status, Some(body.current_site()[0].clone()));
                    for (index, dst) in bindings.iter().enumerate() {
                        if let Some(dst) = dst {
                            let cell = body.fun.offset(&body.scratch, &word(index));
                            let value = body.fun.read(&cell);
                            body.put(dst, &value);
                        }
                    }
                }
                AdvanceFrozen(cursor, None, _) | AdvanceInput(cursor, None, _) => {
                    let value = body.get(cursor);
                    let status = body.bridge_status(
                        pc as i128,
                        &value,
                        &word(0),
                        None,
                        &body.activation.clone(),
                    );
                    let end = body.fun.cmp("eq", &status, &int(32, 8));
                    let good = body.fun.block();
                    body.fun.branch(&end, blocks[&next[1]], good);
                    body.fun.enter(good);
                    body.propagate(status, Some(body.current_site()[0].clone()));
                }
                Detach(_, _) => body.bridge(pc as i128, &word(0), &word(0), None),
                Destroy(entity) | DetachEntity(entity, _) => {
                    let entity = body.get(entity);
                    body.bridge(pc as i128, &entity, &word(0), None);
                }
                Attach(entity, _, src) => {
                    let entity = body.get(entity);
                    let value = body.get(src);
                    body.bridge(pc as i128, &entity, &value, None);
                }
                Install(_, _, src) => {
                    let value = body.get(src);
                    body.bridge(pc as i128, &word(0), &value, None);
                }
                IntegerRepr(dst, src) | BorrowRead(dst, src) => {
                    let value = body.get(src);
                    body.put(dst, &value);
                }
                Write(dst, src) => {
                    let place = body.get(dst);
                    let val = body.get(src);
                    body.bridge(pc as i128, &place, &val, None);
                }
                Emit(_, src) => {
                    let value = body.get(src);
                    body.bridge(pc as i128, &value, &word(0), None);
                }
                Start(target, args) | Schedule(target, args, _) => {
                    if matches!(step.op, Start(..)) {
                        body.charge(false);
                        fault(&mut body, &mut faults, 1);
                    }
                    let delay = if let Schedule(_, _, delay) = &step.op {
                        body.get(delay)
                    } else {
                        word(0)
                    };
                    let scratch = body.scratch.clone();
                    for (index, (param, _)) in program.regions[target]
                        .header
                        .signature
                        .params
                        .iter()
                        .enumerate()
                    {
                        let value = body.get(&args[param]);
                        let cell = body.fun.offset(&scratch, &word(index));
                        body.fun.store(&cell, &value);
                    }
                    let metered = body.metered.clone().unwrap_or_else(|| word(0));
                    body.bridge_args(pc as i128, &delay, &metered, None, &scratch);
                    if scope != Scope::Delta { pending.push(target.clone()); }
                }
                _ => return Err(format!("未支持执行形：{name} {} {:?}", step.site, step.op)),
            }
            body.fun.jump(blocks[&next[0]]);
        }
        if scope == Scope::Delta && !body.needs_host && !framed
            && region.header.signature.params.iter().all(|(_, ty)|
                matches!(ty, Ty::Value(layout) if scalar(&program.config.layouts[layout])))
            && scalar(&program.config.layouts[&region.header.signature.result])
        {
            // 未使用宿主桥也没有嵌套调用的叶可直接接收区域窗口。
            let leaf = !region.steps.iter().any(|s| matches!(s.op, Op::Call(..) | Op::Next(..)));
            if leaf {
                module.add(run::leaf_adapter(body.region_index));
            }
            scalar_entries.insert(body.region_index, leaf);
        }
        module.add(body.fun);
    }
    if direct {
        let signature = Sig(STATUS, [vec![WORD], abi().1].concat());
        let mut entry = Fun::new(&format!("{prefix}_entry"), signature);
        entry.no_jump_tables();
        let args = (1..=8).map(|index| entry.arg(index)).collect::<Vec<_>>();
        let args = args.iter().collect::<Vec<_>>();
        for (name, index) in symbols.iter().filter(|(name, _)| emitted.contains(*name)) {
            if !roots.contains(name) && !interpreted.iter().any(|task|program.regions[task].steps.iter().any(|step|matches!(&step.op,Op::Call(_,target,_) if target == name))) && !program.regions.values().any(|region| {
                region.steps.iter().any(|step| matches!(&step.op, Op::Start(target, _) | Op::Schedule(target, _, _) if target == name))
            }) {
                continue;
            }
            let yes = entry.block();
            let no = entry.block();
            let test = entry.cmp("eq", &entry.arg(0), &word(*index));
            entry.branch(&test, yes, no);
            entry.enter(yes);
            let result = entry.call(&format!("{prefix}{index}"), &abi(), &args);
            entry.ret(&result);
            entry.enter(no);
        }
        entry.ret(&int(32, u32::MAX.into()));
        module.add(entry);
    }
    Ok(Image {
        ll: module.finish(),
        scalar_entries,
        heap_calls,
        symbols: symbols
            .into_iter()
            .filter(|(name, _)| emitted.contains(name))
            .collect(),
        sites: faults,
        direct_ids: ids.cloned(),
        region_fields: false,
        sealed_pairs,
        hosted: Vec::new(),
        hosted_data: Default::default(),
        shared: None,
        fallbacks: vec![],
    })
}

/// 把另一个模块的文本接到后面。两边都用到的外部声明只留一份，LLVM 不接受重复声明。
fn append_module(ll: &mut String, other: &str) {
    let known: BTreeSet<String> = ll.lines().filter(|line| line.starts_with("declare ")).map(Into::into).collect();
    for line in other.lines().filter(|line| !known.contains(*line)) {
        ll.push_str(line);
        ll.push('\n');
    }
}

#[test]
fn joined_modules_declare_each_external_once() {
    let mut ll = "declare i64 @a(double)\ndefine void @f() {\n}\n".to_string();
    append_module(&mut ll, "declare i64 @a(double)\ndeclare i64 @b(double)\ndefine void @g() {\n}\n");
    assert_eq!(ll, "declare i64 @a(double)\ndefine void @f() {\n}\ndeclare i64 @b(double)\ndefine void @g() {\n}\n");
}

fn sine(fun: &mut Fun, turns: Val, cosine: bool) -> Val {
    let turns = if cosine {
        fun.bin("add", &turns, &int(64, 1 << 30))
    } else {
        turns
    };
    let fraction = fun.bin("and", &turns, &int(64, 0xffff_ffff));
    let quadrant = fun.bin("lshr", &fraction, &int(64, 30));
    let odd = fun.bin("and", &quadrant, &int(64, 1));
    let odd = fun.cmp("ne", &odd, &int(64, 0));
    let within = fun.bin("and", &fraction, &int(64, 0x3fff_ffff));
    let reflected = fun.bin("sub", &int(64, 1 << 30), &within);
    let within = fun.select(&odd, &reflected, &within);
    let wide = ir::Ty::I(128);
    let within = fun.cast("zext", &within, wide);
    let angle = fun.bin("mul", &within, &int(128, 6_746_518_852));
    let angle = fun.bin("ashr", &angle, &int(128, 30));
    let square = fun.bin("mul", &angle, &angle);
    let square = fun.bin("ashr", &square, &int(128, 32));
    let mut term = angle.clone();
    let mut sum = angle;
    for divisor in [6, 20, 42, 72, 110] {
        let product = fun.bin("mul", &term, &square);
        let scaled = fun.bin("ashr", &product, &int(128, 32));
        let negated = fun.bin("sub", &int(128, 0), &scaled);
        term = fun.bin("sdiv", &negated, &int(128, divisor));
        sum = fun.bin("add", &sum, &term);
    }
    let negative = fun.cmp("uge", &quadrant, &int(64, 2));
    let negated = fun.bin("sub", &int(128, 0), &sum);
    let result = fun.select(&negative, &negated, &sum);
    fun.cast("trunc", &result, WORD)
}

struct Body<'a> {
    fun: Fun,
    program: &'a Program,
    region: &'a Region,
    slots: BTreeMap<String, Cell>,
    scratch: Val,
    activation: Val,
    region_index: usize,
    needs_host: bool,
    direct: bool,
    metered: Option<Val>,
}
impl Body<'_> {
    fn stack_step(&mut self, plan: &stack::Plan<'_>, data: &BTreeMap<&str, Val>, pc: usize, op: &Op) -> bool {
        let layouts = &self.program.config.layouts;
        match op {
            Op::Local(dst, src) | Op::ReadOnlyLocal(dst, src) if plan.roots.contains_key(dst.as_str()) => {
                let target = &data[dst.as_str()];
                let source = &data[src.as_str()];
                for index in 0..plan.roots[dst.as_str()] {
                    let cell = self.fun.offset(source, &word(index));
                    let value = self.fun.read(&cell);
                    let cell = self.fun.offset(target, &word(index));
                    self.fun.store(&cell, &value);
                }
                let address = self.fun.cast("ptrtoint", target, WORD);
                self.put(dst, &address);
            }
            Op::PackRecord(dst, fields) if plan.values.contains_key(dst.as_str()) => {
                // 栈上的值按布局的成员顺序平铺，构造的实参表按字段名排。
                let Layout::Record(layout) = self.layout(dst) else { unreachable!() };
                let names: Vec<String> = layout.keys().cloned().collect();
                for (index, name) in names.iter().enumerate() {
                    let value = self.get(&fields[name]);
                    let cell = self.fun.offset(&data[dst.as_str()], &word(index));
                    self.fun.store(&cell, &value);
                }
            }
            Op::PackSum(dst, tag, src) if plan.values.contains_key(dst.as_str()) => {
                let Layout::Sum(tags) = self.layout(dst) else { unreachable!() };
                let tag = tags.keys().position(|name| name == tag).unwrap();
                let base = &data[dst.as_str()];
                let cell = self.fun.offset(base, &word(0));
                self.fun.store(&cell, &word(tag));
                let entry = self.get(src);
                let cell = self.fun.offset(base, &word(1));
                self.fun.store(&cell, &entry);
                for index in 2..plan.values[dst.as_str()] {
                    let cell = self.fun.offset(base, &word(index));
                    self.fun.store(&cell, &word(0));
                }
            }
            Op::Field(dst, src, field) | Op::Case(dst, src, field) | Op::Index(dst, src, field)
                if plan.places.contains(dst.as_str()) => {
                let base = self.stack_address(src);
                let offset = match self.layout(src) {
                    Layout::Record(fields) => word(fields.before(field).map(|(_, ty)| stack::width(layouts, ty).unwrap()).sum::<usize>()),
                    Layout::Sum(tags) => {
                        let tag = tags.keys().position(|name| name == field).unwrap();
                        let cell = self.fun.offset(&base, &word(0));
                        let actual = self.fun.read(&cell);
                        let matches = self.fun.cmp("eq", &actual, &word(tag));
                        self.stack_check(&matches, 5);
                        word(1)
                    }
                    Layout::FixedArray(item, len) => {
                        let width = stack::width(layouts, item).unwrap();
                        let limit = (*len).min(i32::MAX as usize + 1);
                        let index = self.get(field);
                        let index = self.fun.cast("trunc", &index, ir::Ty::I(32));
                        let index = self.fun.cast("zext", &index, WORD);
                        let valid = self.fun.cmp("ult", &index, &word(limit));
                        self.stack_check(&valid, STACK_INDEX_BOUNDS as i32);
                        self.fun.bin("mul", &index, &word(width))
                    }
                    _ => unreachable!(),
                };
                let cell = self.fun.offset(&base, &offset);
                let address = self.fun.cast("ptrtoint", cell.address(), WORD);
                self.put(dst, &address);
            }
            Op::Read(dst, src) if plan.places.contains(src.as_str()) => {
                let base = self.stack_address(src);
                if let Some(&size) = plan.values.get(dst.as_str()) {
                    for index in 0..size {
                        let cell = self.fun.offset(&base, &word(index));
                        let value = self.fun.read(&cell);
                        let output = self.fun.offset(&data[dst.as_str()], &word(index));
                        self.fun.store(&output, &value);
                    }
                } else {
                    let cell = self.fun.offset(&base, &word(0));
                    let value = self.fun.read(&cell);
                    self.put(dst, &value);
                }
            }
            Op::Read(dst, src) | Op::AdvanceEntity(dst, src) if plan.values.contains_key(dst.as_str()) => {
                let source = self.get(src);
                let out = self.fun.offset(&data[dst.as_str()], &word(0));
                self.bridge(pc as i128, &source, &word(1), Some(&out));
            }
            Op::Equal(dst, left, right, negate) if plan.comparisons.contains(&pc) => {
                let mut same = Vec::new();
                for index in 0..2 {
                    let left = self.fun.offset(&data[left.as_str()], &word(index));
                    let right = self.fun.offset(&data[right.as_str()], &word(index));
                    let left = self.fun.read(&left);
                    let right = self.fun.read(&right);
                    same.push(self.fun.cmp(if *negate { "ne" } else { "eq" }, &left, &right));
                }
                let result = self.fun.bin(if *negate { "or" } else { "and" }, &same[0], &same[1]);
                self.put_small(dst, result);
            }
            Op::Write(dst, src) if plan.places.contains(dst.as_str()) => {
                let base = self.stack_address(dst);
                let value = self.get(src);
                let cell = self.fun.offset(&base, &word(0));
                self.fun.store(&cell, &value);
            }
            _ => return false,
        }
        true
    }
    fn stack_address(&mut self, slot: &str) -> Val {
        let address = self.get(slot);
        self.fun.cast("inttoptr", &address, PTR)
    }
    fn stack_check(&mut self, valid: &Val, status: i32) {
        let success = self.fun.block();
        let failure = self.fun.block();
        self.fun.branch(valid, success, failure);
        self.fun.enter(failure);
        self.fun.fail(status);
        self.fun.enter(success);
    }
    fn suspend(&mut self, pc: usize) {
        let keys = saved_slots(self.region);
        let params = self.region.header.signature.params.len();
        let packet = self.fun.words(keys.len() + params + 1);
        for (index, id) in keys.keys().enumerate() {
            let value = self.get(id);
            let cell = self.fun.offset(&packet, &word(index));
            self.fun.store(&cell, &value);
        }
        for index in 0..params {
            let input = self.fun.offset(&self.fun.arg(5), &word(index));
            let value = self.fun.read(&input);
            let dst = self.fun.offset(&packet, &word(keys.len() + index));
            self.fun.store(&dst, &value);
        }
        let layer = self.fun.cmp("ne", &self.fun.arg(6), &ir::null());
        let layer = self.fun.cast("zext", &layer, WORD);
        let dst = self.fun.offset(&packet, &word(keys.len() + params));
        self.fun.store(&dst, &layer);
        let owner = self.fun.cast("ptrtoint", &self.activation, WORD);
        let metered = self.metered.clone().unwrap_or_else(|| word(0));
        self.bridge_args(pc as i128, &owner, &metered, None, &packet);
        self.fun.ret(&int(32, 10));
    }
    fn get(&mut self, id: &str) -> Val {
        self.fun.read(&self.slots[id])
    }
    fn put(&mut self, id: &str, value: &Val) {
        self.fun.store(&self.slots[id], value)
    }
    fn put_small(&mut self, id: &str, value: Val) {
        let value = widen(&mut self.fun, value);
        self.put(id, &value);
    }
    /// 数字结果写进字槽：有符号整数符号扩展，无符号整数与浮点零扩展。
    fn put_number(&mut self, id: &str, value: Val, num: Num) {
        let value = widen_number(&mut self.fun, value, num);
        self.put(id, &value);
    }
    fn layout(&self, id: &str) -> &Layout {
        &self.program.config.layouts[layout_id(slot_type(self.region, id))]
    }
    fn num(&self, id: &str) -> Result<Num, String> {
        numeric(self.layout(id)).ok_or_else(|| format!("未支持原生数值布局：{:?}", self.layout(id)))
    }
    fn greater(&mut self, num: Num, left: &Val, right: &Val) -> Val {
        let key = |fun: &mut Fun, value: &Val| {
            let raw = operand(fun, value.clone(), num);
            if !matches!(num, Num::F32 | Num::F64) {
                return raw;
            }
            let wide = if num == Num::F32 {
                fun.cast("fpext", &raw, ir::Ty::F64)
            } else {
                raw
            };
            let bits = fun.bits(&wide, WORD);
            let sign = fun.bin("ashr", &bits, &word(63));
            let mask = fun.bin("lshr", &sign, &word(1));
            fun.bin("xor", &bits, &mask)
        };
        let left = key(&mut self.fun, left);
        let right = key(&mut self.fun, right);
        self.fun.cmp(
            if matches!(num, Num::Int(_, false, _)) {
                "ugt"
            } else {
                "sgt"
            },
            &left,
            &right,
        )
    }
    fn math(&mut self, dst: &str, op: NumericOp, left: &str, right: &str) -> Result<(), String> {
        let num = self.num(left)?;
        let lhs = self.get(left);
        let rhs = self.get(right);
        if op.shift() {
            let rhs_num = self.num(right)?;
            let lhs = operand(&mut self.fun, lhs, num);
            let rhs = operand(&mut self.fun, rhs, rhs_num);
            let result = number::shift(
                &mut self.fun,
                num,
                rhs_num,
                op == NumericOp::Shl,
                &lhs,
                &rhs,
            );
            self.put_number(dst, result, num);
            return Ok(());
        }
        let left = operand(&mut self.fun, lhs, num);
        let right = operand(&mut self.fun, rhs, num);
        let value = if op.comparison() && matches!(num, Num::F32 | Num::F64) {
            let predicate = match op {
                NumericOp::Eq => "oeq",
                NumericOp::Ne => "une",
                NumericOp::Lt => "olt",
                NumericOp::Le => "ole",
                NumericOp::Gt => "ogt",
                NumericOp::Ge => "oge",
                _ => unreachable!(),
            };
            self.fun.float_cmp(predicate, &left, &right)
        } else if op.comparison() {
            let signed = !matches!(num, Num::Int(_, false, _));
            let predicate = match (op, signed) {
                (NumericOp::Eq, _) => "eq",
                (NumericOp::Ne, _) => "ne",
                (NumericOp::Lt, true) => "slt",
                (NumericOp::Le, true) => "sle",
                (NumericOp::Gt, true) => "sgt",
                (NumericOp::Ge, true) => "sge",
                (NumericOp::Lt, false) => "ult",
                (NumericOp::Le, false) => "ule",
                (NumericOp::Gt, false) => "ugt",
                (NumericOp::Ge, false) => "uge",
                _ => unreachable!(),
            };
            self.fun.cmp(predicate, &left, &right)
        } else {
            let name = match op {
                NumericOp::Add => "add",
                NumericOp::Sub => "sub",
                NumericOp::Mul => "mul",
                NumericOp::Div => "div",
                NumericOp::Rem => "rem",
                _ => unreachable!(),
            };
            if num == Num::F32 {
                let left = self.fun.cast("fpext", &left, ir::Ty::F64);
                let right = self.fun.cast("fpext", &right, ir::Ty::F64);
                let result = number::binary(&mut self.fun, Num::F64, name, &left, &right);
                self.fun.cast("fptrunc", &result, ir::Ty::F32)
            } else {
                number::binary(&mut self.fun, num, name, &left, &right)
            }
        };
        // 比较结果是 0/1 的独立值，算术结果才是目标数字类型的字。
        if op.comparison() {
            self.put_small(dst, value);
        } else {
            self.put_number(dst, value, num);
        }
        Ok(())
    }
    fn check_overlap<'a>(&mut self, slots: impl Iterator<Item = &'a str>) {
        let values = slots.map(|slot| self.get(slot)).collect::<Vec<_>>();
        for (index, left) in values.iter().enumerate() {
            for right in &values[..index] {
                self.bridge(OVERLAP, left, right, None);
            }
        }
    }
    fn charge(&mut self, force_fuel: bool) {
        self.debit(0, 3);
        if force_fuel || self.region.header.owner.is_some() {
            self.debit(1, 4);
        } else if let Some(metered) = &self.metered {
            let active = self.fun.cmp("ne", metered, &word(0));
            let charge = self.fun.block();
            let done = self.fun.block();
            self.fun.branch(&active, charge, done);
            self.fun.enter(charge);
            self.debit(1, 4);
            self.fun.jump(done);
            self.fun.enter(done);
        }
    }
    fn debit(&mut self, index: usize, status: i32) {
        let meters = self.fun.arg(1);
        let cell = self.fun.offset(&meters, &word(index));
        let balance = self.fun.read(&cell);
        let empty = self.fun.cmp("eq", &balance, &word(0));
        number::guard(&mut self.fun, &empty, status);
        let next = self.fun.bin("sub", &balance, &word(1));
        self.fun.store(&cell, &next);
    }
    fn current_site(&self) -> &[(Cell, Val)] {
        self.fun.fault_fields()
    }
    fn propagate(&mut self, status: Val, site: Option<(Cell, Val)>) {
        let good = self.fun.block();
        let fail = self.fun.block();
        let ok = self.fun.cmp("eq", &status, &int(32, 0));
        self.fun.branch(&ok, good, fail);
        self.fun.enter(fail);
        if let Some((cell, value)) = site {
            self.fun.store(&cell, &value);
        }
        self.fun.ret(&status);
        self.fun.enter(good);
    }
    fn bridge(&mut self, pc: i128, left: &Val, right: &Val, out: Option<&Cell>) {
        self.bridge_args(pc, left, right, out, &self.activation.clone());
    }
    fn bridge_args(&mut self, pc: i128, left: &Val, right: &Val, out: Option<&Cell>, extra: &Val) {
        let site = self.current_site()[0].clone();
        let status = self.bridge_status(pc, left, right, out, extra);
        self.propagate(status, Some(site));
    }
    fn hot(&mut self, kind: usize, left: &Val, right: &Val, out: Option<&Cell>) {
        let site = self.current_site()[0].clone();
        let out = out.map_or(&self.scratch, Cell::address);
        let status = self.fun.call(
            "n6_hot",
            &hot_abi(),
            &[&self.fun.arg(0), &word(kind), left, right, out],
        );
        self.propagate(status, Some(site));
    }
    fn bridge_status(
        &mut self,
        pc: i128,
        left: &Val,
        right: &Val,
        out: Option<&Cell>,
        extra: &Val,
    ) -> Val {
        self.needs_host |= !matches!(pc, LEAVE | TABLE_CALL);
        let out = out.map_or(&self.scratch, Cell::address);
        let context = self.fun.arg(0);
        let region = word(self.region_index);
        let pc = int(64, pc);
        let args = [&context, &region, &pc, left, right, out, extra];
        if self.direct {
            self.fun.call("n6_world", &bridge_abi(), &args)
        } else {
            self.fun.indirect(&self.fun.arg(3), &bridge_abi(), &args)
        }
    }
}
