//! 构形：把执行形区域翻译成优化形函数。
//!
//! 执行形的槽是可以反复赋值的变量。构形把区域的每个槽、连同参数窗口的每一项（进入时的实参，
//! 之后不变，进入下层和帧状态要用）当作变量，按标准做法建 SSA：
//!
//! 1. 在执行形的步上做两遍数据流。规范活性分析给出挂起点要保存的活槽及局部根闭包；
//!    后向算优化形的活跃变量；
//!    挂起点把帧状态里的槽和整个参数窗口算作读，进入下层把没替换的窗口项算作读。
//! 2. 按控制流切基本块。跳转、分支、返回、调用、进入下层、挂起和带第二个出口的操作在优化形里是
//!    终结指令，也结束基本块。只有一条入边的块沿用前驱末尾的变量绑定；有多条入边的块为它之前
//!    活跃的变量开块参数。操作在边上写出的槽（调用结果、原样终结在该出口写的槽）是后继的前几个
//!    参数；后继是汇合块时另开一个只有跳转的落脚块收下它们。挂起点之后的块只从帧状态取输入：
//!    落脚处的参数依次是结果、帧状态里的槽、参数窗口，此前的值一个都不沿用。
//! 3. 按块的逆后序逐块翻译，块号按打印顺序分配。
//! 4. 去掉汇合块里平凡的参数（各入边给的都是同一个值），再按打印顺序给值编号。
//!
//! 算术和世界访问拆成优化形指令。算术的除和余先查除零；位置和世界的显式检查也保持参考执行器的顺序。
//! 可选探测在块内插入分支，只在成功边投影和加载，把结果合流后再继续。调用、进入下层、挂起按
//! 数据结构保留为终结指令，重叠门禁和计费按微操作拆在前面，位点是原操作的位点加微操作序号。
//! 其余操作原样包起来：读的槽取当前值作输入，写的槽绑定到原样指令的结果或出口后继的参数，没写的
//! 槽保持原来的值；原样指令的位点是原操作的位点，微操作序号由求值时按执行形的规则推出。
//!
//! 帧状态里的槽取规范活性分析的结果，包含恢复点的活槽及其追溯到的局部根。

use crate::{
    facts::{Facts, NoFacts, Record},
    ir::*,
    usage::{control, usage},
};
use faux_exec::{
    abi::{Fact, Id, Layout, Names, Ty},
    ir::{Builtin, IntArithmetic, Op as ExecOp, Program, Region, Site},
    model::Fault,
    number::{Number, NumericOp, Overflow},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    iter,
};

/// 构形整个会话：先过执行形检查，再逐区域构形。
pub fn module(program: &Program) -> Result<Module, String> {
    module_with(program, &NoFacts).map(|(module, _)| module)
}

/// 构形整个会话的读表版：每一步的字面量都写成装载时才定值的 [`Op::Literal`]，之后的遍无从
/// 依赖它的值，所以结果适用于任何只改了字面量的会话。构形自己补的常量照常写成 [`Op::Const`]。
pub fn open_module(program: &Program) -> Result<Module, String> {
    program.check()?;
    let suspending = suspending(program);
    let functions = program
        .regions
        .keys()
        .map(|id| {
            let mut shape = Shape::new(program, &suspending, id);
            shape.open = true;
            (id.clone(), shape.function_with(&NoFacts).0)
        })
        .collect();
    Ok(Module { config: program.config.clone(), functions })
}

/// 区域某一步的字面量平铺后的第 `leaf` 个叶，按 `program` 的执行形取值。
pub fn literal(program: &Program, region: &str, step: u32, leaf: u32) -> Value {
    let body = &program.regions[region];
    match &body.steps[step as usize].op {
        ExecOp::Int(_, number) => json!(number),
        ExecOp::Const(dst, value) => {
            let types = body.header.slots.iter().map(|(slot, ty)| (slot, ty));
            let params = body.header.signature.params.iter().map(|(name, ty)| (name, ty));
            let (_, ty) = types.chain(params).find(|(name, _)| *name == dst).expect("字面量写到已声明的槽");
            let Ty::Value(layout) = ty else { unreachable!("字面量写到值槽") };
            let mut leaves = vec![];
            assert!(literal_leaves(program, layout, value, &mut leaves), "拆成叶的字面量是平铺的");
            leaves.swap_remove(leaf as usize)
        }
        _ => unreachable!("装载时定值的字面量来自常量步"),
    }
}

/// 字面量按布局平铺成各叶的值；含和型或不能平铺时不拆。
fn literal_leaves(program: &Program, layout: &str, value: &Value, out: &mut Vec<Value>) -> bool {
    match &program.config.layouts[layout] {
        Layout::Record(fields) => fields
            .iter()
            .all(|(field, ty)| literal_leaves(program, ty, &value[field], out)),
        Layout::Sum(_)
        | Layout::Array(_)
        | Layout::Map(..)
        | Layout::FixedArray(..)
        | Layout::SaveTicket => false,
        _ => {
            out.push(value.clone());
            true
        }
    }
}

/// 构形整个会话，并记录每个区域取用的事实。
pub fn module_with(
    program: &Program,
    facts: &dyn Facts,
) -> Result<(Module, Names<Record>), String> {
    program.check()?;
    let suspending = suspending(program);
    let mut functions = Names::new();
    let mut recorded = Names::new();
    for id in program.regions.keys() {
        let (function, record) = Shape::new(program, &suspending, id).function_with(facts);
        functions.insert(id.clone(), function);
        recorded.insert(id.clone(), record);
    }
    Ok((
        Module {
        config: program.config.clone(),
        functions,
        },
        recorded,
    ))
}

/// 构形一个区域；`program` 须已通过执行形检查。
pub fn function(program: &Program, id: &str) -> Function {
    function_with(program, id, &NoFacts).0
}

/// 构形一个区域，并记录它取用的事实。
pub fn function_with(program: &Program, id: &str, facts: &dyn Facts) -> (Function, Record) {
    Shape::new(program, &suspending(program), id).function_with(facts)
}

/// 可能挂起的区域：含 `Yield`，或调用、进入的下层可能挂起。
fn suspending(program: &Program) -> BTreeSet<Id> {
    let mut found = BTreeSet::new();
    loop {
        let before = found.len();
        for (id, region) in &program.regions {
            let suspends = region.steps.iter().any(|step| match &step.op {
                ExecOp::Yield => true,
                ExecOp::Call(_, callee, _) => found.contains(callee),
                ExecOp::Next(..) => found.contains(region.header.lower.as_ref().unwrap()),
                _ => false,
            });
            if suspends {
                found.insert(id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// 构形时的变量：区域的一个槽，或参数窗口的一项。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Var {
    Slot(Id),
    Window(Id),
}

/// 变量当前由哪些值承载（平铺值按叶展开）。
type Env = BTreeMap<Var, Vec<ValueId>>;

/// 执行形的一条控制流边。
struct Edge {
    target: usize,
    /// 操作在这条边上写出、在后继开头作为块参数到达的槽，按输出顺序。
    outputs: Vec<Id>,
    /// 挂起点之后：后继的输入全部取自帧状态。
    suspend: bool,
}

/// 在优化形里是终结指令的操作：控制操作、带第二个出口的操作，以及没有后继的 `Todo`。
fn terminal(op: &ExecOp) -> bool {
    control(op) || usage(op).second.is_some() || *op == ExecOp::Todo
}

/// 原操作读的槽。
fn reads(op: &ExecOp) -> Vec<&Id> {
    usage(op).reads
}

/// 同一节点上第 `ordinal` 个微操作的位点。
fn micro(site: &Site, ordinal: u32) -> Site {
    Site {
        node: site.node.clone(),
        ordinal: site.ordinal + ordinal,
    }
}

fn at(site: Site) -> Option<At> {
    Some(At {
        site,
        frame: FrameId(0),
    })
}

fn float(number: Number) -> bool {
    matches!(number, Number::F32 | Number::F64)
}

fn word(number: Number) -> Type {
    Type::Word(Scalar::Number(number))
}

const BOOL: Type = Type::Word(Scalar::Bool);
const I32: Type = Type::Word(Scalar::Number(Number::Integer {
    bits: 32,
    signed: true,
    overflow: Overflow::Check,
}));
const LENGTH: Type = Type::Word(Scalar::Number(Number::Integer {
    bits: 64,
    signed: false,
    overflow: Overflow::Check,
}));

fn compare(op: NumericOp) -> Cmp {
    match op {
        NumericOp::Eq => Cmp::Eq,
        NumericOp::Ne => Cmp::Ne,
        NumericOp::Lt => Cmp::Lt,
        NumericOp::Le => Cmp::Le,
        NumericOp::Gt => Cmp::Gt,
        NumericOp::Ge => Cmp::Ge,
        _ => unreachable!(),
    }
}

fn arithmetic(op: NumericOp) -> ArithOp {
    match op {
        NumericOp::Add => ArithOp::Add,
        NumericOp::Sub => ArithOp::Sub,
        NumericOp::Mul => ArithOp::Mul,
        NumericOp::Div => ArithOp::Div,
        NumericOp::Rem => ArithOp::Rem,
        NumericOp::Shl => ArithOp::Shl,
        NumericOp::Shr => ArithOp::Shr,
        _ => unreachable!(),
    }
}

fn float_op(op: NumericOp) -> FloatOp {
    match op {
        NumericOp::Add => FloatOp::Add,
        NumericOp::Sub => FloatOp::Sub,
        NumericOp::Mul => FloatOp::Mul,
        NumericOp::Div => FloatOp::Div,
        NumericOp::Rem => FloatOp::Rem,
        _ => unreachable!(),
    }
}

/// 一个区域的静态形状：控制流、每步的读写、规范帧状态、活跃变量、基本块。
struct Shape<'a> {
    program: &'a Program,
    id: &'a str,
    /// 读表版：字面量不写进优化形。
    open: bool,
    region: &'a Region,
    /// 槽和参数的类型。
    types: Names<Ty>,
    /// 参数名按名字排序：参数窗口和帧状态都按这个顺序。
    window: Vec<Id>,
    /// 位点文本 → 步序，解析跳转目标用。
    positions: BTreeMap<String, usize>,
    edges: Vec<Vec<Edge>>,
    /// 只有一个出口的操作在块内写的槽。
    writes: Vec<Vec<Id>>,
    /// 参考执行器从槽表里移走的槽：交出的存档票。
    removed: Vec<Vec<Id>>,
    /// 挂起点的帧状态里的槽，按名字排序。
    saved: Vec<Vec<Id>>,
    /// 每步之前活跃的变量。
    live: Vec<BTreeSet<Var>>,
    /// 各基本块的第一步，按步序。
    starts: Vec<usize>,
    /// 每步所在的基本块。
    block_of: Vec<usize>,
    /// 每步之前必来自世界的位置槽与数组游标。
    world: Vec<BTreeSet<Id>>,
    /// 各基本块的入边数，不算函数入口。
    incoming: Vec<usize>,
    /// 只有一条入边的块：入边来自哪个块的第几个出口。
    source: BTreeMap<usize, (usize, usize)>,
}

impl<'a> Shape<'a> {
    fn new(program: &'a Program, suspending: &BTreeSet<Id>, id: &'a str) -> Self {
        let region = &program.regions[id];
        let header = &region.header;
        let types: Names<Ty> = header
            .slots
            .iter()
            .map(|(slot, ty)| (slot.clone(), ty.clone()))
            .chain(header.signature.params.iter().cloned())
            .collect();
        let window: Vec<Id> = header
            .signature
            .params
            .iter()
            .map(|(param, _)| param.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut shape = Self {
            program,
            id,
            open: false,
            region,
            types,
            window,
            positions: region
                .steps
                .iter()
                .enumerate()
                .map(|(pc, step)| (step.site.to_string(), pc))
                .collect(),
            edges: vec![],
            writes: vec![],
            removed: vec![],
            saved: vec![],
            live: vec![],
            starts: vec![],
            block_of: vec![],
            world: vec![],
            incoming: vec![],
            source: BTreeMap::new(),
        };
        let steps = &region.steps;
        let liveness = faux_exec::live::analyze(program, region);
        shape.edges = (0..steps.len())
            .map(|pc| shape.step_edges(pc, suspending))
            .collect();
        // 终结指令在边上写槽，其余操作在块内写。
        shape.writes = steps
            .iter()
            .map(|step| match terminal(&step.op) {
                true => vec![],
                false => usage(&step.op).writes.into_iter().cloned().collect(),
            })
            .collect();
        shape.removed = steps.iter().map(|step| shape.consumed(&step.op)).collect();
        shape.saved = (0..steps.len())
            .map(|pc| liveness.saved(pc).iter().cloned().collect())
            .collect();
        shape.analyze();
        shape.world_flow();
        shape.blocks();
        shape
    }

    /// 位置来源取保守的 must-world 数据流；参数来源未知，局部根及其投影不属于世界。
    fn world_flow(&mut self) {
        let steps = &self.region.steps;
        let mut states: Vec<Option<BTreeSet<Id>>> = vec![None; steps.len()];
        states[0] = Some(BTreeSet::new());
        // 状态只减不增，传递单调，只重算入口变了的步，与整遍反复扫到的不动点相同。
        let mut pending = BTreeSet::from([0]);
        while let Some(pc) = pending.pop_first() {
            let mut kept = states[pc].clone().unwrap();
            for slot in &self.removed[pc] {
                kept.remove(slot);
            }
            let normal = if usage(&steps[pc].op).second.is_none() {
                self.writes[pc].as_slice()
            } else {
                &[]
            };
            for edge in &self.edges[pc] {
                let mut out = kept.clone();
                for slot in normal.iter().chain(&edge.outputs) {
                    if self.world_output(&steps[pc].op, slot, &kept) {
                        out.insert(slot.clone());
                    } else {
                        out.remove(slot);
                    }
                }
                let changed = match &mut states[edge.target] {
                    Some(old) => {
                        let before = old.len();
                        old.retain(|slot| out.contains(slot));
                        old.len() != before
                    }
                    first => {
                        *first = Some(out);
                        true
                    }
                };
                if changed {
                    pending.insert(edge.target);
                }
            }
        }
        self.world = states.into_iter().map(Option::unwrap_or_default).collect();
    }

    /// 按键访问表而键不是一个编号字的操作：整数和注册表编号之外的键由运行时按规范编码
    /// 处理，中端原样保留。
    fn keyed_raw(&self, op: &ExecOp) -> bool {
        let map = match op {
            ExecOp::Key(_, map, _) | ExecOp::ProbeIndex(_, map, _) | ExecOp::Put(map, ..) | ExecOp::Remove(map, _) => map,
            ExecOp::Builtin(_, Builtin::MapRemove, args, _) => &args[0],
            _ => return false,
        };
        match &self.program.config.layouts[self.place_layout(map)] {
            Layout::Map(key, _) => !matches!(self.program.config.layouts[key], Layout::I32 | Layout::RegistryId(_)),
            _ => false,
        }
    }

    fn world_output(&self, op: &ExecOp, slot: &str, world: &BTreeSet<Id>) -> bool {
        if !matches!(
            self.types[slot],
            Ty::Inout(_) | Ty::ReadOnly(_) | Ty::ArrayCursor(..)
        ) {
            return false;
        }
        match op {
            ExecOp::Local(..) | ExecOp::ReadOnlyLocal(..) => false,
            ExecOp::Copy(_, src)
            | ExecOp::Field(_, src, _)
            | ExecOp::Case(_, src, _)
            | ExecOp::Index(_, src, _)
            | ExecOp::Key(_, src, _)
            | ExecOp::KeyPlace(_, src, _)
            | ExecOp::BorrowRead(_, src)
            | ExecOp::IntegerRepr(_, src)
            | ExecOp::ProbePlace(_, src, ..)
            | ExecOp::OpenArray(_, src, _) => world.contains(src),
            ExecOp::AdvanceArray(cursor, _, _) => world.contains(cursor),
            ExecOp::Resource(..)
            | ExecOp::Component(..)
            | ExecOp::EntityComponent(..)
            | ExecOp::ProbeComponentPlace(..)
            | ExecOp::Row(..)
            | ExecOp::AdvanceQuery(..) => true,
            _ => false,
        }
    }

    /// 记录会随扩展改变的整份值布局；内建 unit 不可扩展。
    fn value_composites(&self) -> BTreeSet<Id> {
        let mut out = BTreeSet::new();
        for (param, _) in &self.region.header.signature.params {
            if let Some(Ty::Value(layout)) = self.types.get(param)
                && self.composite(layout)
            {
                out.insert(layout.clone());
            }
        }
        for step in &self.region.steps {
            match &step.op {
                ExecOp::OpenInputs(_, layout) | ExecOp::OpenFrozen(_, layout, _) => {
                    if self.composite(layout) {
                        out.insert(layout.clone());
                    }
                }
                _ => {}
            }
            for slot in reads(&step.op).into_iter().chain(usage(&step.op).writes) {
                if let Some(Ty::Value(layout)) = self.types.get(slot)
                    && self.composite(layout)
                {
                    out.insert(layout.clone());
                }
            }
        }
        out
    }

    fn composite(&self, layout: &str) -> bool {
        match &self.program.config.layouts[layout] {
            Layout::Record(fields) => !fields.is_empty() || layout != "unit",
            Layout::Sum(_) => true,
            _ => false,
        }
    }

    fn layout(&self, slot: &str) -> &str {
        match &self.types[slot] {
            Ty::Value(layout) => layout,
            _ => unreachable!("{slot} 不是值槽"),
        }
    }

    fn place_layout(&self, slot: &str) -> &Id {
        match &self.types[slot] {
            Ty::Inout(layout) | Ty::ReadOnly(layout) => layout,
            _ => unreachable!("{slot} 不是位置槽"),
        }
    }

    fn number(&self, slot: &str) -> Option<Number> {
        Number::of(&self.program.config.layouts[self.layout(slot)])
    }

    fn ticket(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Value(layout) if self.program.config.layouts[layout] == Layout::SaveTicket)
    }

    /// 参考执行器在这一步从槽表里移走的槽。
    fn consumed(&self, op: &ExecOp) -> Vec<Id> {
        match op {
            ExecOp::Builtin(_, Builtin::WriteSave, args, _) => vec![args[0].clone()],
            ExecOp::Local(_, src) | ExecOp::ReadOnlyLocal(_, src)
                if self.ticket(&self.types[src]) =>
            {
                vec![src.clone()]
            }
            ExecOp::Call(_, _, args) | ExecOp::Next(_, args) => {
                let target = match op {
                    ExecOp::Call(_, callee, _) => callee,
                    _ => self.region.header.lower.as_ref().unwrap(),
                };
                self.program.regions[target]
                    .header
                    .signature
                    .params
                    .iter()
                    .filter(|(_, ty)| self.ticket(ty))
                    .map(|(param, _)| args[param].clone())
                    .collect()
            }
            _ => vec![],
        }
    }

    fn step_edges(&self, pc: usize, suspending: &BTreeSet<Id>) -> Vec<Edge> {
        use ExecOp::*;
        let op = &self.region.steps[pc].op;
        let usage = usage(op);
        let next = |outputs: Vec<&Id>, suspend| Edge {
            target: pc + 1,
            outputs: outputs.into_iter().cloned().collect(),
            suspend,
        };
        let to = |site: &str, outputs: Vec<&Id>| Edge {
            target: self.positions[site],
            outputs: outputs.into_iter().cloned().collect(),
            suspend: false,
        };
        match op {
            Jump(site) | Back(site) => vec![to(site, vec![])],
            Branch(_, yes, no) => vec![to(yes, vec![]), to(no, vec![])],
            Return(_) | Todo => vec![],
            Call(_, callee, _) => vec![next(usage.writes, suspending.contains(callee))],
            Next(..) => {
                let lower = self.region.header.lower.as_ref().unwrap();
                vec![next(usage.writes, suspending.contains(lower))]
            }
            Yield => vec![next(vec![], true)],
            _ => match usage.second {
                Some(second) => vec![next(usage.writes, false), to(second.target, second.writes)],
                None => vec![next(vec![], false)],
            },
        }
    }

    /// 帧状态已由规范活性分析给出；这里计算优化形的活跃变量。
    fn analyze(&mut self) {
        let steps = &self.region.steps;
        let uses: Vec<BTreeSet<Var>> = (0..steps.len())
            .map(|pc| {
                let op = &steps[pc].op;
                let mut uses: BTreeSet<Var> = reads(op)
                    .into_iter()
                    .map(|slot| Var::Slot(slot.clone()))
                    .collect();
                if self.edges[pc].iter().any(|edge| edge.suspend) {
                    uses.extend(self.frame_vars(pc));
                }
                if let ExecOp::Next(_, args) = op {
                    uses.extend(
                        self.window
                            .iter()
                            .filter(|param| !args.contains_key(*param))
                            .map(|param| Var::Window(param.clone())),
                    );
                }
                uses
            })
            .collect();
        self.live = vec![BTreeSet::new(); steps.len()];
        let mut predecessors = vec![vec![]; steps.len()];
        for (pc, edges) in self.edges.iter().enumerate() {
            for edge in edges {
                predecessors[edge.target].push(pc);
            }
        }
        // 自后向前，后继的活跃集变了才重算。
        let mut pending: BTreeSet<usize> = (0..steps.len()).collect();
        while let Some(pc) = pending.pop_last() {
            let mut live = uses[pc].clone();
            for edge in &self.edges[pc] {
                for var in &self.live[edge.target] {
                    let written = matches!(var, Var::Slot(slot)
                        if self.writes[pc].contains(slot) || edge.outputs.contains(slot));
                    if !written {
                        live.insert(var.clone());
                    }
                }
            }
            if live != self.live[pc] {
                self.live[pc] = live;
                pending.extend(&predecessors[pc]);
            }
        }
    }

    /// 挂起点的帧状态依次承载的变量：帧状态里的槽，然后是整个参数窗口。
    fn frame_vars(&self, pc: usize) -> impl Iterator<Item = Var> + '_ {
        self.saved[pc]
            .iter()
            .map(|slot| Var::Slot(slot.clone()))
            .chain(self.window.iter().map(|param| Var::Window(param.clone())))
    }

    fn blocks(&mut self) {
        let steps = &self.region.steps;
        let mut leader = vec![false; steps.len()];
        leader[0] = true;
        for pc in 0..steps.len() {
            if terminal(&steps[pc].op) {
                if pc + 1 < steps.len() {
                    leader[pc + 1] = true;
                }
                for edge in &self.edges[pc] {
                    leader[edge.target] = true;
                }
            }
        }
        self.starts = (0..steps.len()).filter(|&pc| leader[pc]).collect();
        self.block_of = (0..steps.len())
            .map(|pc| self.starts.partition_point(|&start| start <= pc) - 1)
            .collect();
        self.incoming = vec![0; self.starts.len()];
        for block in 0..self.starts.len() {
            for (index, edge) in self.edges[self.last(block)].iter().enumerate() {
                let target = self.block_of[edge.target];
                self.incoming[target] += 1;
                self.source.insert(target, (block, index));
            }
        }
        self.source
            .retain(|&block, _| block != 0 && self.incoming[block] == 1);
    }

    fn last(&self, block: usize) -> usize {
        self.starts
            .get(block + 1)
            .map_or(self.region.steps.len(), |&next| next)
            - 1
    }

    /// 有多条入边的块；入口块有入边时，函数入口另算一条。
    fn join(&self, block: usize) -> bool {
        self.incoming[block] >= 2 || block == 0 && self.incoming[0] >= 1
    }

    fn ty(&self, var: &Var) -> &Ty {
        match var {
            Var::Slot(name) | Var::Window(name) => &self.types[name],
        }
    }

    /// 承载一个槽的值的类型：平铺值按叶展开，其余一个。
    fn leaves(&self, ty: &Ty) -> Vec<Type> {
        match ty {
            Ty::Value(layout) => self
                .words(layout)
                .unwrap_or_else(|| vec![Type::Opaque(ty.clone())]),
            Ty::Inout(layout) => vec![Type::Place(Access::Inout, layout.clone())],
            Ty::ReadOnly(layout) => vec![Type::Place(Access::ReadOnly, layout.clone())],
            _ => vec![Type::Opaque(ty.clone())],
        }
    }

    /// 平铺成字的布局的叶，顺序同原生后端的字平铺：记录按字段名，和型是分支编号加最宽分支那么多
    /// 个裸字。含数组、表或存档票的布局不平铺。
    fn words(&self, layout: &str) -> Option<Vec<Type>> {
        Some(match &self.program.config.layouts[layout] {
            Layout::Record(fields) => {
                let mut words = vec![];
                for ty in fields.values() {
                    words.extend(self.words(ty)?);
                }
                words
            }
            Layout::Sum(arms) => {
                let mut width = 0;
                for ty in arms.values() {
                    width = width.max(self.words(ty)?.len());
                }
                iter::once(Type::Word(Scalar::Tag(layout.into())))
                    .chain(iter::repeat_n(Type::Bits, width))
                    .collect()
            }
            Layout::Array(_)
            | Layout::Map(..)
            | Layout::FixedArray(..)
            | Layout::SaveTicket => return None,
            _ => vec![Type::Word(self.scalar(layout))],
        })
    }

    fn scalar(&self, layout: &str) -> Scalar {
        match &self.program.config.layouts[layout] {
            Layout::Bool => Scalar::Bool,
            Layout::Entity => Scalar::Entity,
            Layout::Text => Scalar::Text,
            Layout::Snapshot => Scalar::Snapshot,
            Layout::RegistryId(_) => Scalar::Registry(layout.into()),
            other => Scalar::Number(Number::of(other).unwrap()),
        }
    }

    /// 常量拆成各叶的字常量；叶不全是字（含和型或不能平铺）时不拆。
    fn constant(&self, layout: &str, value: &Value) -> Option<Vec<(Type, Value)>> {
        let mut leaves = vec![];
        literal_leaves(self.program, layout, value, &mut leaves)
            .then(|| self.words(layout).unwrap().into_iter().zip(leaves).collect())
    }

    /// 本区域的计费类别：区域头有归属时计燃料，否则沿袭入口。
    fn class(&self) -> ChargeClass {
        if self.region.header.owner.is_some() {
            ChargeClass::Owned
        } else {
            ChargeClass::Inherited
        }
    }

    /// 这条边需要后继另开参数：边上写出的值有叶，或者是挂起点之后。
    fn special(&self, edge: &Edge) -> bool {
        edge.suspend
            || edge
                .outputs
                .iter()
                .any(|slot| !self.leaves(&self.types[slot]).is_empty())
    }

    /// 第 `block` 块第 `index` 个出口需要落脚块：边上有值到达，而后继是汇合块。
    fn lands(&self, block: usize, index: usize) -> bool {
        let edge = &self.edges[self.last(block)][index];
        self.special(edge) && self.join(self.block_of[edge.target])
    }

    /// 基本块的逆后序；先走后面的后继，使顺序接近步序。
    fn order(&self) -> Vec<usize> {
        let successors = |block: usize| -> Vec<usize> {
            self.edges[self.last(block)]
                .iter()
                .map(|edge| self.block_of[edge.target])
                .collect()
        };
        let mut seen = vec![false; self.starts.len()];
        let mut post = vec![];
        let mut stack = vec![(0, successors(0))];
        seen[0] = true;
        while let Some((block, rest)) = stack.last_mut() {
            match rest.pop() {
                Some(next) if !seen[next] => {
                    seen[next] = true;
                    stack.push((next, successors(next)));
                }
                Some(_) => {}
                None => {
                    post.push(*block);
                    stack.pop();
                }
            }
        }
        post.reverse();
        post
    }

    fn function_with(&self, facts: &dyn Facts) -> (Function, Record) {
        let mut pieces = vec![];
        if self.incoming[0] > 0 {
            pieces.push(Piece::Entry);
        }
        for block in self.order() {
            pieces.push(Piece::Body(block));
            for index in 0..self.edges[self.last(block)].len() {
                if self.lands(block, index) {
                    pieces.push(Piece::Landing(block, index));
                }
            }
        }
        if self.region.steps.iter().any(|step| step.op == ExecOp::Todo) {
            pieces.push(Piece::Stuck);
        }
        let ids: BTreeMap<Piece, BlockId> = pieces
            .iter()
            .enumerate()
            .map(|(index, piece)| (*piece, BlockId(index as u32)))
            .collect();
        let mut writer = Writer {
            shape: self,
            ids,
            values: 0,
            ends: vec![None; self.starts.len()],
            blocks: vec![],
            next_block: pieces.len() as u32,
            record: Record::default(),
        };
        for layout in self.value_composites() {
            writer.record.note(Fact::Whole(layout));
        }
        for step in &self.region.steps {
            if let Some(fact) = facts.site_fact(&step.site) {
                writer.record.site(step.site.to_string(), fact);
            }
            match &step.op {
                ExecOp::Call(_, callee, _) => {
                    if let Some(fact) = facts.callee(callee) {
                        writer.record.note(fact);
                    }
                }
                ExecOp::Next(..) => {
                    if let Some(lower) = &self.region.header.lower
                        && let Some(fact) = facts.callee(lower)
                    {
                        writer.record.note(fact);
                    }
                }
                _ => {}
            }
        }
        for &piece in &pieces {
            let block = writer.piece(piece);
            writer.blocks.push(block);
        }
        let joins = pieces
            .iter()
            .filter(|piece| matches!(piece, Piece::Body(block) if self.join(*block)))
            .map(|piece| writer.ids[piece])
            .collect();
        let mut blocks = writer.blocks;
        prune(&mut blocks, &joins);
        renumber(&mut blocks);
        let identity =
            if !writer.record.folds() && facts.get(&Fact::Shape(self.id.into())).is_some() {
                Fact::Shape(self.id.into())
            } else {
                Fact::Region(self.id.into())
            };
        writer.record.identity(identity);
        let function = Function {
            header: self.region.header.clone(),
            frames: vec![InlineFrame {
                region: self.id.into(),
                caller: None,
                layer: false,
                owner: self.region.header.owner.clone(),
            }],
            blocks,
        };
        (function, writer.record)
    }
}

/// 终结指令的各跳转目标。
fn targets(term: &mut Term) -> Vec<&mut Target> {
    match term {
        Term::Br(_, yes, no) => vec![yes, no],
        Term::Jump(next)
        | Term::Yield { next, .. }
        | Term::Call { next, .. }
        | Term::Next { next, .. } => vec![next],
        Term::Ret(_) => vec![],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![&mut normal.target, &mut exhausted.target],
    }
}

/// 构形产生的指令里每一处值的使用。
fn uses(block: &mut Block) -> Vec<&mut ValueId> {
    let mut found: Vec<&mut ValueId> = vec![];
    for inst in &mut block.body {
        match &mut inst.op {
            Op::Const(_)
            | Op::Literal(..)
            | Op::Charge(_)
            | Op::Resource(_)
            | Op::Spawn
            | Op::Snapshot
            | Op::EnterInline(_)
            | Op::LeaveInline(_) => {}
            Op::Icmp(_, left, right)
            | Op::OvArith(_, left, right)
            | Op::Arith(_, _, left, right)
            | Op::EqBits(left, right)
            | Op::Fcmp(_, left, right)
            | Op::Farith(_, left, right)
            | Op::IndexInBounds(left, right, _)
            | Op::HasKey(left, right)
            | Op::ProjIndex(left, right)
            | Op::ProjKey(left, right)
            | Op::Remove(left, right)
            | Op::Erase(left, right) => found.extend([left, right]),
            Op::Fconvert(value)
            | Op::FitI32(value)
            | Op::NarrowI32(value)
            | Op::BorrowRead(value)
            | Op::Check(_, value)
            | Op::IsCase(value, _)
            | Op::Valid(value)
            | Op::CanTakeLocal(value)
            | Op::Len(value)
            | Op::Tag(value)
            | Op::Load(value)
            | Op::ProjField(value, _)
            | Op::ProjCase(value, _)
            | Op::Installed(value, _)
            | Op::Alive(value)
            | Op::Component(value, _)
            | Op::TakeLocal(value)
            | Op::Sort(value)
            | Op::Clear(value)
            | Op::Pop(value)
            | Op::Destroy(value)
            | Op::Detach(value, _) => found.push(value),
            Op::Select(test, yes, no) => found.extend([test, yes, no]),
            Op::Disjoint(values) | Op::Local(values) => found.extend(values),
            Op::PackOptional(values) => found.extend(values.iter_mut().flatten()),
            Op::Store(place, values)
            | Op::Push(place, values)
            | Op::ArrayContains(place, values)
            | Op::Attach(place, _, values) => {
                found.push(place);
                found.extend(values);
            }
            Op::Insert(place, key, values) | Op::Put(place, key, values) => {
                found.extend([place, key]);
                found.extend(values);
            }
            Op::Schedule { args, delay, .. } => {
                found.extend(args.values_mut().flatten());
                found.push(delay);
            }
            Op::RawOp { raw, .. } => found.extend(raw.inputs.values_mut().flatten()),
            other => unreachable!("构形不产生 {other:?}"),
        }
    }
    fn state(state: &mut FrameState) -> impl Iterator<Item = &mut ValueId> {
        state
            .slots
            .values_mut()
            .chain(state.window.values_mut())
            .flatten()
    }
    match &mut block.end.term {
        Term::Br(test, yes, no) => {
            found.push(test);
            found.extend(yes.args.iter_mut().chain(&mut no.args));
        }
        Term::Jump(next) => found.extend(&mut next.args),
        Term::Ret(values) => found.extend(values),
        Term::Yield { state: frame, next } => {
            found.extend(state(frame));
            found.extend(&mut next.args);
        }
        Term::Call {
            args: values,
            state: frame,
            next,
            ..
        }
        | Term::Next {
            window: values,
            state: frame,
            next,
            ..
        } => {
            found.extend(values.values_mut().flatten());
            if let Some(frame) = frame {
                found.extend(state(frame));
            }
            found.extend(&mut next.args);
        }
        Term::RawTerm {
            raw,
            normal,
            exhausted,
        } => {
            found.extend(raw.inputs.values_mut().flatten());
            found.extend(
                normal
                    .target
                    .args
                    .iter_mut()
                    .chain(&mut exhausted.target.args),
            );
        }
    }
    found
}

/// 去掉汇合块里平凡的参数：除它自己以外，所有入边给的都是同一个值。逐轮去掉，直到没有。
/// 汇合块的参数都承载活跃变量，不含边上写出的值，所以入边实参与参数一一对应。
fn prune(blocks: &mut [Block], joins: &BTreeSet<BlockId>) {
    loop {
        let mut incoming: BTreeMap<BlockId, Vec<Vec<ValueId>>> = BTreeMap::new();
        for block in blocks.iter_mut() {
            for target in targets(&mut block.end.term) {
                if joins.contains(&target.block) {
                    incoming
                        .entry(target.block)
                        .or_default()
                        .push(target.args.clone());
                }
            }
        }
        let mut removed: BTreeMap<BlockId, BTreeSet<usize>> = BTreeMap::new();
        let mut replaced: BTreeMap<ValueId, ValueId> = BTreeMap::new();
        for block in blocks.iter() {
            let Some(edges) = incoming.get(&block.id) else {
                continue;
            };
            for (index, (param, _)) in block.params.iter().enumerate() {
                let mut others = edges
                    .iter()
                    .map(|args| args[index])
                    .filter(|arg| arg != param);
                let first = others.next().unwrap();
                if others.all(|arg| arg == first) {
                    removed.entry(block.id).or_default().insert(index);
                    replaced.insert(*param, first);
                }
            }
        }
        if replaced.is_empty() {
            return;
        }
        let resolve = |mut value: ValueId| {
            while let Some(&next) = replaced.get(&value) {
                value = next;
            }
            value
        };
        for block in blocks.iter_mut() {
            if let Some(indices) = removed.get(&block.id) {
                let mut index = 0;
                block.params.retain(|_| {
                    index += 1;
                    !indices.contains(&(index - 1))
                });
            }
            for target in targets(&mut block.end.term) {
                if let Some(indices) = removed.get(&target.block) {
                    let mut index = 0;
                    target.args.retain(|_| {
                        index += 1;
                        !indices.contains(&(index - 1))
                    });
                }
            }
            for value in uses(block) {
                *value = resolve(*value);
            }
        }
    }
}

/// 按打印顺序重新给块和值编号。
fn renumber(blocks: &mut [Block]) {
    let ids: BTreeMap<_, _> = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| (block.id, BlockId(index as u32)))
        .collect();
    let mut numbers = BTreeMap::new();
    for block in blocks.iter_mut() {
        let defined = block
            .params
            .iter_mut()
            .chain(block.body.iter_mut().flat_map(|inst| &mut inst.results));
        for (value, _) in defined {
            let number = ValueId(numbers.len() as u32);
            numbers.insert(*value, number);
            *value = number;
        }
    }
    for block in blocks.iter_mut() {
        block.id = ids[&block.id];
        for target in targets(&mut block.end.term) {
            target.block = ids[&target.block];
        }
        for value in uses(block) {
            *value = numbers[value];
        }
    }
}

/// 优化形里的一个块：单独的函数入口、一个执行形基本块、某条边的落脚块，或 `Todo` 之后的死块。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    Entry,
    Body(usize),
    Landing(usize, usize),
    /// 执行形的 `Todo` 总是失败、没有后继；块必须以终结指令结束，就跳进这个只跳回自己的块。
    Stuck,
}

/// 正在翻译的块。
struct Open {
    id: BlockId,
    params: Vec<(ValueId, Type)>,
    env: Env,
    body: Vec<Inst>,
}

impl Open {
    fn close(&mut self, term: Term, at: Option<At>) -> Block {
        Block {
            id: self.id,
            params: std::mem::take(&mut self.params),
            body: std::mem::take(&mut self.body),
            end: Terminator { term, at },
        }
    }
}

struct Writer<'s, 'a> {
    shape: &'s Shape<'a>,
    ids: BTreeMap<Piece, BlockId>,
    /// 已分配的值的个数。
    values: u32,
    /// 各执行形基本块末尾（终结指令写出之前）的变量绑定。
    ends: Vec<Option<Env>>,
    blocks: Vec<Block>,
    next_block: u32,
    record: Record,
}

impl<'a> Writer<'_, 'a> {
    fn fresh(&mut self) -> ValueId {
        self.values += 1;
        ValueId(self.values - 1)
    }

    fn fresh_block(&mut self) -> BlockId {
        let id = BlockId(self.next_block);
        self.next_block += 1;
        id
    }

    /// 为变量开块参数。
    fn param(&mut self, open: &mut Open, var: Var) {
        let shape = self.shape;
        let values = shape
            .leaves(shape.ty(&var))
            .into_iter()
            .map(|ty| {
                let value = self.fresh();
                open.params.push((value, ty));
                value
            })
            .collect();
        open.env.insert(var, values);
    }

    fn emit(&mut self, open: &mut Open, types: Vec<Type>, op: Op, at: Option<At>) -> Vec<ValueId> {
        let results: Vec<(ValueId, Type)> =
            types.into_iter().map(|ty| (self.fresh(), ty)).collect();
        let values = results.iter().map(|(value, _)| *value).collect();
        open.body.push(Inst { results, op, at });
        values
    }

    fn pure(&mut self, open: &mut Open, ty: Type, op: Op) -> ValueId {
        self.emit(open, vec![ty], op, None)[0]
    }

    fn check(&mut self, open: &mut Open, fault: Fault, test: ValueId, site: Site) {
        self.emit(open, vec![], Op::Check(fault, test), at(site));
    }

    fn charge(&mut self, open: &mut Open, class: ChargeClass, site: Site) {
        self.emit(open, vec![], Op::Charge(class), at(site));
    }

    fn get(open: &Open, slot: &Id) -> Vec<ValueId> {
        open.env[&Var::Slot(slot.clone())].clone()
    }

    /// 单个字的槽。
    fn scalar(open: &Open, slot: &Id) -> ValueId {
        let values = &open.env[&Var::Slot(slot.clone())];
        assert_eq!(values.len(), 1, "{slot} 不是单个字");
        values[0]
    }

    fn set(open: &mut Open, slot: &Id, values: Vec<ValueId>) {
        open.env.insert(Var::Slot(slot.clone()), values);
    }

    /// 把一列值依次绑定到各槽（平铺值按叶展开）。
    fn bind(&self, open: &mut Open, slots: &[Id], values: &[ValueId]) {
        let mut rest = values;
        for slot in slots {
            let width = self.shape.leaves(&self.shape.types[slot]).len();
            let (head, tail) = rest.split_at(width);
            Self::set(open, slot, head.to_vec());
            rest = tail;
        }
        assert!(rest.is_empty());
    }

    fn piece(&mut self, piece: Piece) -> Block {
        let shape = self.shape;
        let mut open = Open {
            id: self.ids[&piece],
            params: vec![],
            env: Env::new(),
            body: vec![],
        };
        let end = match piece {
            Piece::Stuck => Term::Jump(Target {
                block: self.ids[&piece],
                args: vec![],
            }),
            Piece::Entry => {
                self.entry(&mut open);
                Term::Jump(self.join_target(&open.env, 0))
            }
            Piece::Landing(block, index) => {
                self.receive(&mut open, block, index);
                let edge = &shape.edges[shape.last(block)][index];
                Term::Jump(self.join_target(&open.env, shape.block_of[edge.target]))
            }
            Piece::Body(block) => {
                if block == 0 && shape.incoming[0] == 0 {
                    self.entry(&mut open);
                } else if shape.join(block) {
                    for var in &shape.live[shape.starts[block]] {
                        self.param(&mut open, var.clone());
                    }
                } else {
                    let (from, index) = shape.source[&block];
                    self.receive(&mut open, from, index);
                }
                let last = shape.last(block);
                for pc in shape.starts[block]..last {
                    self.step(&mut open, pc);
                }
                return self.finish(open, block);
            }
        };
        open.close(end, None)
    }

    /// 函数入口：参数按签名顺序，同时是参数槽和参数窗口的值。
    fn entry(&mut self, open: &mut Open) {
        for (param, _) in &self.shape.region.header.signature.params {
            self.param(open, Var::Slot(param.clone()));
            let values = Self::get(open, param);
            open.env.insert(Var::Window(param.clone()), values);
        }
    }

    /// 收下第 `block` 块第 `index` 个出口带来的值：边上写出的槽，挂起点之后另加帧状态。
    fn receive(&mut self, open: &mut Open, block: usize, index: usize) {
        let shape = self.shape;
        let pc = shape.last(block);
        let edge = &shape.edges[pc][index];
        if !edge.suspend {
            open.env = self.ends[block].clone().unwrap();
        }
        for slot in &edge.outputs {
            self.param(open, Var::Slot(slot.clone()));
        }
        if edge.suspend {
            for var in shape.frame_vars(pc) {
                self.param(open, var);
            }
        }
    }

    /// 跳进汇合块：依次给它之前活跃的变量。
    fn join_target(&self, env: &Env, block: usize) -> Target {
        let shape = self.shape;
        Target {
            block: self.ids[&Piece::Body(block)],
            args: shape.live[shape.starts[block]]
                .iter()
                .flat_map(|var| env[var].clone())
                .collect(),
        }
    }

    /// 第 `block` 块第 `index` 个出口的跳转目标。
    fn target(&self, env: &Env, block: usize, index: usize) -> Target {
        let shape = self.shape;
        let pc = shape.last(block);
        let edge = &shape.edges[pc][index];
        let to = shape.block_of[edge.target];
        if !self.ids.contains_key(&Piece::Landing(block, index)) && shape.join(to) {
            // 没有值到达的边直接进汇合块；边上写出的槽都没有叶。
            let mut env = env.clone();
            for slot in &edge.outputs {
                env.insert(Var::Slot(slot.clone()), vec![]);
            }
            return self.join_target(&env, to);
        }
        let block_id = self
            .ids
            .get(&Piece::Landing(block, index))
            .copied()
            .unwrap_or(self.ids[&Piece::Body(to)]);
        let args = if edge.suspend {
            shape
                .frame_vars(pc)
                .flat_map(|var| env[&var].clone())
                .collect()
        } else {
            vec![]
        };
        Target {
            block: block_id,
            args,
        }
    }

    fn frame_state(&self, env: &Env, pc: usize, result: Option<&Id>) -> FrameState {
        let shape = self.shape;
        let steps = &shape.region.steps;
        FrameState {
            resume: steps[pc + 1].site.clone(),
            slots: shape.saved[pc]
                .iter()
                .map(|slot| (slot.clone(), env[&Var::Slot(slot.clone())].clone()))
                .collect(),
            window: shape
                .window
                .iter()
                .map(|param| (param.clone(), env[&Var::Window(param.clone())].clone()))
                .collect(),
            result: result.cloned(),
            owner: shape.region.header.owner.clone(),
        }
    }

    fn inputs(open: &Open, op: &ExecOp) -> Names<Vec<ValueId>> {
        reads(op)
            .into_iter()
            .map(|slot| (slot.clone(), Self::get(open, slot)))
            .collect()
    }

    /// 原样包一个只有一个出口的操作。
    fn raw(&mut self, open: &mut Open, pc: usize) {
        let shape = self.shape;
        let step = &shape.region.steps[pc];
        let raw = Raw {
            op: step.op.clone(),
            inputs: Self::inputs(open, &step.op),
        };
        for slot in &shape.removed[pc] {
            open.env.remove(&Var::Slot(slot.clone()));
        }
        let outputs = shape.writes[pc].clone();
        let types = outputs
            .iter()
            .flat_map(|slot| shape.leaves(&shape.types[slot]))
            .collect();
        let values = self.emit(
            open,
            types,
            Op::RawOp {
                raw,
                outputs: outputs.clone(),
            },
            at(step.site.clone()),
        );
        self.bind(open, &outputs, &values);
    }

    /// 整数与 `fix` 的算术：除和余先查除零；溢出报错的类型拆成报告溢出的算术加同位点的检查，
    /// 回绕与饱和的直接算。纯的除和余在 MIN/-1 上没有定义，有符号回绕、饱和类型的除和余改用报告
    /// 溢出的算术：余数恰是 0、不会溢出；商溢出时按执行形取回绕的结果（就是被除数 MIN）或最大值。
    fn arith(
        &mut self,
        open: &mut Open,
        site: &Site,
        number: Number,
        op: ArithOp,
        left: ValueId,
        right: ValueId,
    ) -> ValueId {
        let ty = word(number);
        if matches!(op, ArithOp::Div | ArithOp::Rem) {
            let zero = self.pure(open, ty.clone(), Op::Const(json!(0)));
            let nonzero = self.pure(open, BOOL, Op::Icmp(Cmp::Ne, right, zero));
            self.check(open, Fault::DivideZero, nonzero, site.clone());
        }
        let policy = match number {
            Number::Integer {
                overflow: Overflow::Wrap,
                ..
            } => OnOverflow::Wrap,
            Number::Integer {
                overflow: Overflow::Saturate,
                ..
            } => OnOverflow::Saturate,
            _ => {
                let results = self.emit(open, vec![ty, BOOL], Op::OvArith(op, left, right), None);
                self.check(open, Fault::Overflow, results[1], site.clone());
                return results[0];
            }
        };
        let Number::Integer { bits, signed, .. } = number else {
            unreachable!()
        };
        if !(signed && matches!(op, ArithOp::Div | ArithOp::Rem)) {
            return self.pure(open, ty, Op::Arith(op, policy, left, right));
        }
        let results = self.emit(
            open,
            vec![ty.clone(), BOOL],
            Op::OvArith(op, left, right),
            None,
        );
        if op == ArithOp::Rem {
            return results[0];
        }
        let fallback = match policy {
            OnOverflow::Wrap => left,
            OnOverflow::Saturate => {
                let max = (1i128 << (bits - 1)) - 1;
                self.pure(open, ty.clone(), Op::Const(json!(max as i64)))
            }
        };
        self.pure(open, ty, Op::Select(results[1], results[0], fallback))
    }

    /// 第 `pc` 步字面量的第 `leaf` 个叶。
    fn literal(&self, pc: usize, leaf: usize, value: Value) -> Op {
        if self.shape.open {
            Op::Literal(self.shape.id.into(), pc as u32, leaf as u32)
        } else {
            Op::Const(value)
        }
    }

    /// 只有一个出口的操作。
    fn step(&mut self, open: &mut Open, pc: usize) {
        use ExecOp::*;
        let shape = self.shape;
        let step = &shape.region.steps[pc];
        let site = &step.site;
        if shape.keyed_raw(&step.op) { return self.raw(open, pc); }
        let i32 = Number::integer(32, true, Overflow::Check);
        let i64 = Number::integer(64, true, Overflow::Check);
        let value = match &step.op {
            Mark => return,
            Copy(dst, src) => {
                let values = Self::get(open, src);
                Self::set(open, dst, values);
                return;
            }
            Charge(_) => return self.charge(open, ChargeClass::Forced, site.clone()),
            ChargeNext => return self.charge(open, ChargeClass::Forced, micro(site, 1)),
            GuardInout(slots, charge) => {
                if slots.len() >= 2 {
                    let places = slots.iter().map(|slot| Self::scalar(open, slot)).collect();
                    let disjoint = self.pure(open, BOOL, Op::Disjoint(places));
                    self.check(open, Fault::OverlappingInout, disjoint, site.clone());
                }
                if *charge {
                    self.charge(open, ChargeClass::Forced, micro(site, 1));
                }
                return;
            }
            Int(dst, number) => {
                // i32 常量也降成 `Int`：来自事实时同样带上位点，开口版里不折叠。
                let text = site.to_string();
                let backed = self.record.sites().iter().any(|(known, _)| *known == text);
                let at = backed.then(|| at(site.clone())).flatten();
                let op = self.literal(pc, 0, json!(number));
                (dst, self.emit(open, vec![word(i32)], op, at)[0])
            }
            Const(dst, constant) => {
                let Some(leaves) = shape.constant(shape.layout(dst), constant) else {
                    return self.raw(open, pc);
                };
                // 来自常量或注册表事实的字面量带上位点，折叠遍据此区分开口版里不能折叠的值。
                let text = site.to_string();
                let backed = self.record.sites().iter().any(|(known, _)| *known == text);
                let values = leaves
                    .into_iter()
                    .enumerate()
                    .map(|(index, (ty, leaf))| {
                        let at = backed.then(|| at(site.clone())).flatten();
                        let op = self.literal(pc, index, leaf);
                        self.emit(open, vec![ty], op, at)[0]
                    })
                    .collect();
                Self::set(open, dst, values);
                return;
            }
            Less(dst, left, right) => {
                let test = Op::Icmp(Cmp::Lt, Self::scalar(open, left), Self::scalar(open, right));
                (dst, self.pure(open, BOOL, test))
            }
            Add(dst, left, right) | Add64(dst, left, right) => {
                let number = if matches!(step.op, Add(..)) { i32 } else { i64 };
                let (left, right) = (Self::scalar(open, left), Self::scalar(open, right));
                (
                    dst,
                    self.arith(open, site, number, ArithOp::Add, left, right),
                )
            }
            Arithmetic32(dst, op, left, right) => {
                let op = match op {
                    IntArithmetic::Sub => ArithOp::Sub,
                    IntArithmetic::Mul => ArithOp::Mul,
                    IntArithmetic::Div => ArithOp::Div,
                    IntArithmetic::Rem => ArithOp::Rem,
                };
                let (left, right) = (Self::scalar(open, left), Self::scalar(open, right));
                (dst, self.arith(open, site, i32, op, left, right))
            }
            Numeric(dst, op, left_slot, right_slot) => {
                let number = shape.number(left_slot).unwrap();
                let (left, right) = (
                    Self::scalar(open, left_slot),
                    Self::scalar(open, right_slot),
                );
                let value = if op.comparison() {
                    let test = if float(number) {
                        Op::Fcmp(compare(*op), left, right)
                    } else {
                        Op::Icmp(compare(*op), left, right)
                    };
                    self.pure(open, BOOL, test)
                } else if float(number) {
                    self.pure(open, word(number), Op::Farith(float_op(*op), left, right))
                } else {
                    self.arith(open, site, number, arithmetic(*op), left, right)
                };
                (dst, value)
            }
            Equal(dst, left_slot, right_slot, negate) => {
                // 执行形按值相等：整数与 `fix` 即数值相等，浮点即位模式相等。
                let Some(number) = shape.number(left_slot) else {
                    return self.raw(open, pc);
                };
                if float(number) && *negate {
                    return self.raw(open, pc);
                }
                let (left, right) = (
                    Self::scalar(open, left_slot),
                    Self::scalar(open, right_slot),
                );
                let test = if float(number) {
                    Op::EqBits(left, right)
                } else {
                    Op::Icmp(if *negate { Cmp::Ne } else { Cmp::Eq }, left, right)
                };
                (dst, self.pure(open, BOOL, test))
            }
            Convert(dst, src) => {
                let (from, to) = (shape.number(src).unwrap(), shape.number(dst).unwrap());
                let checked = matches!(
                    to,
                    Number::Integer {
                        overflow: Overflow::Check,
                        ..
                    }
                );
                if !(float(to) || float(from) && !checked) {
                    return self.raw(open, pc);
                }
                let value = Self::scalar(open, src);
                (dst, self.pure(open, word(to), Op::Fconvert(value)))
            }
            _ => return self.world_step(open, pc),
        };
        let (dst, value) = value;
        Self::set(open, dst, vec![value]);
    }

    fn write_slot(&mut self, open: &mut Open, dst: &Id, op: Op, at: Option<At>) {
        let types = self.shape.leaves(&self.shape.types[dst]);
        let values = self.emit(open, types, op, at);
        Self::set(open, dst, values);
    }

    fn check_place(&mut self, open: &mut Open, place: ValueId, site: &Site) {
        let valid = self.pure(open, BOOL, Op::Valid(place));
        self.check(open, Fault::InvalidLocation, valid, site.clone());
    }

    fn bounds(
        &mut self,
        open: &mut Open,
        place: ValueId,
        index: ValueId,
        inclusive: bool,
    ) -> ValueId {
        let len = self.pure(open, LENGTH, Op::Len(place));
        self.pure(open, BOOL, Op::IndexInBounds(index, len, inclusive))
    }

    fn branch_unless(&mut self, open: &mut Open, test: ValueId, missing: BlockId) {
        let present = self.fresh_block();
        let target = |block| Target {
            block,
            args: vec![],
        };
        self.blocks
            .push(open.close(Term::Br(test, target(present), target(missing)), None));
        open.id = present;
    }

    /// 只在成功的路径上形成位置和读取；两条路径的结果汇入原操作的目标槽。
    fn probe(&mut self, open: &mut Open, dst: &Id, op: &ExecOp) {
        let missing = self.fresh_block();
        let (place, layout) = match op {
            ExecOp::TryRead(_, src) => {
                let place = Self::scalar(open, src);
                let valid = self.pure(open, BOOL, Op::Valid(place));
                self.branch_unless(open, valid, missing);
                (place, self.shape.place_layout(src))
            }
            ExecOp::ProbeComponent(_, entity, name) => {
                let entity = Self::scalar(open, entity);
                let installed = self.pure(open, BOOL, Op::Installed(entity, name.clone()));
                self.branch_unless(open, installed, missing);
                let layout = &self.shape.program.config.components[name];
                let ty = Type::Place(Access::ReadOnly, layout.clone());
                (
                    self.pure(open, ty, Op::Component(entity, name.clone())),
                    layout,
                )
            }
            ExecOp::ProbeIndex(_, base, index) => {
                let index = Self::scalar(open, index);
                self.probe_index(open, base, index, missing)
            }
            ExecOp::Builtin(_, Builtin::ArrayFirst, args, _) => {
                let base = &args[0];
                let Layout::Array(child) =
                    &self.shape.program.config.layouts[self.shape.place_layout(base)]
                else {
                    unreachable!()
                };
                let array = Self::scalar(open, base);
                let zero = self.pure(open, I32, Op::Const(json!(0)));
                let nonempty = self.bounds(open, array, zero, false);
                self.branch_unless(open, nonempty, missing);
                let ty = Type::Place(Access::ReadOnly, child.clone());
                (self.pure(open, ty, Op::ProjIndex(array, zero)), child)
            }
            _ => unreachable!(),
        };
        let types = self.shape.leaves(&Ty::Value(layout.clone()));
        let value = self.emit(open, types, Op::Load(place), None);
        let result = self.shape.leaves(&self.shape.types[dst]);
        let present = self.emit(open, result.clone(), Op::PackOptional(Some(value)), None);
        let merge = self.fresh_block();
        let jump = |args| Term::Jump(Target { block: merge, args });
        self.blocks.push(open.close(jump(present), None));
        open.id = missing;
        let absent = self.emit(open, result, Op::PackOptional(None), None);
        self.blocks.push(open.close(jump(absent), None));
        open.id = merge;
        self.param(open, Var::Slot(dst.clone()));
    }

    fn probe_index(
        &mut self,
        open: &mut Open,
        base: &Id,
        index: ValueId,
        missing: BlockId,
    ) -> (ValueId, &'a Id) {
        let shape = self.shape;
        let place = Self::scalar(open, base);
        let layout = &shape.program.config.layouts[shape.place_layout(base)];
        let array = matches!(layout, Layout::Array(_) | Layout::FixedArray(..));
        if array {
            let fits = self.pure(open, BOOL, Op::FitI32(index));
            self.branch_unless(open, fits, missing);
        }
        let valid = self.pure(open, BOOL, Op::Valid(place));
        self.branch_unless(open, valid, missing);
        let (child, exists, projection) = match layout {
            Layout::Array(child) | Layout::FixedArray(child, _) => (
                child,
                self.bounds(open, place, index, false),
                Op::ProjIndex(place, index),
            ),
            Layout::Map(_, child) => (
                child,
                self.pure(open, BOOL, Op::HasKey(place, index)),
                Op::ProjKey(place, index),
            ),
            _ => unreachable!(),
        };
        self.branch_unless(open, exists, missing);
        let ty = Type::Place(Access::ReadOnly, child.clone());
        (self.pure(open, ty, projection), child)
    }

    fn world_step(&mut self, open: &mut Open, pc: usize) {
        use ExecOp::*;
        let shape = self.shape;
        let step = &shape.region.steps[pc];
        let site = &step.site;
        let (dst, op, access_at) = match &step.op {
            Resource(dst, name) => (dst, Op::Resource(name.clone()), None),
            Local(dst, init) | ReadOnlyLocal(dst, init) => {
                let values = Self::get(open, init);
                for slot in &shape.removed[pc] {
                    open.env.remove(&Var::Slot(slot.clone()));
                }
                (dst, Op::Local(values), at(site.clone()))
            }
            BorrowRead(dst, src) => (dst, Op::BorrowRead(Self::scalar(open, src)), None),
            Component(dst, _, name) | EntityComponent(dst, _, name, _) => {
                let entity = match &step.op {
                    Component(_, born, _) => {
                        self.pure(open, Type::Word(Scalar::Entity), Op::Const(json!(born)))
                    }
                    EntityComponent(_, entity, ..) => Self::scalar(open, entity),
                    _ => unreachable!(),
                };
                let installed = self.pure(open, BOOL, Op::Installed(entity, name.clone()));
                self.check(open, Fault::InvalidLocation, installed, site.clone());
                (dst, Op::Component(entity, name.clone()), None)
            }
            Field(dst, base, name) | Case(dst, base, name) => {
                let place = Self::scalar(open, base);
                let layout = shape.place_layout(base);
                // 世界位置按名链接，只依赖这个字段；值上的字段按平铺偏移访问，依赖它的字偏移
                // 与类型；和型的载荷总在分支编号之后，依赖整个和型。
                if shape.world[pc].contains(base) {
                    if matches!(step.op, Field(..)) {
                        self.record.note(Fact::Field(layout.clone(), name.clone()));
                    }
                } else if matches!(step.op, Field(..)) {
                    self.record.note(Fact::Offset(layout.clone(), name.clone()));
                } else {
                    self.record.note(Fact::Whole(layout.clone()));
                }
                self.check_place(open, place, site);
                let projection = if matches!(step.op, Case(..)) {
                    let tag_ty = Type::Word(Scalar::Tag(shape.place_layout(base).clone()));
                    let tag = self.pure(open, tag_ty, Op::Tag(place));
                    let active = self.pure(open, BOOL, Op::IsCase(tag, name.clone()));
                    self.check(open, Fault::InvalidLocation, active, site.clone());
                    Op::ProjCase(place, name.clone())
                } else {
                    Op::ProjField(place, name.clone())
                };
                (dst, projection, None)
            }
            Index(dst, base, index) => {
                let (place, index) = (Self::scalar(open, base), Self::scalar(open, index));
                let fits = self.pure(open, BOOL, Op::FitI32(index));
                self.check(open, Fault::OutOfBounds, fits, site.clone());
                self.check_place(open, place, site);
                let bounds = self.bounds(open, place, index, false);
                self.check(open, Fault::OutOfBounds, bounds, site.clone());
                (dst, Op::ProjIndex(place, index), None)
            }
            Key(dst, base, key) => {
                let (place, key) = (Self::scalar(open, base), Self::scalar(open, key));
                self.check_place(open, place, site);
                let exists = self.pure(open, BOOL, Op::HasKey(place, key));
                self.check(open, Fault::MissingKey, exists, site.clone());
                (dst, Op::ProjKey(place, key), None)
            }
            Read(dst, src) => {
                let place = Self::scalar(open, src);
                self.check_place(open, place, site);
                (dst, Op::Load(place), None)
            }
            TryRead(dst, _) | ProbeIndex(dst, ..) | ProbeComponent(dst, ..) => {
                return self.probe(open, dst, &step.op);
            }
            TakeLocal(dst, src) => {
                let place = Self::scalar(open, src);
                let whole =
                    self.emit(open, vec![BOOL], Op::CanTakeLocal(place), at(site.clone()))[0];
                self.check(open, Fault::InvalidLocation, whole, site.clone());
                (dst, Op::TakeLocal(place), at(site.clone()))
            }
            Write(dst, _)
            | Put(dst, ..)
            | Remove(dst, ..)
            | Insert(dst, ..)
            | Erase(dst, ..)
            | Sort(dst)
            | Clear(dst) => {
                return self.edit_place(open, dst, &step.op, site);
            }
            Destroy(_) | Attach(..) | DetachEntity(..) | Install(..) | Detach(..) => {
                return self.edit_structure(open, &step.op, site);
            }
            Spawn(dst) => {
                self.charge(open, shape.class(), site.clone());
                (dst, Op::Spawn, at(micro(site, 1)))
            }
            Schedule(target, args, delay) => {
                let op = Op::Schedule {
                    target: target.clone(),
                    args: args
                        .iter()
                        .map(|(param, slot)| (param.clone(), Self::get(open, slot)))
                        .collect(),
                    delay: Self::scalar(open, delay),
                };
                self.emit(open, vec![], op, at(site.clone()));
                return;
            }
            Snapshot(dst) => (dst, Op::Snapshot, at(site.clone())),
            Builtin(dst, builtin, args, charged) => {
                return self.world_builtin(open, pc, dst, *builtin, args, *charged);
            }
            _ => return self.raw(open, pc),
        };
        self.write_slot(open, dst, op, access_at);
    }

    fn edit_place(&mut self, open: &mut Open, dst: &Id, op: &ExecOp, site: &Site) {
        use ExecOp::*;
        let place = Self::scalar(open, dst);
        if let Insert(_, index, _) | Erase(_, index) = op {
            // 负下标在解析父位置前就失败。
            let index = Self::scalar(open, index);
            let zero = self.pure(open, I32, Op::Const(json!(0)));
            let nonnegative = self.pure(open, BOOL, Op::Icmp(Cmp::Ge, index, zero));
            self.check(open, Fault::InvalidLocation, nonnegative, site.clone());
        }
        self.check_place(open, place, site);
        let op = match op {
            Write(_, src) => Op::Store(place, Self::get(open, src)),
            Put(_, key, src) => Op::Put(place, Self::scalar(open, key), Self::get(open, src)),
            Remove(_, key) => Op::Remove(place, Self::scalar(open, key)),
            Insert(_, arg, _) | Erase(_, arg) => {
                let index = Self::scalar(open, arg);
                let insert = matches!(op, Insert(..));
                let bounds = self.bounds(open, place, index, insert);
                self.check(open, Fault::InvalidLocation, bounds, site.clone());
                match op {
                    Insert(_, _, src) => Op::Insert(place, index, Self::get(open, src)),
                    _ => Op::Erase(place, index),
                }
            }
            Sort(_) => Op::Sort(place),
            Clear(_) => Op::Clear(place),
            _ => unreachable!(),
        };
        self.emit(open, vec![], op, at(site.clone()));
    }

    fn edit_structure(&mut self, open: &mut Open, op: &ExecOp, site: &Site) {
        use ExecOp::*;
        let op = match op {
            Destroy(entity) => Op::Destroy(Self::scalar(open, entity)),
            Attach(entity, name, _) | DetachEntity(entity, name) => {
                let entity = Self::scalar(open, entity);
                let alive = self.pure(open, BOOL, Op::Alive(entity));
                self.check(open, Fault::InvalidLocation, alive, site.clone());
                match op {
                    Attach(_, _, src) => Op::Attach(entity, name.clone(), Self::get(open, src)),
                    _ => Op::Detach(entity, name.clone()),
                }
            }
            Install(born, name, _) | Detach(born, name) => {
                let entity = self.pure(open, Type::Word(Scalar::Entity), Op::Const(json!(born)));
                let installed = self.pure(open, BOOL, Op::Installed(entity, name.clone()));
                match op {
                    Install(_, _, src) => {
                        let (no, yes) = (
                            self.pure(open, BOOL, Op::Const(json!(false))),
                            self.pure(open, BOOL, Op::Const(json!(true))),
                        );
                        let vacant = self.pure(open, BOOL, Op::Select(installed, no, yes));
                        self.check(open, Fault::AlreadyInstalled, vacant, site.clone());
                        Op::Attach(entity, name.clone(), Self::get(open, src))
                    }
                    _ => {
                        self.check(open, Fault::InvalidLocation, installed, site.clone());
                        Op::Detach(entity, name.clone())
                    }
                }
            }
            _ => unreachable!(),
        };
        self.emit(open, vec![], op, at(site.clone()));
    }

    fn world_builtin(
        &mut self,
        open: &mut Open,
        pc: usize,
        dst: &Id,
        builtin: Builtin,
        args: &[Id],
        charged: bool,
    ) {
        use Builtin::*;
        if !matches!(
            builtin,
            ArrayPush
                | ArrayPop
                | ArrayClear
                | ArrayLength
                | ArrayFirst
                | ArrayContains
                | MapRemove
                | MapLength
        ) {
            return self.raw(open, pc);
        }
        let step = &self.shape.region.steps[pc];
        let mut site = step.site.clone();
        if charged {
            self.charge(open, self.shape.class(), micro(&site, 1));
            site = micro(&site, 2);
        }
        let place = Self::scalar(open, &args[0]);
        self.check_place(open, place, &site);
        if builtin == ArrayFirst {
            return self.probe(open, dst, &step.op);
        }
        let (op, access_at) = match builtin {
            ArrayPush => (Op::Push(place, Self::get(open, &args[1])), at(site)),
            ArrayPop => (Op::Pop(place), at(site)),
            ArrayClear => (Op::Clear(place), at(site)),
            MapRemove => (Op::Remove(place, Self::scalar(open, &args[1])), at(site)),
            ArrayContains => (Op::ArrayContains(place, Self::get(open, &args[1])), None),
            ArrayLength | MapLength => {
                let len = self.pure(open, LENGTH, Op::Len(place));
                let fits = self.pure(open, BOOL, Op::FitI32(len));
                self.check(open, Fault::Overflow, fits, site);
                (Op::NarrowI32(len), None)
            }
            _ => unreachable!(),
        };
        self.write_slot(open, dst, op, access_at);
    }

    /// 块的最后一步：终结指令，或落到下一块的跳转。
    fn finish(&mut self, mut open: Open, block: usize) -> Block {
        use ExecOp::*;
        let shape = self.shape;
        let pc = shape.last(block);
        let step = &shape.region.steps[pc];
        let site = &step.site;
        let mut term_at = None;
        let term = match &step.op {
            op if !terminal(op) => {
                self.step(&mut open, pc);
                self.ends[block] = Some(open.env.clone());
                Term::Jump(self.target(&open.env, block, 0))
            }
            Jump(_) | Back(_) => {
                if matches!(step.op, Back(_)) {
                    self.charge(&mut open, shape.class(), site.clone());
                }
                self.ends[block] = Some(open.env.clone());
                Term::Jump(self.target(&open.env, block, 0))
            }
            Branch(test, ..) => {
                self.ends[block] = Some(open.env.clone());
                Term::Br(
                    Self::scalar(&open, test),
                    self.target(&open.env, block, 0),
                    self.target(&open.env, block, 1),
                )
            }
            Return(src) => Term::Ret(Self::get(&open, src)),
            Todo => {
                self.raw(&mut open, pc);
                Term::Jump(Target {
                    block: self.ids[&Piece::Stuck],
                    args: vec![],
                })
            }
            Yield => {
                self.ends[block] = Some(open.env.clone());
                term_at = at(site.clone());
                Term::Yield {
                    state: self.frame_state(&open.env, pc, None),
                    next: self.target(&open.env, block, 0),
                }
            }
            Call(dst, _, args) | Next(dst, args) => {
                let target = match &step.op {
                    Call(_, callee, _) => callee,
                    _ => shape.region.header.lower.as_ref().unwrap(),
                };
                let params = &shape.program.regions[target].header.signature.params;
                // 调用的实参；进入下层时是替换后的完整窗口，没替换的参数取自参数窗口。
                let mut passed: Names<Vec<ValueId>> = args
                    .iter()
                    .map(|(param, slot)| (param.clone(), Self::get(&open, slot)))
                    .collect();
                if matches!(step.op, Next(..)) {
                    for param in &shape.window {
                        if !args.contains_key(param) {
                            let values = open.env[&Var::Window(param.clone())].clone();
                            passed.insert(param.clone(), values);
                        }
                    }
                }
                let places: Vec<ValueId> = params
                    .iter()
                    .filter(|(_, ty)| matches!(ty, Ty::Inout(_)))
                    .map(|(param, _)| passed[param][0])
                    .collect();
                if places.len() >= 2 {
                    let disjoint = self.pure(&mut open, BOOL, Op::Disjoint(places));
                    self.check(&mut open, Fault::OverlappingInout, disjoint, site.clone());
                }
                self.charge(&mut open, shape.class(), micro(site, 1));
                for slot in &shape.removed[pc] {
                    open.env.remove(&Var::Slot(slot.clone()));
                }
                self.ends[block] = Some(open.env.clone());
                let state = shape.edges[pc][0]
                    .suspend
                    .then(|| self.frame_state(&open.env, pc, Some(dst)));
                let next = self.target(&open.env, block, 0);
                term_at = at(micro(site, 2));
                match &step.op {
                    Call(..) => Term::Call {
                        callee: target.clone(),
                        args: passed,
                        state,
                        next,
                    },
                    _ => Term::Next {
                        lower: target.clone(),
                        window: passed,
                        state,
                        next,
                    },
                }
            }
            op => {
                // 带第二个出口的操作：两个出口各带这条边上写的槽。
                let raw = Raw {
                    op: op.clone(),
                    inputs: Self::inputs(&open, op),
                };
                self.ends[block] = Some(open.env.clone());
                let edges = &shape.edges[pc];
                term_at = at(site.clone());
                Term::RawTerm {
                    raw,
                    normal: Exit {
                        outputs: edges[0].outputs.clone(),
                        target: self.target(&open.env, block, 0),
                    },
                    exhausted: Exit {
                        outputs: edges[1].outputs.clone(),
                        target: self.target(&open.env, block, 1),
                    },
                }
            }
        };
        open.close(term, term_at)
    }
}
