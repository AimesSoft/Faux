use faux_exec::{abi::{Layout, QueryAccess, Ty}, ir::{Builtin as Intrinsic, Op, PlaceProjection, Program, Site, Step}, number::{Number, NumericOp, Overflow}};
use faux_runtime::{REGION_TEXT_LEN, REGION_TEXT_TAKE, REGION_TEXT_DROP, REGION_TEXT_CONTAINS};
use faux_runtime::{Kind, RegionArrayV2, RegionEntryV2, RegionFieldV2, RegionSumV2, RuntimeIds};
use std::{collections::{BTreeMap, BTreeSet}, fmt::Write};

#[cfg(test)]
mod abi_tests;

#[derive(Clone, Debug)]
struct WorldPlace {
    kind: Kind,
    path: Vec<u32>,
    entity: String,
    install: String,
}

#[derive(Clone, Debug)]
enum Slot {
    Words(String),
    World(WorldPlace),
    /// 这次区域调用中按指令保存的运行时位置，含完整见证。
    Bound(access::Source),
    /// 未建表的空字面量，或本次调用中一次读取得到的表值。
    MapValue(Option<usize>),
    /// 冻结表的一行：运行时键与各键对应的字面量行，字段投影按键分派。
    Table(String, Vec<(u64, serde_json::Value)>),
    Cursor(usize),
    /// 冻结表游标：位置变量和冻结的各项。
    Frozen(String, Vec<serde_json::Value>),
    /// 资源数组元素：数组计划序号与原 Index 位点签发的元素见证。
    Element(usize, String),
    /// 帧内动态数组（值或局部位置），由第 k 个宿主缓冲承载；只支持追加、取长和按下标读写元素，
    /// 这些编辑都不截断已有元素的见证，所以元素位置只需记下标。
    Buffer(usize),
    /// 帧内动态数组的元素：缓冲序号、下标变量与投影时的缓冲代数见证。
    BufferElement(usize, String, String),
    /// 读表版的冻结表行（注册表查找或冻结遍历的当前项）：运行时键、来源（函数，步号）和已投影的字段路径。
    TableRef { key: String, function: String, pc: usize, path: Vec<String> },
    /// 读表版的冻结遍历游标：位置变量与来源。
    FrozenRef(String, String, usize),
    /// 资源数组元素里的一个字段：数组计划序号、元素见证、元素内的字偏移与字段路径。
    ElementField(usize, String, usize, Vec<u32>),
    /// 局部数组值的元素里的一个位置。
    Item(arrays::Item),
    /// 局部数组值的游标：持有数组的位置、下一个下标与元素布局。
    Walk(Box<Slot>, String, String),
    /// 世界里的嵌套数组，或数组元素里的位置。
    Nest(nests::Nest),
    /// 嵌套数组的游标：数组位置与下一个下标。
    NestCursor(nests::Nest, String),
    /// 动态键投影：世界位置与运行时键。
    Key(Box<WorldPlace>, String),
    /// 资源数组游标：数组计划序号与下一个下标。
    ArrayCursor(usize, String),
    /// 输入游标：位置变量；事件由宿主按每次会话尝试交给入口，只在本帧内有效。
    Input(String),
}

/// 读表版的数据来源，都按（函数，步号）在本会话程序的执行形里取，按会话布局平铺成字表。
/// 生成代码只按表号和下标取字，因此同一份代码适用于数据或常量改过的会话。
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Datum {
    /// `Int` 常量或定长字面量资源的值。
    Constant { function: String, pc: usize, layout: String },
    /// 注册表查找各行（按会话条目编号排）或冻结遍历各项（按位置排）某字段路径上的值。
    Rows { function: String, pc: usize, path: Vec<String>, layout: String },
    /// 冻结遍历的项数。
    Count { function: String, pc: usize },
    /// 数组字面量：首字为元素个数，后接各元素。
    Array { function: String, pc: usize, layout: String },
}

/// 通用外部调用计划：在宿主桥按布局解包参数、分发回调或发请求并写回返回值。
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct ExternPlan {
    pub name: String,
    pub arg_layouts: Vec<(String, usize)>,
    pub ret_layout: String,
    pub ret_width: usize,
    pub is_unit: bool,
    pub metered: bool,
}

/// 区域代码共用的本体文本和位点编号。装载后，读表版的新文本接在本体段之后。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct StaticData {
    /// 空串固定为 0，表下标即区域文本句柄。
    pub strings: Vec<String>,
    pub sites: Vec<Site>,
    /// 各函数执行形的静态事实，编各个入口时共用。
    #[serde(skip)]
    facts: FactCache,
}

type FactCache = std::sync::Arc<std::sync::Mutex<BTreeMap<String, std::sync::Arc<arrays::Facts>>>>;

impl Default for StaticData {
    fn default() -> Self {
        Self { strings: vec![String::new()], sites: vec![], facts: Default::default() }
    }
}

/// 会话字表里的数组常量：数组头和它的字，地址在存活期内不变。
#[derive(Default)]
pub(super) struct ArrayConstants(Vec<(Box<Array>, Box<[u64]>)>);

impl ArrayConstants {
    fn add(&mut self, len: usize, words: Vec<u64>) -> u64 {
        let words = words.into_boxed_slice();
        let array = Box::new(Array { words: words.as_ptr().cast_mut(), len, cap: len, low: usize::MAX, since: usize::MAX,
            epoch: 0, born: 0, base: 0, shared: 1 });
        let handle = std::ptr::from_ref(&*array) as u64;
        self.0.push((array, words));
        handle
    }
}

/// 一个区域入口的降级结果。根入口无参数；调用入口由旧路径经宿主桥进入，
/// 参数与返回值按字槽平铺，实体字为逻辑出生号。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Lowering {
    pub target: String,
    /// 段根由外壳直接进入；否则是旧路径调用者经桥进入的同步调用入口。
    pub root: bool,
    pub symbol: String,
    pub source: String,
    pub fields: Vec<(Kind, Vec<u32>, Option<usize>)>,
    pub sums: Vec<(Kind, Vec<u32>)>,
    pub arrays: Vec<(u32, Vec<u32>, usize)>,
    /// 本入口生成的代码只读数组视图；旧镜像没有这个保证。经入口槽的调用另行判定。
    #[serde(default)]
    pub reads_arrays_only: bool,
    pub components: Vec<u32>,
    pub queries: Vec<faux_runtime::Query>,
    pub paths: Vec<(Kind, Vec<u32>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accesses: Vec<access::Access>,
    /// 经宿主做的世界操作：根种类、字段路径，以及数组追加、弹出的元素布局或整份读写的值布局。
    pub array_ops: Vec<(Kind, Vec<u32>, String)>,
    /// 嵌套数组元素里的平铺位置与字宽，装载时换算成元素内的格偏移。
    #[serde(default)]
    pub spans: Vec<(Kind, Vec<u32>, usize)>,
    /// 区内安装：组件编号、组件名与所装值的布局。
    pub installs: Vec<(u32, String, String)>,
    /// `Builtin::Format` 源值的布局名表。
    pub formats: Vec<String>,
    /// 收取和发出的事件布局。
    #[serde(default)]
    pub events: Vec<String>,
    /// `Op::ExternCall` 外部调用计划表。
    pub externs: Vec<ExternPlan>,
    /// 区域内调用的目标名；生成代码按下标取本入口的入口槽，会话装载时按选版结果填槽。
    #[serde(default)]
    pub calls: Vec<String>,
    /// 计数版按调用位置各留一个槽。旧目录中同一目标的不同位置可能共用一槽。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub call_sites: Vec<Option<(Site, faux_mid::ir::FrameId)>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guard_sites: Vec<(Site, faux_mid::ir::FrameId)>,
    /// 与 `calls` 逐项对应的 `Callee` 前提：降级时被调者的签名与是否可能挂起。
    #[serde(default)]
    pub callee_facts: Vec<String>,
    /// 展开时留了检查的被调者和它们的 `Callee` 前提：被模组改过时改由解释器执行，展开的那份不用。
    #[serde(default)]
    pub guards: Vec<(String, String)>,
    /// 进入守卫调用前先完成所有可写局部的写时复制，再解析只读位置。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stable_guard_locals: bool,
    /// 帧内动态数组缓冲的元素字宽。
    pub buffers: Vec<usize>,
    /// 本入口读取的事件布局；非空时宿主每次调用前按它平铺本帧事件。
    pub inputs: Option<String>,
    /// 展开进本入口的同步被调者；共享世界里它们都须仍是本体全速版或读表版，入口才可用。
    pub inlined: BTreeSet<String>,
    /// 保存实际展开的每一次调用。相同的被调函数可以有不同调用者与来源位点。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<faux_mid::ir::InlineFrame>,
    /// 读表版：常量、字面量和冻结表都从 `data` 的字表取，不烘进代码。
    pub tabled: bool,
    pub data: Vec<Datum>,
    pub optional_tags: Option<[u32; 2]>,
    pub params: Vec<String>,
    pub param_words: usize,
    pub result: String,
    pub result_words: usize,
    /// 代码依赖的布局形状（含成员布局）。本体 AOT 编出的入口只能用在这些布局形状都没被模组改过的会话；
    /// 组件和资源字段的偏移不在其中，装载时按名字链接。
    pub layouts: BTreeMap<String, Layout>,
}

impl Lowering {
    fn call_slot(&mut self, program: &Program, callee: &str, site: Option<(&Site, faux_mid::ir::FrameId)>) -> Lowered<usize> {
        if !faux_vm::count::ENABLED && let Some(i) = self.calls.iter().position(|old| old == callee) {
            return Ok(i);
        }
        let fact = optimized::callee_fact(program, callee).ok_or("被调者没有 Callee 事实")?;
        let i = self.calls.len();
        self.calls.push(callee.into());
        self.callee_facts.push(fact);
        if faux_vm::count::ENABLED { self.call_sites.push(site.map(|(s, id)| (s.clone(), id))); }
        Ok(i)
    }
    /// 会话程序里这些布局的形状是否与编译时一致；不一致时给出第一个变了的布局。
    pub(super) fn layouts_hold(&self, program: &Program) -> Result<(), String> {
        match self.layouts.iter().find(|(id, layout)| program.config.layouts.get(*id).map(shape).as_ref() != Some(layout)) {
            Some((id, _)) => Err(format!("布局 {id} 被模组改过")),
            None => Ok(()),
        }
    }
}

struct Emitter<'a> {
    /// 数组值按一字句柄表示；否则只有帧内缓冲，含数组的值没有字布局。
    handles: bool,
    /// 嵌套数组页缓存的声明，放在入口函数最外层：展开的被调者每次进入都沿用。
    caches: String,
    /// 较大的同步值调用经入口槽进入，不展开。
    calls: bool,
    /// 展开的调用都留检查，被调者可以单独换成解释执行。
    guarded: bool,
    facts: FactCache,
    program: &'a Program,
    ids: &'a RuntimeIds,
    image: Lowering,
    strings: &'a mut Vec<String>,
    /// 整个入口占一段位点编号，含在其中展开的被调者。
    site_base: usize,
    sites: Vec<Site>,
    serial: usize,
    stack: Vec<(String, faux_mid::ir::FrameId)>,
    /// 正在降级的位点，拒绝时随原因一起报出。
    site: String,
    /// 按平铺字宽用过的布局；字宽、字段偏移和分支形状都按它们连同成员一起烘进代码。
    consulted: std::cell::RefCell<BTreeSet<String>>,
    /// 只看过顶层形状（种类、成员名与成员布局名）的布局；成员本身用到时另记。
    peeked: std::cell::RefCell<BTreeSet<String>>,
}

type Lowered<T> = Result<T, String>;

pub(super) mod access;
use access::Action;
mod arrays;
pub(super) mod guards;
pub(super) mod nests;
pub(super) mod optimized;

/// 区域代码依赖的布局形状：注册表编号只占一字，条目清单的变化由字表承担，不算形状变化。
fn shape(layout: &Layout) -> Layout {
    match layout {
        Layout::RegistryId(_) => Layout::RegistryId(vec![]),
        layout => layout.clone(),
    }
}

/// `consulted` 连同它们的成员布局，加上 `peeked` 各自的顶层形状，按 `program` 的形状。
fn shapes(program: &Program, consulted: BTreeSet<String>, peeked: BTreeSet<String>) -> BTreeMap<String, Layout> {
    let mut pending = consulted.into_iter().collect::<Vec<_>>();
    let mut shapes = BTreeMap::new();
    while let Some(id) = pending.pop() {
        if shapes.contains_key(&id) { continue; }
        let layout = &program.config.layouts[&id];
        match layout {
            Layout::Record(_) | Layout::Sum(_) => pending.extend(layout.member_types().into_iter().cloned()),
            Layout::Array(item) | Layout::FixedArray(item, _) => pending.push(item.clone()),
            Layout::Map(key, item) => pending.extend([key.clone(), item.clone()]),
            _ => {}
        }
        shapes.insert(id, shape(layout));
    }
    for id in peeked {
        let layout = shape(&program.config.layouts[&id]);
        shapes.entry(id).or_insert(layout);
    }
    shapes
}

pub(super) fn prelude() -> &'static str {
    include_str!("hosted.c")
}

impl Lowering {
    /// `calls` 允许较大的同步值调用经入口槽进入；被调者须由会话选版保证有入口。
    /// `guarded` 只用于读表版：不经入口槽的调用照样展开，但先查被调者是否被改过。
    pub(super) fn compile(program: &Program, ids: &RuntimeIds, target: &str, index: usize, root: bool, tabled: bool, calls: bool, guarded: bool,
        shared: &mut StaticData) -> Lowered<Self>
    {
        let region = program.regions.get(target).ok_or("没有执行形")?;
        let symbol = format!("n6_hosted_{index}");
        let mut emitter = Emitter {
            handles: true, calls, guarded, facts: shared.facts.clone(), caches: String::new(),
            program, ids, serial: 0, stack: vec![], site: String::new(),
            strings: &mut shared.strings, site_base: shared.sites.len(), sites: vec![],
            consulted: Default::default(),
            peeked: Default::default(),
            image: Self {
                target: target.into(), root, symbol: symbol.clone(), source: String::new(), fields: vec![], components: vec![],
                sums: vec![], arrays: vec![], reads_arrays_only: true, queries: vec![], paths: vec![], accesses: vec![], array_ops: vec![], spans: vec![], installs: vec![],
                formats: vec![], events: vec![], externs: vec![], calls: vec![], call_sites: vec![], guard_sites: vec![], callee_facts: vec![], guards: vec![], stable_guard_locals: guarded, buffers: vec![], inputs: None,
                inlined: BTreeSet::new(), frames: vec![], tabled, data: vec![], optional_tags: None,
                params: vec![], param_words: 0, result: region.header.signature.result.clone(), result_words: 0,
                layouts: BTreeMap::new(),
            },
        };
        let mut slots = BTreeMap::new();
        let mut body = String::new();
        let mut borrowed = vec![];
        for (index, (key, ty)) in region.header.signature.params.iter().enumerate() {
            let layout = match ty {
                Ty::Value(layout) => {
                    let words = format!("(call->params + {})", emitter.image.param_words);
                    let detail = |e: String| format!("参数 {key}: value {layout}，{e}");
                    emitter.settle(&mut body, target, key, layout, &words, true).map_err(detail)?;
                    slots.insert(key.clone(), Slot::Words(words));
                    emitter.image.param_words += emitter.width(layout).map_err(detail)?;
                    layout
                }
                Ty::ReadOnly(layout) | Ty::Inout(layout) => {
                    let mode = if matches!(ty, Ty::Inout(_)) { "inout" } else { "ref" };
                    if !calls { return Err(format!("封闭入口无法传入参数 {key}: {mode} {layout}")); }
                    // 共享会话另传带见证的位置。借用参数不占值窗口，也不要求整份载荷有固定字宽。
                    borrowed.push(format!("{key}: {mode} {layout}"));
                    slots.insert(key.clone(), Slot::Bound(access::Source::Parameter(index)));
                    layout
                }
                _ => return Err(format!("区域入口不支持参数 {key}: {ty:?}")),
            };
            emitter.image.params.push(layout.clone());
        }
        emitter.image.result_words = emitter.width(&region.header.signature.result)?;
        emitter.function(&mut body, target, slots, "call->result", None).map_err(|error| {
            let params = if borrowed.is_empty() { String::new() } else { format!("（借用参数 {}）", borrowed.join(", ")) };
            format!("{} {error}{params}", emitter.site)
        })?;
        let buf_epochs = if emitter.image.buffers.is_empty() {
            String::new()
        } else {
            format!("    uint64_t buf_epoch[{}] = {{0}};\n    (void)buf_epoch;\n", emitter.image.buffers.len())
        };
        emitter.image.source = format!("\nN6_EXPORT uint32_t {symbol}(const N3RegionContextV2 *ctx, void *data) {{\n    const N6Call *call = data;\n    const N6Entry *entry = call->entry;\n    size_t active = SIZE_MAX;\n{buf_epochs}{}{body}return N3_OK;\n}}\n", emitter.caches);
        let mut consulted = emitter.consulted.take();
        let image = &emitter.image;
        consulted.extend(image.params.iter().chain([&image.result]).cloned());
        consulted.extend(image.installs.iter().map(|(_, _, layout)| layout.clone()));
        consulted.extend(image.array_ops.iter().map(|(_, _, layout)| layout.clone()));
        consulted.extend(image.formats.iter().chain(&image.events).cloned());
        for ext in &image.externs {
            consulted.extend(ext.arg_layouts.iter().map(|(layout, _)| layout.clone()));
            consulted.insert(ext.ret_layout.clone());
        }
        consulted.extend(image.data.iter().filter_map(|datum| match datum {
            Datum::Constant { layout, .. } | Datum::Rows { layout, .. } | Datum::Array { layout, .. } => Some(layout.clone()),
            Datum::Count { .. } => None,
        }));
        emitter.image.layouts = shapes(program, consulted, emitter.peeked.take());
        if !emitter.image.data.is_empty() {
            // 先登记本体读表版用到的文本，模组替换字表时沿用这段编号。
            emitter.image.fill(program, ids, emitter.strings, &mut ArrayConstants::default(), &BTreeSet::new())?;
        }
        shared.sites.extend(emitter.sites);
        Ok(emitter.image)
    }

    /// 按程序和编号填字表，文本在共享表中去重，数组常量归 `arrays`。展开的 `patched` 函数不会执行，它们的表留空。全速版只有数组常量经字表取。
    pub(super) fn fill(&self, program: &Program, ids: &RuntimeIds, strings: &mut Vec<String>, arrays: &mut ArrayConstants,
        patched: &BTreeSet<String>) -> Lowered<Vec<Vec<u64>>>
    {
        let mut words = |layout: &str, value: &serde_json::Value| words(program, ids, layout, value, strings, Some(&mut *arrays));
        let op = |function: &str, pc: usize| &program.regions[function].steps[pc].op;
        let constant = |function: &str, pc: usize| match op(function, pc) {
            Op::Const(_, value) => Ok(value.clone()),
            _ => Err(format!("{function} 第 {pc} 步不是常量")),
        };
        let at = |row: &serde_json::Value, path: &[String]| path.iter().fold(row.clone(), |value, name| value[name].clone());
        self.data.iter().map(|datum| Ok(match datum {
            Datum::Constant { function, .. } | Datum::Rows { function, .. } | Datum::Count { function, .. } | Datum::Array { function, .. }
                if patched.contains(function) => vec![0],
            Datum::Constant { function, pc, layout } => match op(function, *pc) {
                Op::Int(_, value) => vec![i64::from(*value) as u64],
                _ => words(layout, &constant(function, *pc)?)?,
            },
            Datum::Rows { function, pc, path, layout } => {
                let width = width(program, layout)?;
                match op(function, *pc) {
                    Op::RegistryLookup(_, _, rows) => {
                        let mut table = Vec::new();
                        for (entry, row) in rows {
                            let index = ids.entries.resolve(entry).ok_or("冻结表项未编号")? as usize;
                            table.resize(table.len().max((index + 1) * width), 0);
                            table[index * width..(index + 1) * width].copy_from_slice(&words(layout, &at(row, path))?);
                        }
                        table
                    }
                    Op::OpenFrozen(_, _, items) => items.iter().map(|item| words(layout, &at(item, path)))
                        .collect::<Lowered<Vec<_>>>()?.concat(),
                    _ => return Err(format!("{function} 第 {pc} 步不是冻结表")),
                }
            }
            Datum::Count { function, pc } => match op(function, *pc) {
                Op::OpenFrozen(_, _, items) => vec![items.len() as u64],
                _ => return Err(format!("{function} 第 {pc} 步不是冻结遍历")),
            },
            Datum::Array { function, pc, layout } => {
                let items = constant(function, *pc)?;
                let items = items.as_array().ok_or("数组字面量不是数组")?;
                let mut table = vec![items.len() as u64];
                for item in items { table.extend(words(layout, item)?); }
                table
            }
        })).collect()
    }
}

/// 值的会话字宽：记录按成员声明序相接，和型是分支编号加最宽载荷，标量、文本与数组句柄一字。
fn width(program: &Program, layout: &str) -> Lowered<usize> {
    match &program.config.layouts[layout] {
        Layout::Record(fields) => fields.values().try_fold(0, |sum, ty| Ok(sum + width(program, ty)?)),
        Layout::Sum(arms) => arms.values().try_fold(1, |size, ty| Ok(size.max(1 + width(program, ty)?))),
        Layout::Entity | Layout::RegistryId(_) | Layout::Bool | Layout::Text => Ok(1),
        Layout::Array(item) if holds(program, item, &mut BTreeSet::new()) => Ok(1),
        layout if Number::of(layout).is_some() => Ok(1),
        _ => Err(format!("没有固定字布局 {layout}")),
    }
}

/// 数组元素能否平铺成字；布局可以经数组递归。
fn holds(program: &Program, layout: &str, seen: &mut BTreeSet<String>) -> bool {
    if !seen.insert(layout.to_owned()) { return true; }
    match &program.config.layouts[layout] {
        Layout::Array(item) => holds(program, item, seen),
        shape @ (Layout::Record(_) | Layout::Sum(_)) => shape.member_types().into_iter().all(|ty| holds(program, ty, seen)),
        _ => width(program, layout).is_ok(),
    }
}

/// 字面量按会话布局平铺成字；整数按位宽截断，注册表条目和分支用会话编号，文本去重入静态句柄表。
/// 非空数组只能放进字表，地址由 `arrays` 持有；烘进代码时没有 `arrays`，报错。
fn words(program: &Program, ids: &RuntimeIds, layout: &str, value: &serde_json::Value, strings: &mut Vec<String>,
    mut arrays: Option<&mut ArrayConstants>) -> Lowered<Vec<u64>>
{
    Ok(match &program.config.layouts[layout] {
        Layout::Record(fields) => {
            let mut out = vec![];
            for (name, ty) in fields { out.extend(words(program, ids, ty, &value[name], strings, arrays.as_deref_mut())?); }
            out
        }
        Layout::Sum(arms) => {
            let (tag, value) = value.as_object().and_then(|fields| fields.iter().next()).ok_or("和型字面量无分支")?;
            let mut out = vec![u64::from(ids.variants.resolve(tag).ok_or("和型分支未编号")?)];
            out.extend(words(program, ids, &arms[tag], value, strings, arrays)?);
            out.resize(width(program, layout)?, 0);
            out
        }
        Layout::Array(item) => {
            let items = value.as_array().ok_or("数组字面量不是数组")?;
            if items.is_empty() { return Ok(vec![0]); }
            let arrays = arrays.ok_or("数组常量须经字表")?;
            let mut out = vec![];
            for value in items { out.extend(words(program, ids, item, value, strings, Some(&mut *arrays))?); }
            vec![arrays.add(items.len(), out)]
        }
        Layout::RegistryId(_) => vec![u64::from(ids.entries.resolve(value.as_str().ok_or("表项不是名字")?).ok_or("表项未编号")?)],
        Layout::Bool => vec![u64::from(value.as_bool().ok_or("字面量不是布尔")?)],
        Layout::Text => vec![intern(strings, value.as_str().ok_or("字面量不是文本")?.to_owned()) as u64],
        layout if Number::of(layout).is_some() => {
            let raw = value.as_u64().or_else(|| value.as_i64().map(|n| n as u64)).ok_or("字面量不是数字字")?;
            vec![match Number::of(layout).unwrap() {
                Number::Integer { bits, signed, .. } => super::canonical_word(bits, signed, raw),
                _ => raw,
            }]
        }
        _ => return Err("字面量没有固定字布局".into()),
    })
}

fn intern<T: PartialEq>(items: &mut Vec<T>, item: T) -> usize {
    items.iter().position(|old| *old == item).unwrap_or_else(|| {
        items.push(item);
        items.len() - 1
    })
}

/// 字槽表达式所属的局部数组名，如 `(local12 + 1)` 属于 `local12`。
fn root(expr: &str) -> String {
    let expr = expr.trim();
    if let Some(phi) = expr.strip_prefix("((uint64_t *)(uintptr_t)") {
        return phi.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    }
    expr.trim_start_matches('(').chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect()
}

fn int_type(bits: u8, signed: bool) -> String {
    format!("{}int{bits}_t", if signed { "" } else { "u" })
}

/// 数字字按语义位宽扩成 `__int128` 的精确值。
fn wide(number: Number, raw: &str) -> Lowered<String> {
    Ok(match number {
        Number::Integer { bits, signed, .. } => format!("((__int128)({}){raw})", int_type(bits, signed)),
        Number::Fix => format!("((__int128)(int64_t){raw})"),
        _ => return Err("浮点数尚未支持".into()),
    })
}

/// 浮点字槽展开为 `double`；`f32` 先解低 32 位再扩成 `double`，与 `exec/src/number.rs` 一致。
fn float_double(number: Number, raw: &str) -> String {
    match number {
        Number::F32 => format!("n6_f32_to_f64({raw})"),
        Number::F64 => format!("n6_u64_to_f64({raw})"),
        _ => unreachable!("非浮点数字"),
    }
}

/// 比较和取最值时的有序键表达式；定点数按有符号 64 位，浮点按 `f64::total_cmp` 键比较。
fn order_key(number: Number, raw: &str) -> String {
    match number {
        Number::Integer { bits, signed, .. } => format!("({}){raw}", int_type(bits, signed)),
        Number::Fix => format!("(int64_t){raw}"),
        Number::F32 => format!("n6_f64_order_key(n6_f64_to_u64(n6_f32_to_f64({raw})))"),
        Number::F64 => format!("n6_f64_order_key({raw})"),
    }
}

impl<'a> Emitter<'a> {
    fn optional_tags(&mut self) -> Lowered<[u32; 2]> {
        let tags = [self.ids.variants.resolve("some").ok_or("可选值缺 some")?,
            self.ids.variants.resolve("none").ok_or("可选值缺 none")?];
        self.image.optional_tags = Some(tags);
        Ok(tags)
    }

    fn fresh(&mut self, prefix: &str) -> String {
        self.serial += 1;
        format!("{prefix}{}", self.serial)
    }

    fn layout(&self, id: &str) -> &'a Layout {
        self.peeked.borrow_mut().insert(id.to_owned());
        &self.program.config.layouts[id]
    }

    fn width(&self, layout: &str) -> Lowered<usize> {
        self.consulted.borrow_mut().insert(layout.to_owned());
        if !self.handles && self.contains_array(layout) { return Err(format!("没有固定字布局 {layout}")); }
        width(self.program, layout)
    }

    fn words(&mut self, layout: &str, value: &serde_json::Value) -> Lowered<Vec<u64>> {
        self.consulted.borrow_mut().insert(layout.to_owned());
        words(self.program, self.ids, layout, value, self.strings, None)
    }

    /// 读表版的字表号；同一来源只占一张表。
    fn datum(&mut self, datum: Datum) -> usize {
        intern(&mut self.image.data, datum)
    }

    /// 读表版冻结行的字段路径落到定长值时，按运行时键从字表取出。
    fn table_row(&mut self, body: &mut String, key: &str, function: &str, pc: usize, path: &[String], layout: &str, output: &str) -> Lowered<()> {
        let width = self.width(layout)?;
        let table = self.datum(Datum::Rows { function: function.into(), pc, path: path.to_vec(), layout: layout.into() });
        copy(body, output, &format!("(entry->tables[{table}] + {key} * {width})"), width);
        Ok(())
    }

    fn field(&mut self, place: &WorldPlace, layout: &str) -> Lowered<String> {
        if !self.flat(layout) { return Err("区域平铺字段不能包含分支见证或文本".into()); }
        let width = self.width(layout)?;
        let field = intern(&mut self.image.fields, (place.kind, place.path.clone(), Some(width)));
        Ok(format!("entry->fields[{field}]"))
    }

    fn flat(&self, layout: &str) -> bool {
        match self.layout(layout) {
            Layout::Sum(_) | Layout::Text | Layout::Array(_) => false,
            Layout::Record(fields) => fields.values().all(|ty| self.flat(ty)),
            _ => self.width(layout).is_ok(),
        }
    }

    fn contains_text(&self, layout: &str) -> bool {
        match self.layout(layout) {
            Layout::Text => true,
            shape @ (Layout::Record(_) | Layout::Sum(_)) => shape.member_types().into_iter().any(|ty| self.contains_text(ty)),
            _ => false,
        }
    }

    fn component(&mut self, kind: Kind) -> Lowered<String> {
        let Kind::Component(id) = kind else { return Err("组件列需要组件编号".into()); };
        let index = intern(&mut self.image.components, id);
        Ok(format!("entry->components[{index}]"))
    }

    /// 在原读取位点把世界值按会话布局读成字槽：平铺区间一次读，文本走宿主句柄池，
    /// 定长和型只读活动分支，含和型或文本的记录逐字段读。实体字原样是逻辑出生号。
    fn read_world(&mut self, body: &mut String, place: &WorldPlace, layout: &str, dst: &str, site: usize, ordinal: u32) -> Lowered<()> {
        if self.flat(layout) {
            let width = self.width(layout)?;
            let field = self.field(place, layout)?;
            writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_read(ctx, {field}, n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
            copy(body, dst, "address", width);
            writeln!(body, "}}").unwrap();
            return Ok(());
        }
        match self.layout(layout).clone() {
            Layout::Text => {
                let path = intern(&mut self.image.paths, (place.kind, place.path.clone()));
                writeln!(body, "N6_HOST(15, {path}, {}, {}, 0, 0, {dst}, {site}, {ordinal});", place.entity, place.install).unwrap();
                Ok(())
            }
            Layout::Array(_) => {
                if let Kind::Resource(resource) = place.kind && let Ok(array) = self.array(resource, &place.path, layout) {
                    writeln!(body, "N6_STATUS(n6_load_array(ctx, call->heap, entry->arrays[{array}], {dst}), {site}, {ordinal});").unwrap();
                    return Ok(());
                }
                self.width(layout)?;
                self.host_place(body, 24, place, layout, dst, site, ordinal);
                Ok(())
            }
            Layout::Sum(arms) => {
                if !arms.values().all(|ty| self.flat(ty)) {
                    if !self.handles { return Err("区域和型载荷必须平铺".into()); }
                    self.width(layout)?;
                    self.host_place(body, 24, place, layout, dst, site, ordinal);
                    return Ok(());
                }
                let width = self.width(layout)?;
                let sum = intern(&mut self.image.sums, (place.kind, place.path.clone()));
                writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_read_sum(ctx, entry->sums[{sum}], n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
                writeln!(body, "{dst}[0] = address[0]; switch (address[0]) {{").unwrap();
                for (tag, arm) in &arms {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    let payload = self.width(arm)?;
                    writeln!(body, "case {tag}:").unwrap();
                    copy(body, &format!("({dst} + 1)"), "address + 1", payload);
                    for index in 1 + payload..width {
                        writeln!(body, "{dst}[{index}] = 0;").unwrap();
                    }
                    writeln!(body, "break;").unwrap();
                }
                writeln!(body, "default: __builtin_unreachable(); }} }}").unwrap();
                Ok(())
            }
            Layout::Record(fields) => {
                let mut offset = 0;
                for (name, ty) in &fields {
                    let mut child = place.clone();
                    child.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                    self.read_world(body, &child, ty, &format!("({dst} + {offset})"), site, ordinal)?;
                    offset += self.width(ty)?;
                }
                Ok(())
            }
            _ => Err("该世界值不能读成固定字".into()),
        }
    }

    /// 在原写入位点把字槽写回世界：平铺区间直写，文本按句柄经宿主写回，含文本的记录逐字段写。
    fn write_world(&mut self, body: &mut String, place: &WorldPlace, layout: &str, src: &str, site: usize, ordinal: u32) -> Lowered<()> {
        if self.flat(layout) {
            let width = self.width(layout)?;
            let field = self.field(place, layout)?;
            writeln!(body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_write(ctx, {field}, n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
            copy(body, "address", src, width);
            writeln!(body, "}}").unwrap();
            return Ok(());
        }
        match self.layout(layout).clone() {
            Layout::Text => {
                let path = intern(&mut self.image.paths, (place.kind, place.path.clone()));
                writeln!(body, "N6_HOST(16, {path}, {}, {}, 0, {src}[0], NULL, {site}, {ordinal});", place.entity, place.install).unwrap();
                Ok(())
            }
            Layout::Record(fields) => {
                let mut offset = 0;
                for (name, ty) in &fields {
                    let mut child = place.clone();
                    child.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                    self.write_world(body, &child, ty, &format!("({src} + {offset})"), site, ordinal)?;
                    offset += self.width(ty)?;
                }
                Ok(())
            }
            Layout::Array(item) if self.handles => {
                self.image.reads_arrays_only = false;
                self.width(layout)?;
                self.host_place(body, if self.flat(&item) { 30 } else { 25 }, place, layout, src, site, ordinal);
                Ok(())
            }
            Layout::Sum(_) if self.handles => {
                self.image.reads_arrays_only = false;
                self.width(layout)?;
                self.host_place(body, 25, place, layout, src, site, ordinal);
                Ok(())
            }
            _ => Err("该世界值不支持写入".into()),
        }
    }

    /// 经宿主整份读写一个世界位置；值按会话布局平铺在 `words`。
    fn host_place(&mut self, body: &mut String, operation: u32, place: &WorldPlace, layout: &str, words: &str, site: usize, ordinal: u32) {
        let index = intern(&mut self.image.array_ops, (place.kind, place.path.clone(), layout.to_owned()));
        writeln!(body, "N6_HOST({operation}, {index}, {}, {}, 0, 0, {words}, {site}, {ordinal});", place.entity, place.install).unwrap();
    }

    fn function(&mut self, out: &mut String, name: &str, mut slots: BTreeMap<String, Slot>, result: &str, site: Option<&Site>) -> Lowered<()> {
        if self.stack.iter().any(|(active, _)| active == name) { return Err("同步展开不支持递归".into()); }
        let region = self.program.regions.get(name).ok_or("没有被调执行形")?;
        if region.header.owner.is_some() || region.header.lower.is_some() { return Err("区域不支持织入边界".into()); }
        if !self.stack.is_empty() && !self.guarded { self.image.inlined.insert(name.into()); }
        if self.handles && self.facts(name).stale_case { return Err("局部和型的分支投影之后又写入该局部，尚未接分支见证".into()); }
        let caller = site.map(|site| faux_mid::ir::Caller {
            frame: self.stack.last().unwrap().1, site: site.clone(),
        });
        let id = faux_mid::ir::FrameId(self.image.frames.len() as u32);
        self.image.frames.push(faux_mid::ir::InlineFrame {
            region: name.into(), caller, layer: false, owner: None,
        });
        self.stack.push((name.into(), id));
        // 操作模式里的 name 常是字段或资源名，函数名另存。
        let function = name;
        let label = self.fresh("body");
        let mut declared = String::new();
        for (key, ty) in &region.header.slots {
            if let Ty::Value(layout) = ty && let Ok(width) = self.width(layout) {
                let value = self.fresh("value");
                writeln!(declared, "uint64_t {value}[{}];", width.max(1)).unwrap();
                slots.insert(key.clone(), Slot::Words(value));
            }
        }
        let labels = region.steps.iter().enumerate().map(|(pc, step)| (step.site.to_string(), pc)).collect::<BTreeMap<_, _>>();
        let target = |site: &str| format!("{label}_{}", labels[site]);
        let mut body = String::new();
        for (pc, step) in region.steps.iter().enumerate() {
            self.step(&mut body, &mut declared, &mut slots, function, pc, step, result, &target, &label)?;
        }
        self.stack.pop();
        // 不返回数组、也不经可写参数带出数组的函数，把帧内堆还到进入时的位置；换过块就留给外层归还。
        let mut release = String::new();
        let mut escapes = !self.handles || self.contains_array(&region.header.signature.result);
        for (_, ty) in &region.header.signature.params {
            if let Ty::Inout(layout) = ty { escapes |= self.contains_array(layout); }
        }
        if !escapes && body.contains("call->heap") {
            let mark = self.fresh("mark");
            declared.insert_str(0, &format!("uint64_t *const {mark} = call->heap->cur; const size_t {mark}_chunk = call->heap->chunk;\n"));
            release = format!("if (call->heap->chunk == {mark}_chunk) call->heap->cur = {mark};\n");
        }
        writeln!(out, "{{\n{declared}{body}{label}_end:;\n{release}}}").unwrap();
        Ok(())
    }

    /// 发射一个执行形步骤；原样桥接与旧路径共用同一套操作臂。
    fn step(&mut self, body: &mut String, declared: &mut String, slots: &mut BTreeMap<String, Slot>,
        function: &str, pc: usize, step: &Step, result: &str, target: &impl Fn(&str) -> String, label: &str) -> Lowered<()>
    {
        self.operation(body, declared, slots, function, pc, step, result, target, label)?;
        if !self.handles { return Ok(()); }
        use Op::*;
        let (Read(dst, _) | TakeLocal(dst, _) | Copy(dst, _) | Call(dst, ..) | ExternCall(dst, ..) | Builtin(dst, ..) | PackRecord(dst, _)
            | PackSum(dst, ..) | Events(dst, _) | ProbeIndex(dst, ..) | ProbeComponent(dst, ..)) = &step.op else { return Ok(()) };
        let Some(Slot::Words(words)) = slots.get(dst).cloned() else { return Ok(()) };
        let region = &self.program.regions[function];
        self.settle(body, function, dst, super::layout_id(super::slot_type(region, dst)), &words, false)
    }

    /// 在本步的第 `phase` 个位点计费。
    fn charge(&mut self, body: &mut String, site: &Site, phase: u32, force: u32) {
        let point = self.site_base + intern(&mut self.sites, phase_site(site, phase));
        writeln!(body, "N6_CHARGE({point}, {}, {force});", site.ordinal + phase).unwrap();
    }

    fn operation(&mut self, body: &mut String, declared: &mut String, slots: &mut BTreeMap<String, Slot>,
        function: &str, pc: usize, step: &Step, result: &str, target: &impl Fn(&str) -> String, label: &str) -> Lowered<()>
    {
        let region = self.program.regions.get(function).ok_or("没有被调执行形")?;
        let layout = |slot: &str| super::layout_id(super::slot_type(region, slot));
        let get = |slots: &BTreeMap<String, Slot>, key: &str| slots.get(key).cloned().ok_or_else(|| format!("操作引用未定义的槽 {key}"));
        let val = |slots: &BTreeMap<String, Slot>, key: &str| match get(slots, key)? {
            Slot::Words(value) => Ok(value),
            _ => Err(format!("操作需要固定值 {key}")),
        };
        {
            let site_base = self.site_base;
            let site = site_base + intern(&mut self.sites, step.site.clone());
            let ordinal = step.site.ordinal;
            let fault = |code: &str| format!("n3_region_v2_fault(ctx, {code}, {site}, {ordinal})");
            let phase = |phase| phase_site(&step.site, phase);
            let lost = format!("return {};", fault("N3_INVALID_LOCATION"));
            let nested = nests::Site { site, ordinal, lost: &lost };
            writeln!(body, "{label}_{pc}:;").unwrap();
            self.site = step.site.to_string();
            use Op::*;
            match &step.op {
                Mark => (),
                Charge(_) => self.charge(body, &step.site, 0, 1),
                Jump(to) => writeln!(body, "goto {};", target(to)).unwrap(),
                Back(to) => {
                    self.charge(body, &step.site, 0, 0);
                    writeln!(body, "goto {};", target(to)).unwrap();
                }
                Branch(test, yes, no) => writeln!(body, "if ({}[0]) goto {}; else goto {};", val(&slots, test)?, target(yes), target(no)).unwrap(),
                Return(src) => {
                    copy(body, result, &val(&slots, src)?, self.width(layout(src))?);
                    writeln!(body, "goto {label}_end;").unwrap();
                }
                Call(dst, callee, args) if self.enters(callee) => {
                    if optimized::reaches(self.program, callee, &self.image.target) || self.stack.iter().any(|(active, _)| active == callee) {
                        return Err(format!("递归调用 {callee} 不走区域内直接调用"));
                    }
                    self.charge(body, &step.site, 1, 0);
                    let index = self.image.call_slot(self.program, callee, Some((&phase(2), self.stack.last().unwrap().1)))?;
                    let input = self.fresh("call_args");
                    let mut total = 0;
                    let mut fill = String::new();
                    for (key, _) in &self.program.regions[callee].header.signature.params {
                        let source = args.get(key).ok_or("实参未齐")?;
                        let width = self.width(layout(source))?;
                        copy(&mut fill, &format!("({input} + {total})"), &val(&slots, source)?, width);
                        total += width;
                    }
                    writeln!(body, "{{ uint64_t {input}[{}];\n{fill}const N6Slot *slot = entry->slots + {index}; const N6Entry *target = slot->entry;", total.max(1)).unwrap();
                    writeln!(body, "N6Buffer nested_buffers[target->buffer_count ? target->buffer_count : 1]; memset(nested_buffers, 0, sizeof(nested_buffers));").unwrap();
                    writeln!(body, "N6Call nested = {{target, call->births, call->births_len, {input}, {}, nested_buffers, NULL, 0, 0, call->metered, call->depth + 1, call->heap}};", val(&slots, dst)?).unwrap();
                    writeln!(body, "if (target->queries) N6_HOST(21, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal});").unwrap();
                    writeln!(body, "uint32_t nested_status = slot->code(ctx, &nested); if (nested_status) return nested_status;").unwrap();
                    writeln!(body, "if (target->queries) N6_HOST(22, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); }}").unwrap();
                }
                Call(dst, callee, args) => {
                    let callee_region = self.program.regions.get(callee).ok_or("没有被调执行形")?;
                    let exclusive = callee_region.header.signature.params.iter().filter(|(_, ty)| matches!(ty, Ty::Inout(_)))
                        .map(|(key, ty)| Ok((get(&slots, args.get(key).ok_or("实参未齐")?)?, self.width(super::layout_id(ty)).unwrap_or(0))))
                        .collect::<Lowered<Vec<_>>>()?;
                    for (index, left) in exclusive.iter().enumerate() {
                        for right in &exclusive[..index] {
                            if let (Slot::Bound(_), Slot::Bound(other)) = (&left.0, &right.0) {
                                self.access(body, left.0.clone(), Action::Disjoint(other.clone()), "0", "NULL", "NULL", site, ordinal)?;
                                continue;
                            }
                            if self.handles && matches!((&left.0, &right.0), (Slot::Words(_) | Slot::Item(_), Slot::Words(_) | Slot::Item(_))) {
                                if let Some(test) = self.overlap_items((&left.0, left.1), (&right.0, right.1)) {
                                    writeln!(body, "if ({test}) return {};", fault("N6_OVERLAPPING")).unwrap();
                                }
                                continue;
                            }
                            writeln!(body, "{}", overlap(&left.0, &right.0, &self.image.arrays, &fault("N6_OVERLAPPING"))?).unwrap();
                        }
                    }
                    self.charge(body, &step.site, 1, 0);
                    let bindings = callee_region.header.signature.params.iter().map(|(key, ty)| {
                        let source = args.get(key).ok_or("实参未齐")?;
                        if matches!(ty, Ty::Value(_)) {
                            let temporary = self.fresh("param");
                            let width = self.width(layout(source))?;
                            writeln!(declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
                            copy(body, &temporary, &val(&slots, source)?, width);
                            if self.handles { self.settle(body, callee, key, layout(source), &temporary, true)?; }
                            Ok((key.clone(), Slot::Words(temporary)))
                        } else {
                            Ok((key.clone(), get(&slots, source)?))
                        }
                    }).collect::<Lowered<BTreeMap<_, _>>>()?;
                    if self.guarded {
                        let known = self.image.guards.len();
                        let index = match self.image.guards.iter().position(|(old, _)| !faux_vm::count::ENABLED && old == callee) {
                            Some(index) => index,
                            None => {
                                self.image.guards.push((callee.clone(), optimized::callee_fact(self.program, callee).ok_or("被调者没有 Callee 事实")?));
                                known
                            }
                        };
                        let mut patched = String::new();
                        let params = &callee_region.header.signature.params;
                        let lent = self.interpret(&mut patched, params, &bindings, index, &val(&slots, dst)?, nested).is_ok();
                        if lent {
                            if faux_vm::count::ENABLED { self.image.guard_sites.push((phase(2), self.stack.last().unwrap().1)); }
                            writeln!(body, "if (__builtin_expect(entry->guards[{index}] != 0, 0)) {{\n{patched}}} else {{").unwrap();
                        } else {
                            // 实参借不出去的调用不留检查：被调者没被改过就是这个版本的前提。
                            self.image.guards.truncate(known);
                            self.image.inlined.insert(callee.clone());
                        }
                        self.function(body, callee, bindings, &val(&slots, dst)?, Some(&phase(2)))?;
                        if lent { writeln!(body, "}}").unwrap(); }
                    } else {
                        self.function(body, callee, bindings, &val(&slots, dst)?, Some(&phase(2)))?;
                    }
                }
                Int(dst, _) if self.image.tabled => {
                    let table = self.datum(Datum::Constant { function: function.into(), pc, layout: "i32".into() });
                    writeln!(body, "{}[0] = entry->tables[{table}][0];", val(&slots, dst)?).unwrap();
                }
                Int(dst, number) => writeln!(body, "{}[0] = UINT64_C({});", val(&slots, dst)?, i64::from(*number) as u64).unwrap(),
                Const(dst, constant) if matches!(self.layout(layout(dst)), Layout::Map(..)) => {
                    if !constant.as_object().is_some_and(|items| items.is_empty()) { return Err("表字面量必须为空".into()); }
                    slots.insert(dst.clone(), Slot::MapValue(None));
                }
                Const(dst, constant) => {
                    // 常量按会话布局平铺；定长值烘成立即数（读表版取字表），动态数组直接建帧内缓冲。
                    if self.width(layout(dst)).is_ok() {
                        let baked = if self.image.tabled { None } else { match self.words(layout(dst), constant) {
                            Ok(words) => Some(words),
                            Err(_) if self.contains_array(layout(dst)) => None,
                            Err(error) => return Err(error),
                        } };
                        if baked.is_none() {
                            let table = self.datum(Datum::Constant { function: function.into(), pc, layout: layout(dst).into() });
                            let width = self.width(layout(dst))?;
                            copy(body, &val(&slots, dst)?, &format!("entry->tables[{table}]"), width);
                        } else {
                            assign(body, &val(&slots, dst)?, baked.unwrap());
                        }
                    } else {
                        let target = self.buffer(layout(dst))?;
                        let Layout::Array(element) = self.layout(layout(dst)).clone() else { unreachable!() };
                        let items = constant.as_array().ok_or("数组常量不是数组")?;
                        writeln!(body, "N6_RESERVE({target}, {}, {site}, {ordinal});", items.len()).unwrap();
                        let width = self.image.buffers[target];
                        if self.image.tabled {
                            // 元素个数属于读表形状，不会变；元素值可被补丁改，按会话程序填表。
                            let table = self.datum(Datum::Array { function: function.into(), pc, layout: element.clone() });
                            copy(body, &format!("call->buffers[{target}].words"), &format!("(entry->tables[{table}] + 1)"), items.len() * width);
                        } else {
                            for (index, item) in items.iter().enumerate() {
                                let encoded = self.words(&element, item)?;
                                assign(body, &format!("(call->buffers[{target}].words + {})", index * width), encoded);
                            }
                        }
                        writeln!(body, "call->buffers[{target}].len = {};", items.len()).unwrap();
                        slots.insert(dst.clone(), Slot::Buffer(target));
                    }
                }
                Copy(dst, src) => copy(body, &val(&slots, dst)?, &val(&slots, src)?, self.width(layout(dst))?),
                Local(dst, src) | ReadOnlyLocal(dst, src) => {
                    let place = match get(&slots, src)? {
                        Slot::Words(source) => {
                            let temporary = self.fresh("local");
                            let width = self.width(layout(src))?;
                            writeln!(declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
                            copy(body, &temporary, &source, width);
                            Slot::Words(temporary)
                        }
                        table @ (Slot::Table(..) | Slot::TableRef { .. }) => table,
                        Slot::Buffer(source) => {
                            let target = self.buffer(layout(src))?;
                            writeln!(body, "N6_COPY_BUFFER({target}, {source}, {}, {site}, {ordinal});", self.image.buffers[target]).unwrap();
                            Slot::Buffer(target)
                        }
                        Slot::MapValue(value) => {
                            self.consulted.borrow_mut().insert(layout(src).into());
                            self.access(body, Slot::MapValue(value), Action::Local(layout(src).into(), value),
                                "0", "NULL", "NULL", site, ordinal)?
                        }
                        _ => return Err("局部初始化需要固定值或冻结表行".into()),
                    };
                    slots.insert(dst.clone(), place);
                }
                BorrowRead(dst, src) => { slots.insert(dst.clone(), get(&slots, src)?); }
                Spawn(dst) => {
                    self.charge(body, &step.site, 0, 0);
                    let spawned = site_base + intern(&mut self.sites, phase(1));
                    writeln!(body, "N6_HOST(8, 0, 0, 0, 0, 0, {}, {spawned}, {});", val(&slots, dst)?, ordinal + 1).unwrap();
                }
                Attach(entity, key, src) => {
                    let id = self.ids.components.resolve(key).ok_or("组件未编号")?;
                    self.width(layout(src))?;
                    let install = intern(&mut self.image.installs, (id, key.clone(), layout(src).to_owned()));
                    writeln!(body, "N6_HOST(9, {install}, {}[0], 0, 0, 0, {}, {site}, {ordinal});", val(&slots, entity)?, val(&slots, src)?).unwrap();
                }
                Resource(dst, name) => {
                    let place = Slot::World(WorldPlace { kind: Kind::Resource(self.ids.resources.resolve(name).ok_or("资源未编号")?), path: vec![], entity: "0".into(), install: "1".into() });
                    slots.insert(dst.clone(), place);
                }
                EntityComponent(dst, src, kind, _) => {
                    let kind = Kind::Component(self.ids.components.resolve(kind).ok_or("组件未编号")?);
                    let entity = self.fresh("born");
                    let install = self.fresh("stamp");
                    let column = self.component(kind)?;
                    writeln!(declared, "uint64_t {entity}, {install};").unwrap();
                    writeln!(body, "{entity} = n6_row(call, {}[0]); {install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));\nif (!{install}) return {};", val(&slots, src)?, fault("N3_INVALID_LOCATION")).unwrap();
                    slots.insert(dst.clone(), Slot::World(WorldPlace { kind, path: vec![], entity, install }));
                }
                ProbeComponent(dst, src, name) => {
                    let id = self.ids.components.resolve(name).ok_or("组件未编号")?;
                    let kind = Kind::Component(id);
                    let Layout::Sum(arms) = self.layout(layout(dst)) else { return Err("组件探测结果不是可选值".into()); };
                    let some = arms.get("some").ok_or("组件探测结果缺 some")?.clone();
                    let [some_tag, none_tag] = self.optional_tags()?;
                    let entity = self.fresh("born");
                    let install = self.fresh("stamp");
                    let column = self.component(kind)?;
                    let output = val(&slots, dst)?;
                    writeln!(declared, "uint64_t {entity}, {install};").unwrap();
                    writeln!(body, "{entity} = n6_row(call, {}[0]); {install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));", val(&slots, src)?).unwrap();
                    writeln!(body, "if (!{install}) {{ {output}[0] = {none_tag}; }} else {{ {output}[0] = {some_tag};").unwrap();
                    let place = WorldPlace { kind, path: vec![], entity, install };
                    self.read_world(body, &place, &some, &format!("({output} + 1)"), site, ordinal)?;
                    writeln!(body, "}}").unwrap();
                }
                Field(dst, base, name) => {
                    let place = match get(&slots, base)? {
                        Slot::World(mut place) => {
                            let array = matches!(self.layout(layout(dst)), Layout::FixedArray(..) | Layout::Array(_));
                            let array = array && !(self.handles && !place.path.is_empty());
                            let root_level = place.path.is_empty();
                            if root_level {
                                if let Kind::Component(_) = place.kind {
                                    let column = self.component(place.kind)?;
                                    writeln!(body, "if (n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {})) != {}) return {};", place.entity, place.install, fault("N3_INVALID_LOCATION")).unwrap();
                                }
                            } else {
                                if array { return Err("嵌套数组尚无区域计划".into()); }
                                if self.flat(layout(base)) {
                                    let parent = self.field(&place, layout(base))?;
                                    writeln!(body, "N6_CHECK(n3_region_v2_checked(ctx, {parent}, n3_region_v2_entity(ctx, {}), {}, &slot_index), {site}, {ordinal});", place.entity, place.install).unwrap();
                                } else if let Kind::Component(_) = place.kind {
                                    let column = self.component(place.kind)?;
                                    writeln!(body, "if (n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {})) != {}) return {};", place.entity, place.install, fault("N3_INVALID_LOCATION")).unwrap();
                                }
                            }
                            place.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                            if array && root_level && let Kind::Resource(resource) = place.kind
                                && let Ok(array) = self.array(resource, &place.path, layout(dst))
                            {
                                writeln!(body, "if (n3_region_v2_check_array_root(ctx, entry->arrays[{array}])) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            }
                            Slot::World(place)
                        }
                        place @ Slot::Bound(_) => {
                            let field = self.ids.fields.resolve(name).ok_or("字段未编号")?;
                            self.access(body, place, Action::Field(field), "0", "NULL", "NULL", site, ordinal)?
                        }
                        Slot::Nest(nest) => Slot::Nest(self.nest_field(body, nest, name, nested)?),
                        Slot::Words(base_words) => Slot::Words(format!("({base_words} + {})", self.offset(layout(base), name)?)),
                        Slot::Element(array, element) if self.handles => {
                            writeln!(body, "if (n3_region_v2_check_array_element(ctx, entry->arrays[{array}], {element})) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            Slot::ElementField(array, element, self.offset(layout(base), name)?, vec![self.ids.fields.resolve(name).ok_or("字段未编号")?])
                        }
                        Slot::ElementField(array, element, offset, mut path) => {
                            path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                            writeln!(body, "if (n3_region_v2_check_array_element(ctx, entry->arrays[{array}], {element})) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            Slot::ElementField(array, element, offset + self.offset(layout(base), name)?, path)
                        }
                        Slot::Item(mut item) => {
                            self.address(body, &Slot::Item(item.clone()), false, &lost)?;
                            item.offset += self.offset(layout(base), name)?;
                            Slot::Item(item)
                        }
                        Slot::Table(key, rows) => {
                            let rows = rows.iter().map(|(case, row)| (*case, row[name].clone())).collect::<Vec<_>>();
                            if self.width(layout(dst)).is_ok() {
                                let output = self.fresh("table_field");
                                writeln!(declared, "uint64_t {output}[{}];", self.width(layout(dst))?.max(1)).unwrap();
                                self.select(body, &key, &rows, layout(dst), &output)?;
                                Slot::Words(output)
                            } else {
                                Slot::Table(key, rows)
                            }
                        }
                        Slot::TableRef { key, function, pc, mut path } => {
                            path.push(name.clone());
                            if self.width(layout(dst)).is_ok() {
                                let output = self.fresh("table_field");
                                writeln!(declared, "uint64_t {output}[{}];", self.width(layout(dst))?.max(1)).unwrap();
                                self.table_row(body, &key, &function, pc, &path, layout(dst), &output)?;
                                Slot::Words(output)
                            } else {
                                Slot::TableRef { key, function, pc, path }
                            }
                        }
                        _ => return Err("不支持该父位置的字段投影".into()),
                    };
                    slots.insert(dst.clone(), place);
                }
                Index(dst, base, index) if matches!(get(slots, base)?, Slot::Bound(_)) => {
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(slots, index)?))?;
                    let exact = self.fresh("index");
                    writeln!(body, "const __int128 {exact} = {at}; if ({exact} < INT32_MIN || {exact} > INT32_MAX) return {};", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    let item = self.access(body, get(slots, base)?, Action::Index, &format!("(uint64_t){exact}"), "NULL", "NULL", site, ordinal)?;
                    slots.insert(dst.clone(), item);
                }
                Index(dst, base, index) if self.nest(&get(&slots, base)?, layout(base)).is_some() => {
                    let nest = self.nest(&get(&slots, base)?, layout(base)).unwrap();
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    let exact = self.fresh("index");
                    writeln!(body, "const __int128 {exact} = {at}; if ({exact} < INT32_MIN || {exact} > INT32_MAX) return {};", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    let item = self.nest_index(body, declared, &nest, &exact, &format!("return {};", fault("N6_OUT_OF_BOUNDS")), nested);
                    slots.insert(dst.clone(), Slot::Nest(item));
                }
                Index(dst, base, index) => {
                    let place = match get(&slots, base)? {
                        Slot::World(place) => place,
                        Slot::Buffer(buffer) => {
                            let at = self.fresh("at");
                            let epoch = self.fresh("epoch");
                            writeln!(declared, "int64_t {at}; uint64_t {epoch};").unwrap();
                            let wide = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                            // 局部数组的父位置总是活的；先收成 i32，再查界，两处都报 OutOfBounds。
                            writeln!(body, "{{ __int128 at = {wide}; if (at < INT32_MIN || at > INT32_MAX || at < 0 || (uint64_t)at >= call->buffers[{buffer}].len) return {}; {at} = (int64_t)at; {epoch} = buf_epoch[{buffer}]; }}", fault("N6_OUT_OF_BOUNDS")).unwrap();
                            slots.insert(dst.clone(), Slot::BufferElement(buffer, at, epoch));
                            return Ok(());
                        }
                        holder @ (Slot::Words(_) | Slot::Item(_)) if self.handles => {
                            let element = self.element(layout(base))?;
                            let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                            let exact = self.fresh("index");
                            // 与参考实现同序：先把下标收成 i32，再验父位置，最后查界。
                            writeln!(body, "const __int128 {exact} = {at}; if ({exact} < INT32_MIN || {exact} > INT32_MAX) return {};", fault("N6_OUT_OF_BOUNDS")).unwrap();
                            let outside = format!("return {};", fault("N6_OUT_OF_BOUNDS"));
                            let item = self.project(body, declared, &holder, &element, &exact, &outside, &lost)?;
                            slots.insert(dst.clone(), item);
                            return Ok(());
                        }
                        _ => return Err("区域下标仅支持世界数组和帧内数组".into()),
                    };
                    let Kind::Resource(resource) = place.kind else { return Err("区域下标仅支持资源数组".into()); };
                    let array = self.array(resource, &place.path, layout(base))?;
                    let element = self.fresh("element");
                    writeln!(declared, "N3RegionElementV2 {element};").unwrap();
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    // 与参考实现同序：先把下标收成 i32，再验父位置，最后查界。
                    writeln!(body, "{{ __int128 at = {at}; if (at < INT32_MIN || at > INT32_MAX) return {};", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    writeln!(body, "if (n3_region_v2_check_array_parent(ctx, entry->arrays[{array}])) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    writeln!(body, "if (at < 0 || n3_region_v2_array_index(ctx, entry->arrays[{array}], (int32_t)at, &{element})) return {}; }}", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    slots.insert(dst.clone(), Slot::Element(array, element));
                }
                Case(dst, base, tag) if matches!(get(&slots, base)?, Slot::Item(_)) => {
                    let Slot::Item(mut item) = get(&slots, base)? else { unreachable!() };
                    let words = self.address(body, &Slot::Item(item.clone()), false, &lost)?;
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "if ({words}[0] != {tag}) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    item.offset += 1;
                    slots.insert(dst.clone(), Slot::Item(item));
                }
                Case(dst, base, tag) => {
                    let base = val(&slots, base)?;
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "if ({base}[0] != {tag}) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    slots.insert(dst.clone(), Slot::Words(format!("({base} + 1)")));
                }
                IsCase(dst, src, tag) => {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "{}[0] = {}[0] == {tag};", val(&slots, dst)?, val(&slots, src)?).unwrap();
                }
                Read(dst, src) if self.handles && matches!(get(&slots, src)?, Slot::Words(_) | Slot::Item(_)) => {
                    let source = get(&slots, src)?;
                    let words = self.address(body, &source, false, &lost)?;
                    let output = val(&slots, dst)?;
                    copy(body, &output, &words, self.width(layout(src))?);
                    // 位置还留着原来那份；局部从此不再用到时，读就是取走。
                    if self.contains_array(layout(src)) && !(matches!(source, Slot::Words(_)) && self.last_read(function, pc, src)) {
                        self.share(body, layout(src), &output)?;
                    }
                }
                Read(dst, src) | TakeLocal(dst, src) if matches!(self.layout(layout(dst)), Layout::Map(..)) => {
                    let Slot::Bound(access::Source::Bound(id)) = self.access(body, get(slots, src)?, Action::Snapshot, "0", "NULL", "NULL", site, ordinal)? else { unreachable!() };
                    slots.insert(dst.clone(), Slot::MapValue(Some(id)));
                }
                TakeLocal(dst, src) => {
                    let Slot::Words(words) = get(&slots, src)? else { return Err("只能取走局部值".into()) };
                    copy(body, &val(&slots, dst)?, &words, self.width(layout(src))?);
                }
                Read(dst, src) => {
                    match get(&slots, src)? {
                        Slot::Buffer(source) => {
                            let target = self.buffer(layout(src))?;
                            writeln!(body, "N6_COPY_BUFFER({target}, {source}, {}, {site}, {ordinal});", self.image.buffers[target]).unwrap();
                            slots.insert(dst.clone(), Slot::Buffer(target));
                            return Ok(());
                        }
                        // 冻结表行是常量；读成非定长值时直接沿用同一行，字段投影仍按键分派。
                        table @ (Slot::Table(..) | Slot::TableRef { .. }) if self.width(layout(src)).is_err() => {
                            slots.insert(dst.clone(), table);
                            return Ok(());
                        }
                        _ => (),
                    }
                    let dst = val(&slots, dst)?;
                    let width = self.width(layout(src))?;
                    match get(&slots, src)? {
                        Slot::Words(src) => copy(body, &dst, &src, width),
                        place @ Slot::Bound(_) => {
                            self.access(body, place, Action::Read(layout(src).into()), "0", "NULL", &dst, site, ordinal)?;
                        }
                        Slot::World(place) => self.read_world(body, &place, layout(src), &dst, site, ordinal)?,
                        Slot::Nest(nest) => self.nest_read(body, &nest, layout(src), &dst, nested)?,
                        Slot::Table(key, rows) => self.select(body, &key, &rows, layout(src), &dst)?,
                        Slot::TableRef { key, function, pc, path } => self.table_row(body, &key, &function, pc, &path, layout(src), &dst)?,
                        Slot::Element(array, element) => {
                            writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_array_read(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                            copy(body, &dst, "address", width);
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::ElementField(array, element, offset, _) => {
                            writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_array_read(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                            copy(body, &dst, &format!("(address + {offset})"), width);
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::BufferElement(buffer, at, epoch) => {
                            writeln!(body, "if (buf_epoch[{buffer}] != {epoch} || (uint64_t){at} >= call->buffers[{buffer}].len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            copy(body, &dst, &format!("(call->buffers[{buffer}].words + {at} * {width})"), width);
                        }
                        _ => return Err("该位置不能读成固定值".into()),
                    }
                }
                Write(dst, src) if matches!(self.layout(layout(dst)), Layout::Map(..)) => {
                    let Slot::MapValue(value) = get(slots, src)? else { return Err("表赋值缺少值".into()) };
                    self.access(body, get(slots, dst)?, Action::Replace(value), "0", "NULL", "NULL", site, ordinal)?;
                }
                Write(dst, src) => {
                    let src_value = val(&slots, src)?;
                    let width = self.width(layout(src))?;
                    match get(&slots, dst)? {
                        place @ Slot::Bound(_) => {
                            self.access(body, place, Action::Write(layout(dst).into()), "0", &src_value, "NULL", site, ordinal)?;
                        }
                        Slot::World(place) => self.write_world(body, &place, layout(dst), &src_value, site, ordinal)?,
                        Slot::Nest(nest) => self.nest_write(body, &nest, layout(dst), &src_value, nested)?,
                        Slot::Element(array, element) => {
                            self.image.reads_arrays_only = false;
                            writeln!(body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_array_write(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                            copy(body, "address", &src_value, width);
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::Words(local) => {
                            copy(body, &local, &src_value, width);
                            if self.handles { self.renew(body, layout(dst), &local)?; }
                        }
                        Slot::ElementField(array, element, offset, _) => {
                            self.image.reads_arrays_only = false;
                            writeln!(body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_array_write(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                            copy(body, &format!("(address + {offset})"), &src_value, width);
                            writeln!(body, "}}").unwrap();
                        }
                        slot @ Slot::Item(_) => {
                            writeln!(body, "{{").unwrap();
                            let words = self.address(body, &slot, true, &lost)?;
                            copy(body, &words, &src_value, width);
                            self.renew(body, layout(dst), &words)?;
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::BufferElement(buffer, at, epoch) => {
                            writeln!(body, "if (buf_epoch[{buffer}] != {epoch} || (uint64_t){at} >= call->buffers[{buffer}].len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            copy(body, &format!("(call->buffers[{buffer}].words + {at} * {width})"), &src_value, width);
                        }
                        _ => return Err("该位置不支持写入".into()),
                    }
                }
                IntegerRepr(dst, src) => { slots.insert(dst.clone(), get(&slots, src)?); }
                PackRecord(dst, fields) => {
                    let dst_value = val(&slots, dst)?;
                    for (key, src) in fields {
                        let ptr = format!("({dst_value} + {})", self.offset(layout(dst), key)?);
                        copy(body, &ptr, &val(&slots, src)?, self.width(layout(src))?);
                    }
                }
                PackSum(dst, tag, src) => {
                    let dst_value = val(&slots, dst)?;
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "{dst_value}[0] = {tag};").unwrap();
                    copy(body, &format!("({dst_value} + 1)"), &val(&slots, src)?, self.width(layout(src))?);
                }
                Equal(dst, left, right, not) => {
                    let (left_val, right_val, dst_val) = (val(&slots, left)?, val(&slots, right)?, val(&slots, dst)?);
                    if self.contains_text(layout(left)) || self.contains_array(layout(left)) {
                        let eq = self.fresh("eq");
                        writeln!(body, "{{ uint64_t {eq} = 0;").unwrap();
                        self.emit_equals(body, layout(left), &left_val, &right_val, &eq, site, ordinal)?;
                        writeln!(body, "{dst_val}[0] = {}({eq}); }}", if *not { "!" } else { "" }).unwrap();
                    } else {
                        let equals = self.equals(layout(left), &left_val, &right_val)?;
                        writeln!(body, "{dst_val}[0] = {}({equals});", if *not { "!" } else { "" }).unwrap();
                    }
                }
                RegistryLookup(dst, src, rows) => {
                    let key = self.fresh("key");
                    let input = val(&slots, src)?;
                    writeln!(declared, "uint64_t {key};").unwrap();
                    writeln!(body, "{key} = {input}[0];").unwrap();
                    if self.image.tabled || self.handles && self.contains_array(layout(dst)) {
                        slots.insert(dst.clone(), Slot::TableRef { key, function: function.into(), pc, path: vec![] });
                        return Ok(());
                    }
                    let rows = rows.iter().map(|(entry, row)| Ok((u64::from(self.ids.entries.resolve(entry).ok_or("冻结表项未编号")?), row.clone())))
                        .collect::<Lowered<Vec<_>>>()?;
                    slots.insert(dst.clone(), Slot::Table(key, rows));
                }
                OpenFrozen(dst, item, items) => {
                    let position = self.fresh("frozen");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    let cursor = if self.image.tabled || self.handles && self.contains_array(item) { Slot::FrozenRef(position, function.into(), pc) } else { Slot::Frozen(position, items.clone()) };
                    slots.insert(dst.clone(), cursor);
                }
                AdvanceFrozen(cursor, dst, end) => {
                    let (position, items) = match get(&slots, cursor)? {
                        Slot::Frozen(position, items) => (position, items),
                        Slot::FrozenRef(position, origin, opened) => {
                            let count = self.datum(Datum::Count { function: origin.clone(), pc: opened });
                            writeln!(body, "if ({position} >= entry->tables[{count}][0]) goto {};", target(end)).unwrap();
                            if let Some(dst) = dst {
                                if let Ok(Slot::Words(output)) = get(&slots, dst) {
                                    self.table_row(body, &position, &origin, opened, &[], layout(dst), &output)?;
                                } else {
                                    let key = self.fresh("item");
                                    writeln!(declared, "uint64_t {key};").unwrap();
                                    writeln!(body, "{key} = {position};").unwrap();
                            slots.insert(dst.clone(), Slot::TableRef { key, function: origin.clone(), pc: opened, path: vec![] });
                                }
                            }
                            writeln!(body, "{position} += 1;").unwrap();
                            return Ok(());
                        }
                        _ => return Err("冻结表推进需要冻结游标".into()),
                    };
                    writeln!(body, "if ({position} >= {}) goto {};", items.len(), target(end)).unwrap();
                    if let Some(dst) = dst {
                        let rows = items.iter().enumerate().map(|(index, item)| (index as u64, item.clone())).collect::<Vec<_>>();
                        if let Ok(Slot::Words(output)) = get(&slots, dst) {
                            self.select(body, &position, &rows, layout(dst), &output)?;
                        } else {
                            let key = self.fresh("item");
                            writeln!(declared, "uint64_t {key};").unwrap();
                            writeln!(body, "{key} = {position};").unwrap();
                            slots.insert(dst.clone(), Slot::Table(key, rows));
                        }
                    }
                    writeln!(body, "{position} += 1;").unwrap();
                }
                OpenInputs(dst, layout) => {
                    // 事件字按帧留存，活得比帧内堆久。
                    if self.contains_array(layout) { return Err("输入事件含动态数组".into()); }
                    // 本帧事件表由宿主在进入入口前放好，区域代码只读位置与项数。
                    // 一个入口只承载一种事件布局；遍历第二种时退回旧路径，免得两个游标读同一张表。
                    if self.image.inputs.as_ref().is_some_and(|known| known != layout) {
                        return Err("区域入口只能遍历一种输入布局".into());
                    }
                    self.image.inputs = Some(layout.clone());
                    let position = self.fresh("input");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::Input(position));
                }
                AdvanceInput(cursor, dst, end) => {
                    let Slot::Input(position) = get(&slots, cursor)? else { return Err("输入推进需要输入游标".into()); };
                    writeln!(body, "if ({position} >= call->inputs_len) goto {};", target(end)).unwrap();
                    if let Some(dst) = dst {
                        let output = self.fresh("event");
                        let width = self.width(layout(dst))?;
                        // 事件的字宽须与入口平铺时的单项字宽一致，否则取到的字会错位。
                        if self.image.inputs.as_ref().is_some_and(|layout| self.width(layout).ok() != Some(width)) {
                            return Err("输入游标目标布局与事件布局不符".into());
                        }
                        writeln!(declared, "uint64_t {output}[{}];", width.max(1)).unwrap();
                        // 事件按会话布局平铺在 `call->inputs` 里，逐项按本入口布局取字。
                        writeln!(body, "memmove({output}, call->inputs + {position} * call->inputs_item, {width} * sizeof(uint64_t));").unwrap();
                        slots.insert(dst.clone(), Slot::Words(output));
                    }
                    writeln!(body, "{position} += 1;").unwrap();
                }
                OpenQuery(dst, terms, pairs) => {
                    let mut query = faux_runtime::Query::default();
                    for (key, access) in terms {
                        let id = self.ids.components.resolve(key).ok_or("查询组件未编号")?;
                        match access {
                            QueryAccess::Read | QueryAccess::Write => query.required.push(id),
                            QueryAccess::Without => query.without.push(id),
                            QueryAccess::Optional => return Err("区域查询尚不支持可选项".into()),
                        }
                    }
                    let index = self.image.queries.len();
                    self.image.queries.push(query);
                    if *pairs {
                        writeln!(body, "N6_HOST(6, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal});").unwrap();
                    } else {
                        writeln!(body, "N6_HOST(1, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index};").unwrap();
                    }
                    slots.insert(dst.clone(), Slot::Cursor(index));
                }
                AdvanceQuery(cursor, bindings, end) => {
                    let Slot::Cursor(index) = get(&slots, cursor)? else { return Err("推进操作需要已冻结游标".into()); };
                    let Ty::QueryCursor(terms, pairs) = super::slot_type(region, cursor) else { return Err("查询游标类型不符".into()); };
                    let rows = if *pairs {
                        let pair = self.fresh("pair");
                        writeln!(declared, "uint64_t {pair}[3];").unwrap();
                        writeln!(body, "N6_HOST(7, {index}, 0, 0, 0, 0, {pair}, {site}, {ordinal}); if (!{pair}[0]) goto {};", target(end)).unwrap();
                        vec![format!("{pair}[1]"), format!("{pair}[2]")]
                    } else {
                        writeln!(body, "if (active != {index}) {{ N6_HOST(2, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index}; }}").unwrap();
                        let row = self.fresh("row");
                        writeln!(declared, "uint64_t {row};").unwrap();
                        writeln!(body, "{row} = n6_advance(ctx); if (!{row}) goto {};", target(end)).unwrap();
                        vec![row]
                    };
                    let mut bindings = bindings.iter();
                    for row in rows {
                        let entity = self.fresh("born");
                        writeln!(declared, "uint64_t {entity};").unwrap();
                        writeln!(body, "{entity} = {row};").unwrap();
                        if let Some(dst) = bindings.next().ok_or("查询绑定不齐")? {
                            writeln!(body, "{}[0] = n6_logical(call, {entity});", val(&slots, dst)?).unwrap();
                        }
                        for (key, access) in terms {
                            if matches!(access, QueryAccess::Without) { continue; }
                            let dst = bindings.next().ok_or("查询绑定不齐")?;
                            let kind = Kind::Component(self.ids.components.resolve(key).ok_or("查询组件未编号")?);
                            let column = self.component(kind)?;
                            let install = self.fresh("stamp");
                            writeln!(declared, "uint64_t {install};").unwrap();
                            // 到达时已按冻结安装号复核，当前安装号即候选安装号。
                            writeln!(body, "{install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));").unwrap();
                            if let Some(dst) = dst {
                                slots.insert(dst.clone(), Slot::World(WorldPlace { kind, path: vec![], entity: entity.clone(), install }));
                            }
                        }
                    }
                }
                OpenEntities(dst, keys) => {
                    let required = keys.iter().map(|key| self.ids.components.resolve(key).ok_or_else(|| format!("查询组件未编号 {key}"))).collect::<Lowered<Vec<_>>>()?;
                    let index = self.image.queries.len();
                    self.image.queries.push(faux_runtime::Query { required, ..Default::default() });
                    writeln!(body, "N6_HOST(1, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index};").unwrap();
                    slots.insert(dst.clone(), Slot::Cursor(index));
                }
                AdvanceEntity(dst, cursor) => {
                    let Slot::Cursor(index) = get(&slots, cursor)? else { return Err("推进操作需要已冻结游标".into()); };
                    let dst_value = val(&slots, dst)?;
                    let [some, none] = self.optional_tags()?;
                    writeln!(body, "if (active != {index}) {{ N6_HOST(2, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index}; }}").unwrap();
                    writeln!(body, "{{ uint64_t row = n6_advance(ctx); {dst_value}[0] = row ? {some} : {none}; {dst_value}[1] = row ? n6_logical(call, row) : 0; }}").unwrap();
                }
                Destroy(src) => writeln!(body, "N6_HOST(3, 0, {}[0], 0, 0, 0, NULL, {site}, {ordinal});", val(&slots, src)?).unwrap(),
                Open(dst, component) => {
                    let id = self.ids.components.resolve(component).ok_or("游标组件未编号")?;
                    let index = self.image.queries.len();
                    self.image.queries.push(faux_runtime::Query { required: vec![id], ..Default::default() });
                    writeln!(body, "N6_HOST(1, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index};").unwrap();
                    slots.insert(dst.clone(), Slot::Cursor(index));
                }
                Row(dst, cursor, end) => {
                    let Slot::Cursor(index) = get(&slots, cursor)? else { return Err("取行需要组件游标".into()) };
                    let Ty::Cursor(component) = super::slot_type(region, cursor) else { return Err("取行游标类型不符".into()) };
                    let id = self.ids.components.resolve(component).ok_or("游标组件未编号")?;
                    let column = self.component(Kind::Component(id))?;
                    let row = self.fresh("row");
                    let install = self.fresh("stamp");
                    writeln!(declared, "uint64_t {row}, {install};").unwrap();
                    writeln!(body, "if (active != {index}) {{ N6_HOST(2, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index}; }}").unwrap();
                    writeln!(body, "{row} = n6_advance(ctx); if (!{row}) goto {};", target(end)).unwrap();
                    writeln!(body, "{install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {row}));").unwrap();
                    slots.insert(dst.clone(), Slot::World(WorldPlace { kind: Kind::Component(id), path: vec![], entity: row, install }));
                }
                ProbeComponentPlace(dst, entity, component, _, end) => {
                    let id = self.ids.components.resolve(component).ok_or("探测组件未编号")?;
                    let column = self.component(Kind::Component(id))?;
                    let row = self.fresh("born");
                    let install = self.fresh("stamp");
                    writeln!(declared, "uint64_t {row}, {install};").unwrap();
                    writeln!(body, "{row} = n6_row(call, {}[0]); {install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {row})); if (!{install}) goto {};", val(&slots, entity)?, target(end)).unwrap();
                    slots.insert(dst.clone(), Slot::World(WorldPlace { kind: Kind::Component(id), path: vec![], entity: row, install }));
                }
                ProbePlace(dst, base, projection, end) => {
                    let source = get(&slots, base)?;
                    let output = match (source.clone(), projection) {
                        (Slot::Item(mut item), PlaceProjection::Identity | PlaceProjection::Field(_) | PlaceProjection::Case(_)) => {
                            let escape = format!("goto {};", target(end));
                            let words = self.address(body, &Slot::Item(item.clone()), false, &escape)?;
                            match projection {
                                PlaceProjection::Field(name) => item.offset += self.offset(layout(base), name)?,
                                PlaceProjection::Case(tag) => {
                                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                                    writeln!(body, "if ({words}[0] != {tag}) {escape}").unwrap();
                                    item.offset += 1;
                                }
                                _ => {}
                            }
                            Slot::Item(item)
                        }
                        (holder @ (Slot::Words(_) | Slot::Item(_)), PlaceProjection::Index(key)) if self.handles => {
                            let element = self.element(layout(base))?;
                            let at = wide(self.number(layout(key))?, &format!("{}[0]", val(&slots, key)?))?;
                            let exact = self.fresh("index");
                            writeln!(body, "const __int128 {exact} = {at};").unwrap();
                            self.project(body, declared, &holder, &element, &exact, &format!("goto {};", target(end)), &lost)?
                        }
                        (Slot::Nest(nest), PlaceProjection::Identity | PlaceProjection::Field(_)) => {
                            let escape = format!("goto {};", target(end));
                            let escape = nests::Site { lost: &escape, ..nested };
                            match projection {
                                PlaceProjection::Field(name) => Slot::Nest(self.nest_field(body, nest, name, escape)?),
                                _ => { self.nest_check(body, &nest, escape); Slot::Nest(nest) }
                            }
                        }
                        (holder, PlaceProjection::Index(key)) if self.nest(&holder, layout(base)).is_some() => {
                            let nest = self.nest(&holder, layout(base)).unwrap();
                            let at = wide(self.number(layout(key))?, &format!("{}[0]", val(&slots, key)?))?;
                            let exact = self.fresh("index");
                            writeln!(body, "const __int128 {exact} = {at};").unwrap();
                            Slot::Nest(self.nest_index(body, declared, &nest, &exact, &format!("goto {};", target(end)), nested))
                        }
                        (Slot::Words(words), PlaceProjection::Case(tag)) if self.handles => {
                            let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                            writeln!(body, "if ({words}[0] != {tag}) goto {};", target(end)).unwrap();
                            Slot::Words(format!("({words} + 1)"))
                        }
                        (source, PlaceProjection::Identity) => {
                            if let Slot::World(place) = &source {
                                let field = self.field(place, layout(base))?;
                                writeln!(body, "if (n3_region_v2_check_root(ctx, {field}, n3_region_v2_entity(ctx, {}), {})) goto {};", place.entity, place.install, target(end)).unwrap();
                            }
                            source
                        }
                        (Slot::World(place), PlaceProjection::Field(name)) => {
                            let field = self.ids.fields.resolve(name).ok_or("字段未编号")?;
                            let mut child = place.clone();
                            child.path.push(field);
                            Slot::World(child)
                        }
                        (Slot::Words(words), PlaceProjection::Field(name)) => Slot::Words(format!("({words} + {})", self.offset(layout(base), name)?)),
                        (Slot::World(place), PlaceProjection::Key(key)) if self.facts(function).unused(dst)
                            && let Some(encoding) = self.map_key(layout(base))?.encoding() =>
                        {
                            let path = intern(&mut self.image.paths, (place.kind, place.path.clone()));
                            let probe = self.fresh("probe");
                            let op = faux_runtime::REGION_MAP_HAS;
                            writeln!(declared, "uint64_t {probe};").unwrap();
                            writeln!(body, "N6_HOST({op}, {path}, {}, {}, {}[0], {encoding}, &{probe}, {site}, {ordinal}); if (!{probe}) goto {};", place.entity, place.install, val(&slots, key)?, target(end)).unwrap();
                            Slot::Key(Box::new(place), format!("{}[0]", val(&slots, key)?))
                        }
                        (place, PlaceProjection::Key(key)) => {
                            let present = self.fresh("present");
                            writeln!(declared, "uint64_t {present};").unwrap();
                            let kind = self.map_key(layout(base))?;
                            let word = kind.operand(&val(slots, key)?);
                            let at = self.access(body, place, Action::Probe(kind), &word,
                                "NULL", &format!("&{present}"), site, ordinal)?;
                            writeln!(body, "if (!{present}) goto {};", target(end)).unwrap();
                            at
                        }
                        _ => return Err("该位置探测尚未支持".into()),
                    };
                    slots.insert(dst.clone(), output);
                }
                OpenArray(dst, base, _) if matches!(get(slots, base)?, Slot::Bound(_)) => {
                    let pos = self.fresh("bound_at");
                    writeln!(declared, "uint64_t {pos};").unwrap();
                    let holder = get(slots, base)?;
                    self.access(body, holder.clone(), Action::Length, "0", "NULL", &format!("&{pos}"), site, ordinal)?;
                    writeln!(body, "{pos} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::Walk(Box::new(holder), pos, layout(base).into()));
                }
                AdvanceArray(cursor, dst, end) if matches!(get(slots, cursor)?, Slot::Walk(ref holder, ..) if matches!(**holder, Slot::Bound(_))) => {
                    let Slot::Walk(holder, pos, _) = get(slots, cursor)? else { unreachable!() };
                    let more = self.fresh("more");
                    writeln!(declared, "uint64_t {more};").unwrap();
                    let at = self.access(body, *holder, Action::Advance, &pos, "NULL", &format!("&{more}"), site, ordinal)?;
                    writeln!(body, "if (!{more}) goto {}; ++{pos};", target(end)).unwrap();
                    slots.insert(dst.clone(), at);
                }
                OpenArray(dst, base, _) if self.handles && matches!(get(&slots, base)?, Slot::Words(_) | Slot::Item(_)) => {
                    let holder = get(&slots, base)?;
                    writeln!(body, "{{").unwrap();
                    self.address(body, &holder, false, &lost)?;
                    writeln!(body, "}}").unwrap();
                    let position = self.fresh("walk_at");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::Walk(Box::new(holder), position, self.element(layout(base))?));
                }
                AdvanceArray(cursor, dst, end) if matches!(get(&slots, cursor)?, Slot::Walk(..)) => {
                    let Slot::Walk(holder, position, element) = get(&slots, cursor)? else { unreachable!() };
                    let at = self.fresh("index");
                    writeln!(body, "const __int128 {at} = {position};").unwrap();
                    let item = self.project(body, declared, &holder, &element, &at, &format!("goto {};", target(end)), &lost)?;
                    writeln!(body, "{position} += 1;").unwrap();
                    slots.insert(dst.clone(), item);
                }
                OpenArray(dst, base, _) if self.nest(&get(&slots, base)?, layout(base)).is_some() => {
                    let nest = self.nest(&get(&slots, base)?, layout(base)).unwrap();
                    self.nest_check(body, &nest, nested);
                    let position = self.fresh("nest_at");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::NestCursor(nest, position));
                }
                AdvanceArray(cursor, dst, end) if matches!(get(&slots, cursor)?, Slot::NestCursor(..)) => {
                    let Slot::NestCursor(nest, position) = get(&slots, cursor)? else { unreachable!() };
                    let at = self.fresh("index");
                    writeln!(body, "const __int128 {at} = {position};").unwrap();
                    let item = self.nest_index(body, declared, &nest, &at, &format!("goto {};", target(end)), nested);
                    writeln!(body, "{position} += 1;").unwrap();
                    slots.insert(dst.clone(), Slot::Nest(item));
                }
                OpenArray(dst, base, _) => {
                    let Slot::World(place) = get(&slots, base)? else { return Err("数组游标必须位于世界".into()) };
                    let Kind::Resource(resource) = place.kind else { return Err("数组游标仅支持资源".into()) };
                    let array = self.array(resource, &place.path, layout(base))?;
                    let position = self.fresh("array_at");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::ArrayCursor(array, position));
                }
                AdvanceArray(cursor, dst, end) => {
                    let Slot::ArrayCursor(array, position) = get(&slots, cursor)? else { return Err("推进操作需要数组游标".into()) };
                    let len = self.fresh("array_len");
                    let element = self.fresh("element");
                    writeln!(declared, "size_t {len}; N3RegionElementV2 {element};").unwrap();
                    writeln!(body, "N6_STATUS(n3_region_v2_array_len(ctx, entry->arrays[{array}], &{len}), {site}, {ordinal}); if ({position} >= {len}) goto {};", target(end)).unwrap();
                    writeln!(body, "N6_STATUS(n3_region_v2_array_index(ctx, entry->arrays[{array}], (int32_t){position}, &{element}), {site}, {ordinal}); {position} += 1;").unwrap();
                    slots.insert(dst.clone(), Slot::Element(array, element));
                }
                ProbeIndex(dst, base, key) if self.handles && matches!(self.layout(layout(base)), Layout::Array(_)) => {
                    let at = wide(self.number(layout(key))?, &format!("{}[0]", val(&slots, key)?))?;
                    let total = self.width(layout(dst))?;
                    self.element_or_none(body, declared, &get(&slots, base)?, layout(base), &at, &val(&slots, dst)?, total, nested)?;
                }
                Key(dst, base, key) | KeyPlace(dst, base, key) => {
                    let kind = self.map_key(layout(base))?;
                    let word = kind.operand(&val(slots, key)?);
                    let action = if matches!(step.op, KeyPlace(..)) { Action::Iterate(kind) } else { Action::Key(kind) };
                    let at = self.access(body, get(slots, base)?, action, &word,
                        "NULL", "NULL", site, ordinal)?;
                    slots.insert(dst.clone(), at);
                }
                ProbeIndex(dst, base, key) | Put(base, key, dst) => {
                    let place = get(slots, base)?;
                    let kind = self.map_key(layout(base))?;
                    let key = kind.operand(&val(slots, key)?);
                    if let Slot::MapValue(value) = get(slots, dst)? {
                        self.access(body, place, Action::PutMap(kind, value), &key, "NULL", "NULL", site, ordinal)?;
                        return Ok(());
                    }
                    let value = val(slots, dst)?;
                    self.width(layout(dst))?;
                    if matches!(step.op, ProbeIndex(..)) {
                        self.optional_tags()?;
                        self.access(body, place, Action::Lookup(kind, layout(dst).into()), &key, "NULL", &value, site, ordinal)?;
                    } else {
                        self.access(body, place, Action::Put(kind, layout(dst).into()), &key, &value, "NULL", site, ordinal)?;
                    }
                }
                Numeric(dst, op, left, right) => {
                    let expr = self.numeric(body, layout(left), layout(right), *op, &val(&slots, left)?, &val(&slots, right)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Less(dst, left, right) => {
                    let expr = self.numeric(body, layout(left), layout(right), NumericOp::Lt, &val(&slots, left)?, &val(&slots, right)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Add(dst, left, right) | Add64(dst, left, right) => {
                    let expr = self.numeric(body, layout(left), layout(right), NumericOp::Add, &val(&slots, left)?, &val(&slots, right)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Emit(event, src) => {
                    let index = intern(&mut self.image.events, event.clone());
                    writeln!(body, "N6_HOST(27, {index}, 0, 0, 0, 0, {}, {site}, {ordinal});", val(&slots, src)?).unwrap();
                }
                Events(dst, event) => {
                    let output = val(&slots, dst)?;
                    let index = intern(&mut self.image.events, event.clone());
                    self.width(event)?;
                    writeln!(body, "N6_HOST(26, {index}, 0, 0, 0, 0, {output}, {site}, {ordinal});").unwrap();
                }
                Convert(dst, src) => {
                    let expr = self.convert(body, layout(src), layout(dst), &val(&slots, src)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Insert(array, index, src) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                    let element = self.element(layout(array))?;
                    let width = self.width(&element)?;
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    let holder = get(&slots, array)?;
                    writeln!(body, "{{ const __int128 at = {at};").unwrap();
                    let words = self.address(body, &holder, true, &lost)?;
                    writeln!(body, "if (at < 0 || at > INT32_MAX || (uint64_t)at > n6_items({words}[0])->len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    let items = self.own(body, &words, &element, 1)?;
                    writeln!(body, "if ((size_t)at < {items}->len) {{ memmove({items}->words + ((size_t)at + 1) * {width}, {items}->words + (size_t)at * {width}, ({items}->len - (size_t)at) * {width} * sizeof(uint64_t)); n6_shift(call->heap, {items}, (size_t)at); }}").unwrap();
                    copy(body, &format!("({items}->words + (size_t)at * {width})"), &val(&slots, src)?, width);
                    writeln!(body, "{items}->len += 1; }}").unwrap();
                }
                Erase(array, index) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                    let element = self.element(layout(array))?;
                    let width = self.width(&element)?;
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    let holder = get(&slots, array)?;
                    writeln!(body, "{{ const __int128 at = {at};").unwrap();
                    let words = self.address(body, &holder, true, &lost)?;
                    writeln!(body, "if (at < 0 || at > INT32_MAX || (uint64_t)at >= n6_items({words}[0])->len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    let items = self.own(body, &words, &element, 0)?;
                    writeln!(body, "memmove({items}->words + (size_t)at * {width}, {items}->words + ((size_t)at + 1) * {width}, ({items}->len - (size_t)at - 1) * {width} * sizeof(uint64_t));").unwrap();
                    writeln!(body, "{items}->len -= 1; n6_shift(call->heap, {items}, (size_t)at); }}").unwrap();
                }
                Clear(array) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                    let holder = get(&slots, array)?;
                    writeln!(body, "{{").unwrap();
                    let words = self.address(body, &holder, true, &lost)?;
                    writeln!(body, "{words}[0] = 0; }}").unwrap();
                }
                Insert(array, index, src) if self.world_array(&get(&slots, array)?).is_some() => {
                    let nest = self.world_array(&get(&slots, array)?).unwrap();
                    let element = self.element(layout(array))?;
                    self.width(&element)?;
                    self.image.reads_arrays_only = false;
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    writeln!(body, "{{ const __int128 at = {at}; if (at < 0 || at > INT32_MAX) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    let op = intern(&mut self.image.array_ops, (nest.place.kind, nest.place.path.clone(), element));
                    self.nest_host(body, 34, op, &nest, "(uint64_t)at", "NULL", &val(&slots, src)?, nested);
                    writeln!(body, "}}").unwrap();
                }
                Erase(array, index) if self.world_array(&get(&slots, array)?).is_some() => {
                    let nest = self.world_array(&get(&slots, array)?).unwrap();
                    self.image.reads_arrays_only = false;
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    writeln!(body, "{{ const __int128 at = {at}; if (at < 0 || at > INT32_MAX) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    let op = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
                    self.nest_host(body, 35, op, &nest, "(uint64_t)at", "NULL", "NULL", nested);
                    writeln!(body, "}}").unwrap();
                }
                Insert(array, index, src) => {
                    let Slot::Buffer(buffer) = get(&slots, array)? else { return Err("区域插入仅支持帧内数组".into()); };
                    let width = self.image.buffers[buffer];
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    let src_val = val(&slots, src)?;
                    writeln!(body, "{{ __int128 at = {at}; if (at < INT32_MIN || at > INT32_MAX || at < 0 || (uint64_t)at > call->buffers[{buffer}].len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    writeln!(body, "N6_RESERVE({buffer}, call->buffers[{buffer}].len + 1, {site}, {ordinal});").unwrap();
                    writeln!(body, "if ((size_t)at < call->buffers[{buffer}].len) {{ memmove(call->buffers[{buffer}].words + ((size_t)at + 1) * {width}, call->buffers[{buffer}].words + (size_t)at * {width}, (call->buffers[{buffer}].len - (size_t)at) * {width} * sizeof(uint64_t)); buf_epoch[{buffer}] += 1; }}").unwrap();
                    copy(body, &format!("(call->buffers[{buffer}].words + (size_t)at * {width})"), &src_val, width);
                    writeln!(body, "call->buffers[{buffer}].len += 1; }}").unwrap();
                }
                Erase(array, index) => {
                    let Slot::Buffer(buffer) = get(&slots, array)? else { return Err("区域删除仅支持帧内数组".into()); };
                    let width = self.image.buffers[buffer];
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    writeln!(body, "{{ __int128 at = {at}; if (at < INT32_MIN || at > INT32_MAX || at < 0 || (uint64_t)at >= call->buffers[{buffer}].len) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    writeln!(body, "if ((size_t)at + 1 < call->buffers[{buffer}].len) memmove(call->buffers[{buffer}].words + (size_t)at * {width}, call->buffers[{buffer}].words + ((size_t)at + 1) * {width}, (call->buffers[{buffer}].len - (size_t)at - 1) * {width} * sizeof(uint64_t));").unwrap();
                    writeln!(body, "call->buffers[{buffer}].len -= 1; buf_epoch[{buffer}] += 1; }}").unwrap();
                }
                Clear(array) => {
                    let Layout::Array(_) = self.layout(layout(array)) else { return Err("区域清空需要动态数组".into()); };
                    match get(&slots, array)? {
                        Slot::Buffer(buffer) => writeln!(body, "call->buffers[{buffer}].len = 0; buf_epoch[{buffer}] += 1;").unwrap(),
                        Slot::World(place) => {
                            let path = intern(&mut self.image.paths, (place.kind, place.path));
                            writeln!(body, "N6_HOST(12, {path}, {}, {}, 0, 0, NULL, {site}, {ordinal});", place.entity, place.install).unwrap();
                        }
                        Slot::Nest(nest) => self.nest_clear(body, &nest, nested),
                        _ => return Err("区域清空仅支持帧内或世界数组".into()),
                    }
                }
                Builtin(dst, builtin, args, metered) => {
                    if *metered { self.charge(body, &step.site, 1, 0); }
                    let site = if *metered { site_base + intern(&mut self.sites, phase(2)) } else { site };
                    let ordinal = ordinal + 2 * u32::from(*metered);
                    let fault = |code: &str| format!("n3_region_v2_fault(ctx, {code}, {site}, {ordinal})");
                    let program = self.program;
                    let number = |slot: &str| Number::of(&program.config.layouts[layout(slot)]).ok_or("内建函数需要数字");
                    let result = match (builtin, args.as_slice()) {
                        (Intrinsic::Floor, [src]) if number(src)? == Number::Fix => Some(format!("({}[0] & UINT64_C(18446744069414584320))", val(&slots, src)?)),
                        (Intrinsic::FixBits | Intrinsic::FixFromBits, [src]) => Some(format!("{}[0]", val(&slots, src)?)),
                        (Intrinsic::BitAnd | Intrinsic::BitOr | Intrinsic::BitXor, [left, right]) => {
                            let sign = match builtin { Intrinsic::BitAnd => "&", Intrinsic::BitOr => "|", _ => "^" };
                            Some(format!("({}[0] {sign} {}[0])", val(&slots, left)?, val(&slots, right)?))
                        }
                        (Intrinsic::SinTurns | Intrinsic::CosTurns, [src]) if number(src)? == Number::Fix => {
                            let shift = if *builtin == Intrinsic::CosTurns { " + (UINT64_C(1) << 30)" } else { "" };
                            Some(format!("n6_sin_turns({}[0]{shift})", val(&slots, src)?))
                        }
                        (Intrinsic::Abs, [src]) => {
                            let value = val(&slots, src)?;
                            Some(match number(src)? {
                                Number::Fix => {
                                    writeln!(body, "if ((int64_t){value}[0] == INT64_MIN) return {};", fault("N6_OVERFLOW")).unwrap();
                                    format!("(uint64_t)((int64_t){value}[0] < 0 ? -(int64_t){value}[0] : (int64_t){value}[0])")
                                }
                                Number::Integer { bits, signed, overflow } => {
                                    let magnitude = self.fresh("magnitude");
                                    let exact = wide(number(src)?, &format!("{value}[0]"))?;
                                    writeln!(body, "__int128 {magnitude} = {exact} < 0 ? -{exact} : {exact};").unwrap();
                                    self.fit(body, &magnitude, bits, signed, overflow, &fault)?
                                }
                                Number::F32 => format!("n6_f64_to_f32_u64(fabs(n6_f32_to_f64({value}[0])))"),
                                Number::F64 => format!("n6_f64_to_u64(fabs(n6_u64_to_f64({value}[0])))"),
                            })
                        }
                        (Intrinsic::Min | Intrinsic::Max, [left, right]) => {
                            let num = number(left)?;
                            let (left, right) = (val(&slots, left)?, val(&slots, right)?);
                            let (left_key, right_key) = (order_key(num, &format!("{left}[0]")), order_key(num, &format!("{right}[0]")));
                            let (high, low) = if *builtin == Intrinsic::Max { (&left, &right) } else { (&right, &left) };
                            Some(format!("({left_key} > {right_key} ? {high}[0] : {low}[0])"))
                        }
                        (Intrinsic::ArrayFirst, [array]) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                            let element = self.element(layout(array))?;
                            let (width, total) = (self.width(&element)?, self.width(layout(dst))?);
                            let [some, none] = self.optional_tags()?;
                            let output = val(&slots, dst)?;
                            let holder = get(&slots, array)?;
                            writeln!(body, "{{").unwrap();
                            let words = self.address(body, &holder, false, &lost)?;
                            let items = self.fresh("items");
                            writeln!(body, "const N6Array *{items} = n6_items({words}[0]);\nmemset({output}, 0, {total} * sizeof(uint64_t)); {output}[0] = {items}->len ? {some} : {none};\nif ({items}->len) {{").unwrap();
                            copy(body, &format!("({output} + 1)"), &format!("{items}->words"), width);
                            self.share(body, &element, &format!("({output} + 1)"))?;
                            writeln!(body, "}} }}").unwrap();
                            None
                        }
                        (Intrinsic::ArrayContains, [array, item]) if self.handles => {
                            let element = self.element(layout(array))?;
                            let width = self.width(&element)?;
                            let (output, item) = (val(&slots, dst)?, val(&slots, item)?);
                            writeln!(body, "{{").unwrap();
                            let words = match get(&slots, array)? {
                                Slot::World(place) => {
                                    let whole = self.fresh("whole");
                                    writeln!(body, "uint64_t {whole}[1];").unwrap();
                                    self.read_world(body, &place, layout(array), &whole, site, ordinal)?;
                                    whole
                                }
                                Slot::Nest(nest) => {
                                    let whole = self.fresh("whole");
                                    writeln!(body, "uint64_t {whole}[1];").unwrap();
                                    self.nest_read(body, &nest, layout(array), &whole, nests::Site { site, ordinal, lost: &lost })?;
                                    whole
                                }
                                holder => self.address(body, &holder, false, &lost)?,
                            };
                            let (items, index, same) = (self.fresh("items"), self.fresh("n"), self.fresh("same"));
                            writeln!(body, "const N6Array *{items} = n6_items({words}[0]); uint64_t {same} = 0;\nfor (size_t {index} = 0; !{same} && {index} < {items}->len; ++{index}) {{").unwrap();
                            self.emit_equals(body, &element, &format!("({items}->words + {index} * {width})"), &item, &same, site, ordinal)?;
                            writeln!(body, "}}\n{output}[0] = {same}; }}").unwrap();
                            None
                        }
                        (Intrinsic::ArrayFirst, [array]) if self.handles => {
                            let total = self.width(layout(dst))?;
                            let at = nests::Site { site, ordinal, lost: &lost };
                            self.element_or_none(body, declared, &get(&slots, array)?, layout(array), "0", &val(&slots, dst)?, total, at)?;
                            None
                        }
                        (Intrinsic::TextCodes, [src]) if self.handles => {
                            writeln!(body, "N6_HOST(28, 0, 0, 0, {}[0], 0, {}, {site}, {ordinal});", val(&slots, src)?, val(&slots, dst)?).unwrap();
                            None
                        }
                        (Intrinsic::TextFromCodes, [src]) if self.handles => {
                            writeln!(body, "N6_HOST(29, 0, 0, 0, {}[0], 0, {}, {site}, {ordinal});", val(&slots, src)?, val(&slots, dst)?).unwrap();
                            None
                        }
                        (Intrinsic::ArrayPush, [array, src]) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                            let element = self.element(layout(array))?;
                            let width = self.width(&element)?;
                            let holder = get(&slots, array)?;
                            writeln!(body, "{{").unwrap();
                            let words = self.address(body, &holder, true, &lost)?;
                            let items = self.own(body, &words, &element, 1)?;
                            copy(body, &format!("({items}->words + {items}->len * {width})"), &val(&slots, src)?, width);
                            writeln!(body, "{items}->len += 1; }}").unwrap();
                            None
                        }
                        (Intrinsic::ArrayClear, [array]) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                            let holder = get(&slots, array)?;
                            writeln!(body, "{{").unwrap();
                            let words = self.address(body, &holder, true, &lost)?;
                            writeln!(body, "{words}[0] = 0; }}").unwrap();
                            None
                        }
                        (Intrinsic::ArrayPop, [array]) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                            let element = self.element(layout(array))?;
                            let (width, total) = (self.width(&element)?, self.width(layout(dst))?);
                            let [some, none] = self.optional_tags()?;
                            let output = val(&slots, dst)?;
                            let holder = get(&slots, array)?;
                            writeln!(body, "{{").unwrap();
                            let words = self.address(body, &holder, true, &lost)?;
                            writeln!(body, "memset({output}, 0, {total} * sizeof(uint64_t));\nif (!n6_items({words}[0])->len) {{ {output}[0] = {none}; }} else {{ {output}[0] = {some};").unwrap();
                            let items = self.own(body, &words, &element, 0)?;
                            writeln!(body, "{items}->len -= 1; n6_shift(call->heap, {items}, {items}->len);").unwrap();
                            copy(body, &format!("({output} + 1)"), &format!("({items}->words + {items}->len * {width})"), width);
                            writeln!(body, "}} }}").unwrap();
                            None
                        }
                        (Intrinsic::ArrayLength, [array]) if self.handles && matches!(get(&slots, array)?, Slot::Words(_) | Slot::Item(_)) => {
                            let holder = get(&slots, array)?;
                            let words = self.address(body, &holder, false, &lost)?;
                            writeln!(body, "if (n6_items({words}[0])->len > INT32_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                            Some(format!("(uint32_t)n6_items({words}[0])->len"))
                        }
                        (Intrinsic::ArrayPush, [array, src]) => {
                            match get(&slots, array)? {
                                at @ Slot::Bound(_) => {
                                    self.width(layout(src))?;
                                    self.access(body, at, Action::Push(layout(src).into()), "0", &val(slots, src)?, "NULL", site, ordinal)?;
                                }
                                Slot::Buffer(buffer) => {
                                    let width = self.image.buffers[buffer];
                                    writeln!(body, "N6_RESERVE({buffer}, call->buffers[{buffer}].len + 1, {site}, {ordinal});").unwrap();
                                    copy(body, &format!("(call->buffers[{buffer}].words + call->buffers[{buffer}].len * {width})"), &val(&slots, src)?, width);
                                    writeln!(body, "call->buffers[{buffer}].len += 1;").unwrap();
                                }
                                Slot::World(place) => {
                                    let Layout::Array(elem) = self.layout(layout(array)).clone() else { return Err("区域数组追加需要动态数组".into()); };
                                    self.width(&elem)?;
                                    // 资源上元素平铺的数组在区内追加（尾页快路径，满页经回调）；
                                    // 组件上的数组、元素含文本或和型的数组仍走宿主操作 13。
                                    if let Kind::Resource(resource) = place.kind
                                        && let Ok(arr) = self.array(resource, &place.path, layout(array))
                                    {
                                        self.image.reads_arrays_only = false;
                                        writeln!(body, "N6_STATUS(n3_region_v2_array_push(ctx, entry->arrays[{arr}], {}), {site}, {ordinal});", val(&slots, src)?).unwrap();
                                    } else {
                                        let op = intern(&mut self.image.array_ops, (place.kind, place.path, elem));
                                        writeln!(body, "N6_HOST_IN(13, {op}, {}, {}, 0, 0, NULL, {}, {site}, {ordinal});", place.entity, place.install, val(&slots, src)?).unwrap();
                                    }
                                }
                                Slot::Nest(nest) => {
                                    let element = self.element(layout(array))?;
                                    self.width(&element)?;
                                    self.image.reads_arrays_only = false;
                                    let op = intern(&mut self.image.array_ops, (nest.place.kind, nest.place.path.clone(), element));
                                    self.nest_host(body, 13, op, &nest, "0", "NULL", &val(&slots, src)?, nests::Site { site, ordinal, lost: &lost });
                                }
                                _ => return Err("区域内只支持帧内或世界数组追加".into()),
                            }
                            None
                        }
                        (Intrinsic::ArrayClear, [array]) => {
                            let Layout::Array(_) = self.layout(layout(array)) else { return Err("区域数组清空需要动态数组".into()); };
                            match get(&slots, array)? {
                                Slot::Buffer(buffer) => writeln!(body, "call->buffers[{buffer}].len = 0; buf_epoch[{buffer}] += 1;").unwrap(),
                                Slot::World(place) => {
                                    let path = intern(&mut self.image.paths, (place.kind, place.path));
                                    writeln!(body, "N6_HOST(12, {path}, {}, {}, 0, 0, NULL, {site}, {ordinal});", place.entity, place.install).unwrap();
                                }
                                Slot::Nest(nest) => self.nest_clear(body, &nest, nests::Site { site, ordinal, lost: &lost }),
                                _ => return Err("区域内只支持帧内或世界数组清空".into()),
                            }
                            None
                        }
                        (Intrinsic::ArrayPop, [array]) => {
                            let Layout::Array(elem) = self.layout(layout(array)).clone() else { return Err("区域数组弹出需要动态数组".into()); };
                            self.width(&elem)?;
                            let [some, none] = self.optional_tags()?;
                            let dst_words = val(&slots, dst)?;
                            match get(&slots, array)? {
                                Slot::Buffer(buffer) => {
                                    let width = self.image.buffers[buffer];
                                    let total = self.width(layout(dst))?;
                                    writeln!(body, "if (!call->buffers[{buffer}].len) {{ {dst_words}[0] = {none};").unwrap();
                                    for i in 1..total { writeln!(body, "{dst_words}[{i}] = 0;").unwrap(); }
                                    writeln!(body, "}} else {{ call->buffers[{buffer}].len -= 1; buf_epoch[{buffer}] += 1; {dst_words}[0] = {some};").unwrap();
                                    copy(body, &format!("({dst_words} + 1)"), &format!("(call->buffers[{buffer}].words + call->buffers[{buffer}].len * {width})"), width);
                                    for i in 1 + width..total { writeln!(body, "{dst_words}[{i}] = 0;").unwrap(); }
                                    writeln!(body, "}}").unwrap();
                                }
                                Slot::World(place) => {
                                    let op = intern(&mut self.image.array_ops, (place.kind, place.path, elem));
                                    writeln!(body, "N6_HOST(14, {op}, {}, {}, 0, 0, {dst_words}, {site}, {ordinal});", place.entity, place.install).unwrap();
                                }
                                Slot::Nest(nest) => {
                                    self.image.reads_arrays_only = false;
                                    let op = intern(&mut self.image.array_ops, (nest.place.kind, nest.place.path.clone(), elem));
                                    self.nest_host(body, 14, op, &nest, "0", &dst_words, "NULL", nests::Site { site, ordinal, lost: &lost });
                                }
                                _ => return Err("区域内只支持帧内或世界数组弹出".into()),
                            }
                            None
                        }
                        (Intrinsic::ArrayLength, [array]) if self.nest(&get(&slots, array)?, layout(array)).is_some() => {
                            let nest = self.nest(&get(&slots, array)?, layout(array)).unwrap();
                            let lost = format!("return {};", fault("N3_INVALID_LOCATION"));
                            let len = self.nest_len(body, declared, &nest, nests::Site { site, ordinal, lost: &lost });
                            writeln!(body, "if ({len} > INT32_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                            Some(format!("(uint32_t){len}"))
                        }
                        (Intrinsic::MapKeys, [map]) => {
                            self.width(layout(dst))?;
                            self.access(body, get(slots, map)?, Action::Keys(layout(dst).into()), "0", "NULL", &val(slots, dst)?, site, ordinal)?;
                            None
                        }
                        (Intrinsic::MapRemove, [map, key]) if !slots.contains_key(dst) && self.facts(function).unused(dst) => {
                            // 返回的旧值没有固定字布局，且后续没有读取它。
                            let kind = self.map_key(layout(map))?;
                            let word = kind.operand(&val(slots, key)?);
                            self.access(body, get(slots, map)?, Action::Discard(kind), &word, "NULL", "NULL", site, ordinal)?;
                            None
                        }
                        (Intrinsic::MapRemove, [map, key]) => {
                            let kind = self.map_key(layout(map))?;
                            let word = kind.operand(&val(slots, key)?);
                            self.width(layout(dst))?;
                            self.optional_tags()?;
                            self.access(body, get(slots, map)?, Action::Remove(kind, layout(dst).into()),
                                &word, "NULL", &val(slots, dst)?, site, ordinal)?;
                            None
                        }
                        (Intrinsic::MapLength | Intrinsic::ArrayLength, [map]) if matches!(get(slots, map)?, Slot::Bound(_)) => {
                            self.access(body, get(slots, map)?, Action::Length, "0", "NULL", &val(slots, dst)?, site, ordinal)?;
                            None
                        }
                        (Intrinsic::MapLength, [map]) => {
                            let Slot::World(place) = get(slots, map)? else { return Err("区域表取长需要世界位置".into()) };
                            let path = intern(&mut self.image.paths, (place.kind, place.path));
                            let out = val(slots, dst)?;
                            writeln!(body, "N6_HOST(11, {path}, {}, {}, 0, 0, {out}, {site}, {ordinal});", place.entity, place.install).unwrap();
                            None
                        }
                        (Intrinsic::ArrayLength, [array]) => match get(&slots, array)? {
                            Slot::Buffer(buffer) => {
                                writeln!(body, "if (call->buffers[{buffer}].len > INT32_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                                Some(format!("(uint32_t)call->buffers[{buffer}].len"))
                            }
                            Slot::World(place) => {
                                if let Kind::Resource(resource) = place.kind
                                    && let Ok(arr) = self.array(resource, &place.path, layout(array))
                                {
                                    // 同一位点先复验父位置，再查是否超出 i32。
                                    let dst_words = val(&slots, dst)?;
                                    writeln!(body, "{{ size_t len; N6_STATUS(n3_region_v2_array_len(ctx, entry->arrays[{arr}], &len), {site}, {ordinal}); if (len > INT32_MAX) return {}; {dst_words}[0] = (uint32_t)len; }}", fault("N6_OVERFLOW")).unwrap();
                                    None
                                } else {
                                    let path = intern(&mut self.image.paths, (place.kind, place.path));
                                    let dst_words = val(&slots, dst)?;
                                    writeln!(body, "N6_HOST(11, {path}, {}, {}, 0, 0, {dst_words}, {site}, {ordinal});", place.entity, place.install).unwrap();
                                    None
                                }
                            }
                            _ => return Err("区域内只支持帧内或世界数组取长".into()),
                        },
                        (Intrinsic::Clamp, [src, low, high]) => {
                            let num = number(src)?;
                            let (src, low, high) = (val(&slots, src)?, val(&slots, low)?, val(&slots, high)?);
                            let (src_key, low_key, high_key) = (
                                order_key(num, &format!("{src}[0]")),
                                order_key(num, &format!("{low}[0]")),
                                order_key(num, &format!("{high}[0]")),
                            );
                            let lower = self.fresh("lower");
                            writeln!(body, "uint64_t {lower} = ({src_key} > {low_key} ? {src}[0] : {low}[0]);").unwrap();
                            let lower_key = order_key(num, &lower);
                            Some(format!("({lower_key} > {high_key} ? {high}[0] : {lower})"))
                        }
                        (Intrinsic::TextLength, [src]) => {
                            let (src, out) = (val(&slots, src)?, val(&slots, dst)?);
                            writeln!(body, "N6_HOST({REGION_TEXT_LEN}, 0, 0, 0, {src}[0], 0, {out}, {site}, {ordinal});").unwrap();
                            None
                        }
                        (operation @ (Intrinsic::TextTake | Intrinsic::TextDrop | Intrinsic::TextContains), [left, right]) => {
                            let tag = match operation { Intrinsic::TextTake => REGION_TEXT_TAKE, Intrinsic::TextDrop => REGION_TEXT_DROP, _ => REGION_TEXT_CONTAINS };
                            let (left, right, out) = (val(&slots, left)?, val(&slots, right)?, val(&slots, dst)?);
                            writeln!(body, "N6_HOST({tag}, 0, 0, 0, {left}[0], {right}[0], {out}, {site}, {ordinal});").unwrap();
                            None
                        }
                        (Intrinsic::TextConcat, [left, right]) => {
                            let (left, right, dst_words) = (val(&slots, left)?, val(&slots, right)?, val(&slots, dst)?);
                            writeln!(body, "N6_HOST(18, 0, 0, 0, {left}[0], {right}[0], {dst_words}, {site}, {ordinal});").unwrap();
                            None
                        }
                        (Intrinsic::Format, [src, digits]) => {
                            let src_layout = layout(src).to_owned();
                            if matches!(self.layout(&src_layout), Layout::Text) {
                                Some(format!("{}[0]", val(&slots, src)?))
                            } else {
                                let valid = Number::of(self.layout(&src_layout)).is_some()
                                    || matches!(self.layout(&src_layout), Layout::Bool);
                                if !valid {
                                    return Err(format!("格式化不支持布局 {src_layout}"));
                                }
                                let fmt = intern(&mut self.image.formats, src_layout);
                                let (src_val, digits_val, dst_words) = (val(&slots, src)?, val(&slots, digits)?, val(&slots, dst)?);
                                writeln!(body, "N6_HOST(19, {fmt}, 0, 0, {src_val}[0], {digits_val}[0], {dst_words}, {site}, {ordinal});").unwrap();
                                None
                            }
                        }
                        _ => return Err(format!("内建函数尚未支持 {builtin:?}")),
                    };
                    if let Some(result) = result {
                        writeln!(body, "{}[0] = {result};", val(&slots, dst)?).unwrap();
                    }
                }
                ExternCall(dst, name, args, metered) => {
                    if *metered { self.charge(body, &step.site, 1, 0); }
                    let site = if *metered { site_base + intern(&mut self.sites, phase(2)) } else { site };
                    let ordinal = ordinal + 2 * u32::from(*metered);
                    let mut arg_layouts = Vec::with_capacity(args.len());
                    let mut total_words = 0usize;
                    for arg in args {
                        let arg_layout = layout(arg).to_owned();
                        let arg_width = self.width(&arg_layout)?;
                        arg_layouts.push((arg_layout, arg_width));
                        total_words += arg_width;
                    }
                    let ret_layout = layout(dst).to_owned();
                    let ret_width = self.width(&ret_layout)?;
                    let is_unit = matches!(self.layout(&ret_layout), Layout::Record(fields) if fields.is_empty());
                    let dst_words = val(&slots, dst)?;
                    let ext_idx = intern(&mut self.image.externs, ExternPlan {
                        name: name.clone(),
                        arg_layouts: arg_layouts.clone(),
                        ret_layout,
                        ret_width,
                        is_unit,
                        metered: *metered,
                    });
                    if total_words > 0 {
                        let in_buf = self.fresh("ext_in");
                        writeln!(body, "{{ uint64_t {in_buf}[{total_words}];").unwrap();
                        let mut offset = 0usize;
                        for (arg, (_, arg_width)) in args.iter().zip(&arg_layouts) {
                            let src_val = val(&slots, arg)?;
                            copy(body, &format!("({in_buf} + {offset})"), &src_val, *arg_width);
                            offset += *arg_width;
                        }
                        writeln!(body, "N6_HOST_IN(20, {ext_idx}, 0, 0, {total_words}, 0, {dst_words}, {in_buf}, {site}, {ordinal}); }}").unwrap();
                    } else {
                        writeln!(body, "N6_HOST(20, {ext_idx}, 0, 0, 0, 0, {dst_words}, {site}, {ordinal});").unwrap();
                    }
                }
                op => return Err(format!("执行形操作尚未支持 {}", format!("{op:?}").split(['(', ' ']).next().unwrap())),
            }
        }
        Ok(())
    }

    /// 按冻结表的运行时键选出一行字面量写进字槽。
    fn select(&mut self, body: &mut String, key: &str, rows: &[(u64, serde_json::Value)], layout: &str, output: &str) -> Lowered<()> {
        writeln!(body, "switch ({key}) {{").unwrap();
        for (case, row) in rows {
            writeln!(body, "case {case}:").unwrap();
            let encoded = self.words(layout, row)?;
            assign(body, output, encoded);
            writeln!(body, "break;").unwrap();
        }
        writeln!(body, "default: __builtin_unreachable();\n}}").unwrap();
        Ok(())
    }

    /// 新的帧内动态数组缓冲，元素须为定长值。
    fn buffer(&mut self, layout: &str) -> Lowered<usize> {
        let Layout::Array(item) = self.layout(layout) else { return Err("帧内缓冲只承载动态数组".into()); };
        let width = self.width(item)?;
        self.image.buffers.push(width);
        Ok(self.image.buffers.len() - 1)
    }

    /// 资源数组的装载计划：元素须为平铺定长记录或单字标量。
    fn array(&mut self, resource: u32, path: &[u32], layout: &str) -> Lowered<usize> {
        let (Layout::FixedArray(item, _) | Layout::Array(item)) = self.layout(layout) else { return Err("区域下标的父位置不是数组".into()); };
        if !self.flat(item) { return Err("区域数组元素须为平铺定长值".into()); }
        let width = self.width(item)?;
        Ok(intern(&mut self.image.arrays, (resource, path.to_vec(), width)))
    }

    fn offset(&self, layout: &str, field: &str) -> Lowered<usize> {
        let Layout::Record(fields) = self.layout(layout) else { return Err("字段父级不是记录".into()); };
        fields.before(field).try_fold(0, |sum, (_, ty)| Ok(sum + self.width(ty)?))
    }

    fn equals(&self, layout: &str, left: &str, right: &str) -> Lowered<String> {
        Ok(match self.layout(layout) {
            Layout::Record(fields) => {
                let mut terms = vec!["1".to_string()];
                let mut offset = 0;
                for ty in fields.values() {
                    terms.push(self.equals(ty, &format!("({left} + {offset})"), &format!("({right} + {offset})"))?);
                    offset += self.width(ty)?;
                }
                terms.join(" && ")
            }
            Layout::Sum(arms) => {
                let mut terms = vec!["0".to_string()];
                for (tag, ty) in arms {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    let payload = self.equals(ty, &format!("({left} + 1)"), &format!("({right} + 1)"))?;
                    terms.push(format!("({left}[0] == {tag} && ({payload}))"));
                }
                format!("{left}[0] == {right}[0] && ({})", terms.join(" || "))
            }
            Layout::Text => return Err("文本比较须经宿主按内容比较".into()),
            _ if self.width(layout)? == 1 => format!("n6_eq({left}[0], {right}[0])"),
            _ => return Err("值不支持比较".into()),
        })
    }

    /// 静态文本按内容唯一，只有两个不同的动态句柄才回宿主。和型只比较活动分支。
    fn emit_equals(&mut self, body: &mut String, layout: &str, left: &str, right: &str, dst: &str, site: usize, ordinal: u32) -> Lowered<()> {
        if !self.contains_text(layout) && !self.contains_array(layout) {
            let expr = self.equals(layout, left, right)?;
            writeln!(body, "{dst} = ({expr});").unwrap();
            return Ok(());
        }
        match self.layout(layout).clone() {
            Layout::Array(item) => {
                let (a, b, index, same) = (self.fresh("left"), self.fresh("right"), self.fresh("n"), self.fresh("same"));
                let width = self.width(&item)?;
                writeln!(body, "{{ const N6Array *{a} = n6_items({left}[0]), *{b} = n6_items({right}[0]); {dst} = {a}->len == {b}->len;").unwrap();
                writeln!(body, "for (size_t {index} = 0; {dst} && {index} < {a}->len; ++{index}) {{ uint64_t {same} = 0;").unwrap();
                self.emit_equals(body, &item, &format!("({a}->words + {index} * {width})"), &format!("({b}->words + {index} * {width})"), &same, site, ordinal)?;
                writeln!(body, "{dst} = {same}; }} }}").unwrap();
                Ok(())
            }
            Layout::Text => {
                writeln!(body, "{dst} = ({left}[0] == {right}[0]);").unwrap();
                writeln!(body, "if (!{dst} && {left}[0] >= entry->literal_count && {right}[0] >= entry->literal_count) {{ N6_HOST(17, 0, 0, 0, {left}[0], {right}[0], &{dst}, {site}, {ordinal}); }}").unwrap();
                Ok(())
            }
            Layout::Record(fields) => {
                writeln!(body, "{dst} = 1;").unwrap();
                let mut offset = 0;
                for ty in fields.values() {
                    let field_eq = self.fresh("feq");
                    writeln!(body, "if ({dst}) {{ uint64_t {field_eq} = 0;").unwrap();
                    self.emit_equals(body, ty, &format!("({left} + {offset})"), &format!("({right} + {offset})"), &field_eq, site, ordinal)?;
                    writeln!(body, "{dst} = {field_eq}; }}").unwrap();
                    offset += self.width(ty)?;
                }
                Ok(())
            }
            Layout::Sum(arms) => {
                writeln!(body, "if ({left}[0] != {right}[0]) {{ {dst} = 0; }} else {{ switch ({left}[0]) {{").unwrap();
                for (tag, ty) in &arms {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "case {tag}:").unwrap();
                    self.emit_equals(body, ty, &format!("({left} + 1)"), &format!("({right} + 1)"), dst, site, ordinal)?;
                    writeln!(body, "break;").unwrap();
                }
                writeln!(body, "default: __builtin_unreachable(); }} }}").unwrap();
                Ok(())
            }
            _ => Err("值不支持比较".into()),
        }
    }

    fn number(&self, layout: &str) -> Lowered<Number> {
        Number::of(self.layout(layout)).ok_or_else(|| format!("需要数字布局 {layout}"))
    }
    /// 规范字的 C 表达式：有符号符号扩展到 64 位补码，无符号零扩展；64 位按原字。
    fn canonical(&self, bits: u8, signed: bool, expr: &str) -> String {
        if bits >= 64 {
            return format!("((uint64_t)({expr}))");
        }
        if signed {
            format!("((uint64_t)(int64_t)({}){expr})", int_type(bits, true))
        } else {
            format!("((uint64_t)({}){expr})", int_type(bits, false))
        }
    }

    /// 把精确值收进目标整数：检查越界报溢出、回绕取低位、饱和取端点。结果一律按规范字收进 64 位字槽。
    fn fit(&mut self, body: &mut String, exact: &str, bits: u8, signed: bool, overflow: Overflow,
        fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let (low, high) = if signed { (format!("INT{bits}_MIN"), format!("INT{bits}_MAX")) } else { ("0".into(), format!("UINT{bits}_MAX")) };
        let narrow = |expr: &str| self.canonical(bits, signed, expr);
        Ok(match overflow {
            Overflow::Check => {
                writeln!(body, "if ({exact} < (__int128){low} || {exact} > (__int128){high}) return {};", fault("N6_OVERFLOW")).unwrap();
                narrow(exact)
            }
            Overflow::Wrap => narrow(&format!("(uint{bits}_t){exact}")),
            Overflow::Saturate => narrow(&format!("({exact} < (__int128){low} ? (__int128){low} : {exact} > (__int128){high} ? (__int128){high} : {exact})")),
        })
    }

    fn numeric(&mut self, body: &mut String, layout: &str, rhs_layout: &str, op: NumericOp, left: &str, right: &str,
        fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let number = self.number(layout)?;
        let left = format!("{left}[0]");
        let right = format!("{right}[0]");
        use NumericOp::*;
        if op.comparison() {
            let token = match op { Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=", _ => unreachable!() };
            return Ok(match number {
                Number::F32 | Number::F64 => format!("({} {token} {})", float_double(number, &left), float_double(number, &right)),
                Number::Integer { bits, signed, .. } => {
                    let ty = int_type(bits, signed);
                    format!("(({ty}){left} {token} ({ty}){right})")
                }
                Number::Fix => format!("((int64_t){left} {token} (int64_t){right})"),
            });
        }
        if matches!(number, Number::F32 | Number::F64) {
            let lhs = float_double(number, &left);
            let rhs = float_double(number, &right);
            let expr = match op {
                Add => format!("({lhs} + {rhs})"),
                Sub => format!("({lhs} - {rhs})"),
                Mul => format!("({lhs} * {rhs})"),
                Div => format!("({lhs} / {rhs})"),
                Rem => format!("fmod({lhs}, {rhs})"),
                _ => return Err("浮点数不支持移位".into()),
            };
            return Ok(if number == Number::F32 {
                format!("n6_f64_to_f32_u64({expr})")
            } else {
                format!("n6_f64_to_u64({expr})")
            });
        }
        let value = self.fresh("arithmetic");
        Ok(match number {
            Number::Fix => match op {
                Add | Sub => {
                    let action = if op == Add { "add" } else { "sub" };
                    writeln!(body, "int64_t {value}; if (__builtin_{action}_overflow((int64_t){left}, (int64_t){right}, &{value})) return {};", fault("N6_OVERFLOW")).unwrap();
                    format!("(uint64_t){value}")
                }
                Mul | Div => {
                    if op == Div { writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap(); }
                    let exact = if op == Mul { format!("((__int128)(int64_t){left} * (int64_t){right}) >> 32") }
                        else { format!("((__int128)(int64_t){left} * ((__int128)1 << 32)) / (int64_t){right}") };
                    writeln!(body, "__int128 {value} = {exact}; if ({value} < INT64_MIN || {value} > INT64_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                    format!("(uint64_t)(int64_t){value}")
                }
                Rem => {
                    writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap();
                    format!("((int64_t){right} == -1 ? UINT64_C(0) : (uint64_t)((int64_t){left} % (int64_t){right}))")
                }
                _ => return Err("定点数不支持移位".into()),
            },
            Number::Integer { bits, signed, overflow } => {
                let ty = int_type(bits, signed);
                let narrow = |expr: &str| self.canonical(bits, signed, expr);
                match (op, overflow) {
                    (Add | Sub | Mul, Overflow::Check) => {
                        let action = match op { Add => "add", Sub => "sub", _ => "mul" };
                        writeln!(body, "{ty} {value}; if (__builtin_{action}_overflow(({ty}){left}, ({ty}){right}, &{value})) return {};", fault("N6_OVERFLOW")).unwrap();
                        narrow(&value)
                    }
                    (Add | Sub | Mul, Overflow::Wrap) => {
                        // 在无符号 64 位上回绕运算避免 C 有符号溢出未定义行为，再按目标位宽与符号收成规范字。
                        let token = match op { Add => "+", Sub => "-", _ => "*" };
                        narrow(&format!("(uint{bits}_t)({left} {token} {right})"))
                    }
                    (Div | Rem, Overflow::Check | Overflow::Wrap) => {
                        writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap();
                        let token = if op == Div { "/" } else { "%" };
                        if !signed {
                            narrow(&format!("(({ty}){left} {token} ({ty}){right})"))
                        } else if op == Rem {
                            narrow(&format!("(({ty}){right} == -1 ? ({ty})0 : ({ty})(({ty}){left} {token} ({ty}){right}))"))
                        } else if overflow == Overflow::Check {
                            writeln!(body, "if (({ty}){left} == INT{bits}_MIN && ({ty}){right} == -1) return {};", fault("N6_OVERFLOW")).unwrap();
                            narrow(&format!("(({ty}){left} / ({ty}){right})"))
                        } else {
                            narrow(&format!("(({ty}){right} == -1 ? ({ty})(uint{bits}_t)(UINT64_C(0) - {left}) : ({ty})(({ty}){left} / ({ty}){right}))"))
                        }
                    }
                    (Shl, _) => {
                        // 参考机以 i128 移位。先在无符号字上掩码移位，避免负数和超宽移位的 C 未定义行为。
                        let count = wide(self.number(rhs_layout)?, &right)?;
                        let lhs = wide(number, &left)?;
                        writeln!(body, "__int128 {value} = (__int128)((unsigned __int128){lhs} << ({count} & 127));").unwrap();
                        if overflow != Overflow::Wrap {
                            let invalid = format!("{count} < 0 || {count} > 127 || ({value} >> ({count} & 127)) != {lhs}");
                            if overflow == Overflow::Check {
                                writeln!(body, "if ({invalid}) return {};", fault("N6_OVERFLOW")).unwrap();
                            } else {
                                // i128 自身溢出按 fit(None, ...) 取上端点。
                                writeln!(body, "if ({invalid}) {value} = (__int128)UINT64_MAX;").unwrap();
                            }
                        }
                        self.fit(body, &value, bits, signed, overflow, fault)?
                    }
                    (Shr, Overflow::Check | Overflow::Wrap) => {
                        let count = wide(self.number(rhs_layout)?, &right)?;
                        let exact = wide(number, &left)?;
                        writeln!(body, "__int128 {value} = {count}; {value} = {value} < 0 ? 0 : {value} > 127 ? 127 : {value};").unwrap();
                        narrow(&format!("({exact} >> (int){value})"))
                    }
                    _ => return Err("整数操作或溢出方式尚未支持".into()),
                }
            }
            Number::F32 | Number::F64 => unreachable!(),
        })
    }

    fn convert(&mut self, body: &mut String, src: &str, dst: &str, value: &str, fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let raw = format!("{value}[0]");
        let source = self.number(src)?;
        let target = self.number(dst)?;
        if source == target { return Ok(raw); }
        match target {
            Number::F32 | Number::F64 => Ok(match source {
                Number::Integer { bits, signed, .. } => {
                    let ty = int_type(bits, signed);
                    if target == Number::F32 {
                        format!("n6_f32_to_u64((float)({ty}){raw})")
                    } else {
                        format!("n6_f64_to_u64((double)({ty}){raw})")
                    }
                }
                Number::Fix => {
                    let expr = format!("((double)(int64_t){raw} / 4294967296.0)");
                    if target == Number::F32 {
                        format!("n6_f64_to_f32_u64({expr})")
                    } else {
                        format!("n6_f64_to_u64({expr})")
                    }
                }
                Number::F32 => format!("n6_f64_to_u64(n6_f32_to_f64({raw}))"),
                Number::F64 => format!("n6_f64_to_f32_u64(n6_u64_to_f64({raw}))"),
            }),
            Number::Fix if matches!(source, Number::F32 | Number::F64) => {
                let d = float_double(source, &raw);
                Ok(format!("(uint64_t)n6_f64_to_i64_sat(round({d} * 4294967296.0))"))
            }
            // exec 先向零截断，NaN 转 0。开区间也接纳上下界外仍能截回 i32 的小数。
            Number::Integer { bits: 32, signed: true, overflow: Overflow::Check }
                if matches!(source, Number::F32 | Number::F64) =>
            {
                let d = self.fresh("narrow");
                writeln!(body, "double {d} = {};", float_double(source, &raw)).unwrap();
                writeln!(body, "if ({d} <= -2147483649.0 || {d} >= 2147483648.0) return {};", fault("N6_OVERFLOW")).unwrap();
                Ok(format!("(isnan({d}) ? UINT64_C(0) : (uint64_t)(int64_t)(int32_t){d})"))
            }
            Number::Integer { bits, signed, overflow } => {
                let whole = self.fresh("whole");
                let exact = match source {
                    Number::Fix => format!("(__int128)((int64_t){raw} / INT64_C(4294967296))"),
                    Number::F32 | Number::F64 => format!("n6_f64_to_i128_sat(trunc({}))", float_double(source, &raw)),
                    Number::Integer { .. } => wide(source, &raw)?,
                };
                writeln!(body, "__int128 {whole} = {exact};").unwrap();
                self.fit(body, &whole, bits, signed, overflow, fault)
            }
            Number::Fix => {
                let whole = self.fresh("whole");
                let exact = wide(source, &raw)?;
                writeln!(body, "__int128 {whole} = {exact};").unwrap();
                writeln!(body, "if ({whole} < INT32_MIN || {whole} > INT32_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                Ok(format!("(uint64_t)((int64_t){whole} * INT64_C(4294967296))"))
            }
        }
    }
}

/// 两个可写实参的重叠门禁（A-4）：同根且静态路径互为前缀才可能重叠，比较根的出生号与安装号，不读世界。
/// 同根同路径的字段见证在区域里不会分叉，所以静态路径相合即见证相合。
fn overlap(left: &Slot, right: &Slot, arrays: &[(u32, Vec<u32>, usize)], fault: &str) -> Lowered<String> {
    if !matches!((left, right), (Slot::World(_), Slot::World(_))) && let Some(test) = nests::overlap(left, right, arrays) {
        return Ok(format!("if ({test}) return {fault};"));
    }
    Ok(match (left, right) {
        (Slot::World(left), Slot::World(right)) if left.kind == right.kind
            && (left.path.starts_with(&right.path) || right.path.starts_with(&left.path)) => match left.kind {
            Kind::Component(_) => format!("if ({} == {} && {} == {}) return {fault};", left.entity, right.entity, left.install, right.install),
            _ => format!("return {fault};"),
        },
        (Slot::Words(left), Slot::Words(right)) if root(left) == root(right) => return Err("同一局部的两个可写实参尚未支持".into()),
        (Slot::Buffer(left), Slot::Buffer(right)) if left == right => format!("return {fault};"),
        (Slot::Buffer(b1), Slot::BufferElement(b2, _, _)) | (Slot::BufferElement(b1, _, _), Slot::Buffer(b2)) if b1 == b2 => format!("return {fault};"),
        (Slot::BufferElement(b1, i1, _), Slot::BufferElement(b2, i2, _)) if b1 == b2 => format!("if ({i1} == {i2}) return {fault};"),
        (
            Slot::World(_) | Slot::Nest(_) | Slot::Element(..) | Slot::ElementField(..) | Slot::Words(_) | Slot::Item(_) | Slot::Buffer(_) | Slot::BufferElement(..),
            Slot::World(_) | Slot::Nest(_) | Slot::Element(..) | Slot::ElementField(..) | Slot::Words(_) | Slot::Item(_) | Slot::Buffer(_) | Slot::BufferElement(..),
        ) => String::new(),
        _ => return Err("可写实参不是位置".into()),
    })
}

fn phase_site(site: &Site, phase: u32) -> Site {
    Site { node: site.node.clone(), ordinal: site.ordinal + phase }
}

fn copy(out: &mut String, dst: &str, src: &str, width: usize) {
    if width != 0 { writeln!(out, "memmove({dst}, {src}, {width} * sizeof(uint64_t));").unwrap(); }
}

fn assign(out: &mut String, dst: &str, words: Vec<u64>) {
    for (index, word) in words.into_iter().enumerate() {
        writeln!(out, "{dst}[{index}] = UINT64_C({word});").unwrap();
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub id: usize,
    pub fields: *const RegionFieldV2,
    pub sums: *const RegionSumV2,
    pub components: *const usize,
    pub arrays: *const RegionArrayV2,
    pub tables: *const *const u64,
    pub spans: *const usize,
    pub slots: *const EntrySlot,
    pub guards: *const u64,
    pub buffer_count: usize,
    pub input_item: usize,
    pub queries: u32,
    pub literal_count: usize,
}

/// 会话入口槽：被调者选中的区域入口代码与它的描述符。
#[repr(C)]
pub(super) struct EntrySlot {
    pub code: RegionEntryV2,
    pub entry: *const Entry,
}

#[repr(C)]
pub(super) struct Call {
    pub entry: *const Entry,
    pub births: *const u64,
    pub births_len: usize,
    pub params: *const u64,
    pub result: *mut u64,
    pub buffers: *mut Buffer,
    /// 本帧事件：按事件布局平铺的字、项数与单项字宽。
    pub inputs: *const u64,
    pub inputs_len: usize,
    pub inputs_item: usize,
    pub metered: u32,
    /// 区域内调用的深度；段根为 0。
    pub depth: usize,
    pub heap: *mut Heap,
}

/// 数组头，与 `hosted.c` 的 `N6Array` 同形。
#[repr(C)]
pub(super) struct Array {
    pub words: *mut u64,
    pub len: usize,
    pub cap: usize,
    pub low: usize,
    pub since: usize,
    pub epoch: u64,
    pub born: u64,
    pub base: u64,
    pub shared: u64,
}

/// 帧内数组的堆，前六项与 `hosted.c` 的 `N6Heap` 同形。`cur..end` 是当前块的空闲部分。
#[repr(C)]
pub(super) struct Heap {
    cur: *mut u64,
    end: *mut u64,
    epoch: u64,
    chunk: usize,
    grow: unsafe extern "C" fn(*mut Heap, usize),
    /// 世界可能有结构变化时加一；生成代码留着的嵌套数组页地址随之作废。
    pub version: u64,
    chunks: Vec<Vec<u64>>,
}

const HEAP_CHUNK: usize = 1 << 13;

unsafe extern "C" fn grow_heap(heap: *mut Heap, need: usize) {
    unsafe { &mut *heap }.advance(need);
}

impl Heap {
    pub fn new() -> Box<Self> {
        let mut heap = Box::new(Self { cur: std::ptr::null_mut(), end: std::ptr::null_mut(), epoch: 1, chunk: 0, grow: grow_heap, version: 1,
            chunks: vec![vec![0; HEAP_CHUNK]] });
        heap.enter(0);
        heap
    }

    fn enter(&mut self, chunk: usize) {
        self.chunk = chunk;
        let range = self.chunks[chunk].as_mut_ptr_range();
        self.cur = range.start;
        self.end = range.end;
    }

    /// 换到至少有 `need` 个字的下一块；后面的块已经归还，太小就换大的。
    fn advance(&mut self, need: usize) {
        let next = self.chunk + 1;
        let size = need.max(self.chunks[self.chunk].len() * 2);
        if next == self.chunks.len() { self.chunks.push(Vec::new()); }
        if self.chunks[next].len() < need { self.chunks[next] = vec![0; size]; }
        self.enter(next);
    }

    pub fn mark(&self) -> (usize, *mut u64) { (self.chunk, self.cur) }

    pub fn release(&mut self, (chunk, cur): (usize, *mut u64)) {
        if chunk != self.chunk { self.enter(chunk); }
        self.cur = cur;
    }

    /// 分出 `len` 个元素的数组，字由调用方填。
    pub fn array(&mut self, len: usize, stride: usize) -> (u64, *mut u64) {
        const HEAD: usize = size_of::<Array>() / size_of::<u64>();
        let need = HEAD + len * stride;
        if (self.end as usize - self.cur as usize) / size_of::<u64>() < need { self.advance(need); }
        let array = self.cur;
        self.epoch += 1;
        unsafe {
            let words = array.add(HEAD);
            array.cast::<Array>().write(Array { words, len, cap: len, low: usize::MAX, since: usize::MAX,
                epoch: self.epoch, born: self.epoch, base: self.epoch, shared: 0 });
            self.cur = array.add(need);
            (array as u64, words)
        }
    }
}

/// 数组句柄的长度和字；0 是空数组。
pub(super) unsafe fn array_words<'a>(handle: u64, stride: usize) -> (usize, &'a [u64]) {
    if handle == 0 { return (0, &[]); }
    let array = unsafe { &*(handle as *const Array) };
    (array.len, unsafe { std::slice::from_raw_parts(array.words, array.len * stride) })
}

/// 帧内动态数组缓冲的描述符；`len`、`cap` 以元素计，字归宿主的存储所有。
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Buffer {
    pub words: *mut u64,
    pub len: usize,
    pub cap: usize,
}

#[repr(C)]
pub(super) struct Operands {
    pub entry: usize,
    pub index: usize,
    pub born: u64,
    pub install: u64,
    pub key: u64,
    pub value: u64,
    pub output: *mut u64,
    pub input: *const u64,
}
