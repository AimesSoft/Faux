//! 普通调用内联：自底向上展开，保留调用处的门禁与计费，被调者的指令换用新的内联帧。

use crate::{
    facts::Record,
    ir::*,
    memory::{rewrite_op, rewrite_term},
    transform_log::{Change, Entry, Log},
};
use faux_exec::{
    abi::{Id, Names, Ty},
    ir::Site,
};
use std::collections::{BTreeMap, BTreeSet};

/// 装载时与开口版的叶函数预算；全速版在直接调用启用前不设上限。
pub const DEFAULT_BUDGET: usize = 64;

/// 解释器的叶函数预算。解释器里一次调用（建帧、传参，被调者是原生时还要过边界）抵得上几十条
/// 字运算，所以比原生侧放宽：带界内判断的数组读写这类小函数也展开。
pub const INTERPRETER_BUDGET: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// 被调者的优化形普通指令上限。
    pub budget: Option<usize>,
    /// 调用方在解释器、被调者绑定到原生；跨方向时仍只接受小叶函数。
    pub native_callee: bool,
    /// 调用者展开后的优化形普通指令上限：超过它的调用不展开，留作未内联的调用。
    pub caller: Option<usize>,
    /// 也展开进入下层（层链对本会话固定时，即装载时）：下层不建新激活，返回处不结束局部。
    pub layers: bool,
    /// 只展开带位置参数的被调者：只传值的调用都留着，被调者换成别的实现时调用者不用换。
    pub places: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self::load()
    }
}

impl Options {
    pub fn load() -> Self {
        Self {
            budget: Some(DEFAULT_BUDGET),
            native_callee: false,
            caller: None,
            layers: false,
            places: false,
        }
    }

    /// 解释器的装载时内联：叶函数之外，也展开同样够小的下层。
    pub fn interpreter() -> Self {
        Self {
            budget: Some(INTERPRETER_BUDGET),
            layers: true,
            ..Self::load()
        }
    }

    pub fn open() -> Self {
        Self::load()
    }

    pub fn full() -> Self {
        Self {
            budget: None,
            native_callee: false,
            caller: None,
            layers: false,
            places: false,
        }
    }

    /// 读表版：被改的函数要能单独换掉，所以只传值的调用不展开；带位置参数的不能经入口槽调用，都展开。
    pub fn replaceable(caller: usize) -> Self {
        Self {
            places: true,
            ..Self::capped(caller)
        }
    }

    /// 全速版，但单个函数展开后不超过 `caller` 条普通指令：大被调者留作未内联的调用。
    pub fn capped(caller: usize) -> Self {
        Self {
            caller: Some(caller),
            ..Self::full()
        }
    }

    pub fn interpreter_to_native() -> Self {
        Self {
            native_callee: true,
            ..Self::load()
        }
    }

    fn limit(self) -> Option<usize> {
        if self.native_callee {
            Some(DEFAULT_BUDGET)
        } else {
            self.budget
        }
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub module: Module,
    pub log: Log,
    pub records: Names<Record>,
}

/// 对整个模块运行普通调用内联。
pub fn run(module: &Module, options: Options) -> Result<Output, String> {
    let records = module
        .functions
        .keys()
        .map(|id| (id.clone(), Record::default()))
        .collect();
    run_with_records(module, records, options)
}

/// 内联并合并被调者已取用的事实；调用点自己的 `Callee` 前提随调用消失。
pub fn run_with_records(
    module: &Module,
    records: Names<Record>,
    options: Options,
) -> Result<Output, String> {
    verify(module)?;
    let output = apply(module, records, options, &BTreeSet::new())?;
    verify(&output.module)?;
    Ok(output)
}

/// 管线里的一步：输入输出只查结构，事实留给管线末尾的整体校验重新证明。
pub fn step(module: &Module, options: Options) -> Result<Output, String> {
    step_beside(module, options, &BTreeSet::new())
}

/// 仅在当前后端选中的函数之间内联，跨后端的边继续使用已经验证的入口。
pub fn step_beside(module: &Module, options: Options, native: &BTreeSet<Id>) -> Result<Output, String> {
    let structure = |module: &Module| {
        crate::verify::verify_structure(module).map_err(|errors| format!("{errors:#?}"))
    };
    structure(module)?;
    let records = module.functions.keys().map(|id| (id.clone(), Record::default())).collect();
    let output = apply(module, records, options, native)?;
    structure(&output.module)?;
    Ok(output)
}

fn apply(
    module: &Module,
    mut records: Names<Record>,
    options: Options,
    native: &BTreeSet<Id>,
) -> Result<Output, String> {
    let mut output = Output {
        module: module.clone(),
        log: Log::default(),
        records: Names::new(),
    };
    let mut pending: BTreeSet<Id> = module.functions.keys().cloned().collect();
    while !pending.is_empty() {
        let ready: Vec<Id> = pending
            .iter()
            .filter(|id| {
                let module = &output.module;
                if options.layers {
                    // 进入下层也是一条边：下层先处理；成环的（下层又调回上层）同环一起处理。
                    let mut targets = calls_to(module, id);
                    targets.extend(lowers_of(module, id));
                    return targets.iter().all(|target| {
                        !pending.contains(target)
                            || reaches_through_layers(module, id, target)
                                && reaches_through_layers(module, target, id)
                    });
                }
                calls_to(module, id).iter().all(|callee| {
                    !pending.contains(callee)
                        || reaches(module, id, callee)
                            && reaches(module, callee, id)
                })
            })
            .cloned()
            .collect();
        if ready.is_empty() {
            return Err("调用图没有可处理的拓扑顺序".into());
        }
        for id in ready {
            if !native.contains(&id) { inline_function(&mut output, &mut records, &id, options, native)?; }
            pending.remove(&id);
        }
    }
    output.records = records;
    Ok(output)
}

/// 不改模块、只并记录：全速版不设上限时，被调者能否内联只看它自己（无层、非递归、
/// 不挂起、能返回），与调用者和展开次序无关，所以按调用图自底向上并入记录即与
/// `run_with_records` 的结果一致。原生侧尚未按内联后的优化形发射时，用它取全速版的前提。
pub fn full_records(module: &Module, mut records: Names<Record>) -> Result<Names<Record>, String> {
    let options = Options::full();
    let mut pending: BTreeSet<Id> = module.functions.keys().cloned().collect();
    while !pending.is_empty() {
        let ready: Vec<Id> = pending
            .iter()
            .filter(|id| {
                calls_to(module, id).iter().all(|callee| {
                    !pending.contains(callee)
                        || reaches(module, id, callee) && reaches(module, callee, id)
                })
            })
            .cloned()
            .collect();
        if ready.is_empty() {
            return Err("调用图没有可处理的拓扑顺序".into());
        }
        for id in ready {
            for callee in calls_to(module, &id) {
                if eligible(module, &callee, options) {
                    let other = records[&callee].clone();
                    records.get_mut(&id).unwrap().inline_callee(&callee, &other);
                }
            }
            pending.remove(&id);
        }
    }
    Ok(records)
}

fn verify(module: &Module) -> Result<(), String> {
    crate::verify::verify(module).map_err(|errors| format!("{errors:#?}"))
}

fn calls_to(module: &Module, id: &str) -> BTreeSet<Id> {
    module.functions[id]
        .blocks
        .iter()
        .filter_map(|block| match &block.end.term {
            Term::Call { callee, .. } => Some(callee.clone()),
            _ => None,
        })
        .collect()
}

/// 经调用或进入下层能否从 `from` 到 `to`。
fn reaches_through_layers(module: &Module, from: &Id, to: &Id) -> bool {
    let next = |id: &Id| {
        let mut targets = calls_to(module, id);
        targets.extend(lowers_of(module, id));
        targets
    };
    let mut seen = BTreeSet::new();
    let mut pending = next(from);
    while let Some(id) = pending.pop_first() {
        if id == *to {
            return true;
        }
        if seen.insert(id.clone()) {
            pending.extend(next(&id));
        }
    }
    false
}

/// 未展开的进入下层的目标。
fn lowers_of(module: &Module, id: &str) -> BTreeSet<Id> {
    module.functions[id]
        .blocks
        .iter()
        .filter_map(|block| match &block.end.term {
            Term::Next { lower, .. } => Some(lower.clone()),
            _ => None,
        })
        .collect()
}

fn inline_function(
    output: &mut Output,
    records: &mut Names<Record>,
    id: &Id,
    options: Options,
    native: &BTreeSet<Id>,
) -> Result<(), String> {
    let mut index = 0;
    while index < output.module.functions[id].blocks.len() {
        let (callee, args, next, layer) = match &output.module.functions[id].blocks[index].end.term {
            Term::Call {
                callee,
                args,
                state: None,
                next,
            } => (callee, args, next, false),
            Term::Next {
                lower,
                window,
                state: None,
                next,
            } if options.layers => (lower, window, next, true),
            _ => {
                index += 1;
                continue;
            }
        };
        let size = |function: &Function| function.blocks.iter().map(|block| block.body.len()).sum::<usize>();
        if native.contains(callee) || !eligible(&output.module, callee, options)
            || options.caller.is_some_and(|limit| {
                size(&output.module.functions[id]) + size(&output.module.functions[callee]) > limit
            })
        {
            index += 1;
            continue;
        }
        let call = output.module.functions[id].blocks[index].id;
        let site = output.module.functions[id].blocks[index]
            .end
            .at
            .as_ref()
            .unwrap()
            .site
            .clone();
        let caller_frame = output.module.functions[id].blocks[index]
            .end
            .at
            .as_ref()
            .unwrap()
            .frame;
        let callee = callee.clone();
        let args = args.clone();
        let next = next.clone();
        let frame = splice_call(
            &mut output.module,
            id,
            index,
            &callee,
            &args,
            &next,
            caller_frame,
            site.clone(),
            layer,
        )?;
        let callee_record = records[&callee].clone();
        records
            .get_mut(id)
            .unwrap()
            .inline_callee(&callee, &callee_record);
        // 逐步复核留给变换日志检查器（对整次运行的前后两份模块）；遍本身只在结束时过校验器。
        output.log.entries.push(Entry {
            function: id.clone(),
            change: Change::Inline { call, frame },
        });
    }
    Ok(())
}

fn eligible(module: &Module, callee: &Id, options: Options) -> bool {
    let function = &module.functions[callee];
    if options.places && !function.header.signature.params.iter().any(|(_, ty)| !matches!(ty, Ty::Value(_))) {
        return false;
    }
    // 展开下层时，被调者自己的下层已先展开（自底向上），剩下没展开的进入下层不能搬进调用者。
    let layered = if options.layers {
        function.blocks.iter().any(|block| matches!(block.end.term, Term::Next { .. }))
    } else {
        function.header.lower.is_some()
    };
    if layered {
        return false;
    }
    if function.blocks.iter().any(|block| {
        matches!(
            block.end.term,
            Term::Yield { .. }
                | Term::Call { state: Some(_), .. }
                | Term::Next { state: Some(_), .. }
        )
    }) {
        return false;
    }
    if options.limit().is_some()
        && (function
            .blocks
            .iter()
            .any(|block| matches!(block.end.term, Term::Call { .. } | Term::Next { .. }))
            || !acyclic(function))
    {
        return false;
    }
    if !function
        .blocks
        .iter()
        .any(|block| matches!(block.end.term, Term::Ret(_)))
    {
        return false;
    }
    options.limit().is_none_or(|limit| {
        function
            .blocks
            .iter()
            .map(|block| block.body.len())
            .sum::<usize>()
            <= limit
    }) && !reaches(module, callee, callee)
}

/// 经至少一次调用能否从 `from` 到 `to`；`from` 与 `to` 相同时即是否递归。
fn reaches(module: &Module, from: &Id, to: &Id) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![from];
    while let Some(id) = pending.pop() {
        for block in &module.functions[id].blocks {
            if let Term::Call { callee, .. } = &block.end.term {
                if callee == to {
                    return true;
                }
                if seen.insert(callee) {
                    pending.push(callee);
                }
            }
        }
    }
    false
}

fn acyclic(function: &Function) -> bool {
    fn visit(function: &Function, block: usize, states: &mut [u8]) -> bool {
        if states[block] == 1 {
            return false;
        }
        if states[block] == 2 {
            return true;
        }
        states[block] = 1;
        for target in term_targets(&function.blocks[block].end.term) {
            let Some(index) = function.blocks.iter().position(|block| block.id == target) else {
                continue;
            };
            if !visit(function, index, states) {
                return false;
            }
        }
        states[block] = 2;
        true
    }
    let mut states = vec![0; function.blocks.len()];
    (0..function.blocks.len()).all(|block| visit(function, block, &mut states))
}

pub(crate) fn term_targets(term: &Term) -> Vec<BlockId> {
    match term {
        Term::Br(_, yes, no) => vec![yes.block, no.block],
        Term::Jump(target)
        | Term::Yield { next: target, .. }
        | Term::Call { next: target, .. }
        | Term::Next { next: target, .. } => vec![target.block],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![normal.target.block, exhausted.target.block],
        Term::Ret(_) => vec![],
    }
}

fn splice_call(
    module: &mut Module,
    id: &Id,
    index: usize,
    callee: &Id,
    args: &Names<Vec<ValueId>>,
    next: &Target,
    caller_frame: FrameId,
    site: faux_exec::ir::Site,
    layer: bool,
) -> Result<FrameId, String> {
    let source = module.functions[callee].clone();
    let mut fresh = module.functions[id]
        .blocks
        .iter()
        .flat_map(|block| definitions(block))
        .map(|(value, _)| value.0)
        .max()
        .unwrap_or(0)
        + 1;
    let mut values = BTreeMap::new();
    // 一个形参按叶展开成几个入口块参数，实参也是同样几个值。
    let mut formals = source.blocks[0].params.iter();
    for (param, _) in &source.header.signature.params {
        for actual in &args[param] {
            let formal = formals.next().ok_or("被调者的入口块参数比形参少")?;
            values.insert(formal.0, *actual);
        }
    }
    for block in &source.blocks {
        for (value, _) in definitions(block) {
            if !values.contains_key(value) {
                values.insert(*value, ValueId(fresh));
                fresh += 1;
            }
        }
    }
    let remap = |value| values[&value];
    let owner = source
        .header
        .owner
        .clone()
        .or(module.functions[id].frames[caller_frame.0 as usize]
            .owner
            .clone());
    let root = FrameId(module.functions[id].frames.len() as u32);
    // 被调者自己的内联帧原来挂在它的本体 f0 下，展开后挂在新的内联帧下。
    let mut frames = BTreeMap::from([(FrameId(0), root)]);
    module
        .functions
        .get_mut(id)
        .unwrap()
        .frames
        .push(InlineFrame {
            region: callee.clone(),
            caller: Some(Caller {
                frame: caller_frame,
                site,
            }),
            layer,
            owner,
        });
    for old in 1..source.frames.len() {
        let new = FrameId(module.functions[id].frames.len() as u32);
        frames.insert(FrameId(old as u32), new);
        let mut frame = source.frames[old].clone();
        let caller = frames[&source.frames[old].caller.as_ref().unwrap().frame];
        frame.owner = frame
            .owner
            .clone()
            .or(module.functions[id].frames[caller.0 as usize].owner.clone());
        frame.caller.as_mut().unwrap().frame = caller;
        module.functions.get_mut(id).unwrap().frames.push(frame);
    }
    let inline_frames = frames.clone();
    let owned = module.functions[id]
        .frames
        .iter()
        .enumerate()
        .map(|(index, frame)| (FrameId(index as u32), frame.owner.is_some()))
        .collect::<BTreeMap<_, _>>();
    let mut blocks = BTreeMap::new();
    let mut block_id = module.functions[id]
        .blocks
        .iter()
        .map(|block| block.id.0)
        .max()
        .unwrap()
        + 1;
    for block in &source.blocks {
        if block.id == source.blocks[0].id {
            blocks.insert(block.id, module.functions[id].blocks[index].id);
        } else {
            blocks.insert(block.id, BlockId(block_id));
            block_id += 1;
        }
    }
    for block in &source.blocks {
        if block.id == source.blocks[0].id {
            continue;
        }
        let mut cloned = block.clone();
        cloned.id = blocks[&block.id];
        cloned.params = cloned
            .params
            .iter()
            .map(|(value, ty)| (remap(*value), ty.clone()))
            .collect();
        for inst in &mut cloned.body {
            inst.results = inst
                .results
                .iter()
                .map(|(value, ty)| (remap(*value), ty.clone()))
                .collect();
            rewrite_op(&mut inst.op, &remap);
            rewrite_frame_op(&mut inst.op, &inline_frames);
            inst.at = inst.at.take().map(|at| At {
                site: at.site,
                frame: inline_frames[&at.frame],
            });
            if let Some(at) = &inst.at {
                rewrite_charge_class(&mut inst.op, owned[&at.frame]);
            }
        }
        rewrite_term(&mut cloned.end.term, &remap);
        for target in targets_mut(&mut cloned.end.term) {
            target.block = blocks[&target.block];
        }
        cloned.end.at = cloned.end.at.take().map(|at| At {
            site: at.site,
            frame: inline_frames[&at.frame],
        });
        module.functions.get_mut(id).unwrap().blocks.push(cloned);
    }
    let call_block = &mut module.functions.get_mut(id).unwrap().blocks[index];
    let mut entry = source.blocks[0].clone();
    for inst in &mut entry.body {
        inst.results = inst
            .results
            .iter()
            .map(|(value, ty)| (remap(*value), ty.clone()))
            .collect();
        rewrite_op(&mut inst.op, &remap);
        rewrite_frame_op(&mut inst.op, &inline_frames);
        inst.at = inst.at.take().map(|at| At {
            site: at.site,
            frame: inline_frames[&at.frame],
        });
        if let Some(at) = &inst.at {
            rewrite_charge_class(&mut inst.op, owned[&at.frame]);
        }
    }
    rewrite_term(&mut entry.end.term, &remap);
    for target in targets_mut(&mut entry.end.term) {
        target.block = blocks[&target.block];
    }
    entry.end.at = entry.end.at.take().map(|at| At {
        site: at.site,
        frame: inline_frames[&at.frame],
    });
    call_block.body.push(Inst {
        results: vec![],
        op: Op::EnterInline(root),
        at: None,
    });
    call_block.body.extend(entry.body);
    call_block.end = entry.end;
    let function = module.functions.get_mut(id).unwrap();
    let cloned_blocks: BTreeSet<BlockId> = blocks.values().copied().collect();
    let first_return = function
        .blocks
        .iter()
        .find(|block| matches!(block.end.term, Term::Ret(_)) && cloned_blocks.contains(&block.id))
        .ok_or("被调者没有返回出口")?;
    let Term::Ret(results) = &first_return.end.term else {
        unreachable!()
    };
    let mut types = results
        .iter()
        .map(|value| value_type(function, *value).clone())
        .collect::<Vec<_>>();
    types.extend(
        next.args
            .iter()
            .map(|value| value_type(function, *value).clone()),
    );
    let continuation = BlockId(block_id);
    let params = types
        .into_iter()
        .map(|ty| {
            let value = ValueId(fresh);
            fresh += 1;
            (value, ty)
        })
        .collect::<Vec<_>>();
    let jump_args = params.iter().map(|(value, _)| *value).collect();
    function.blocks.push(Block {
        id: continuation,
        params,
        body: vec![],
        end: Terminator {
            term: Term::Jump(Target {
                block: next.block,
                args: jump_args,
            }),
            at: None,
        },
    });
    for index in 0..function.blocks.len() - 1 {
        let is_cloned = cloned_blocks.contains(&function.blocks[index].id);
        let block = &mut function.blocks[index];
        if !matches!(block.end.term, Term::Ret(_)) || !is_cloned {
            continue;
        }
        let Term::Ret(returned) = &block.end.term else {
            unreachable!()
        };
        // 每个返回块带自己的结果值。
        let return_args = returned
            .iter()
            .copied()
            .chain(next.args.iter().copied())
            .collect::<Vec<_>>();
        block.body.push(Inst {
            results: vec![],
            op: Op::LeaveInline(root),
            at: None,
        });
        block.end = Terminator {
            term: Term::Jump(Target {
                block: continuation,
                args: return_args,
            }),
            at: None,
        };
    }
    Ok(root)
}

fn definitions(block: &Block) -> impl Iterator<Item = &(ValueId, Type)> {
    block
        .params
        .iter()
        .chain(block.body.iter().flat_map(|inst| &inst.results))
}

fn value_type(function: &Function, value: ValueId) -> &Type {
    function
        .blocks
        .iter()
        .flat_map(|block| definitions(block))
        .find(|(id, _)| *id == value)
        .map(|(_, ty)| ty)
        .unwrap_or_else(|| panic!("内联后找不到 {value} 的类型"))
}

fn rewrite_frame_op(op: &mut Op, frames: &BTreeMap<FrameId, FrameId>) {
    match op {
        Op::EnterInline(frame) | Op::LeaveInline(frame) => *frame = frames[frame],
        _ => {}
    }
}

fn rewrite_charge_class(op: &mut Op, owned: bool) {
    let class = match op {
        Op::Charge(class) | Op::ChargeLocal(class, ..) | Op::DebitLocal(class, ..) => class,
        _ => return,
    };
    if *class != ChargeClass::Forced {
        *class = if owned {
            ChargeClass::Owned
        } else {
            ChargeClass::Inherited
        };
    }
}

pub(crate) fn targets_mut(term: &mut Term) -> Vec<&mut Target> {
    match term {
        Term::Br(_, yes, no) => vec![yes, no],
        Term::Jump(target)
        | Term::Yield { next: target, .. }
        | Term::Call { next: target, .. }
        | Term::Next { next: target, .. } => vec![target],
        Term::Ret(_) => vec![],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![&mut normal.target, &mut exhausted.target],
    }
}

/// 内联日志的独立复核：调用不能带挂起状态，调用处的门禁和计费原样保留，新帧归属与调用一致。
pub fn check_inline(before: &Module, after: &Module, entry: &Entry) -> Result<(), String> {
    let Change::Inline { call, frame } = &entry.change else {
        return Err("不是内联条目".into());
    };
    let source = before
        .functions
        .get(&entry.function)
        .ok_or("变换前缺少函数")?;
    let target = after
        .functions
        .get(&entry.function)
        .ok_or("变换后缺少函数")?;
    let block = source
        .blocks
        .iter()
        .find(|block| block.id == *call)
        .ok_or("变换前缺少调用块")?;
    let (callee, layer) = match &block.end.term {
        Term::Call {
            callee,
            state: None,
            ..
        } => (callee, false),
        Term::Next {
            lower,
            state: None,
            ..
        } => (lower, true),
        _ => return Err("被展开的调用不能带挂起状态".into()),
    };
    let callee_function = &before.functions[callee];
    let at = block.end.at.as_ref().ok_or("调用点位点缺失")?;
    let info = target
        .frames
        .get(frame.0 as usize)
        .ok_or("变换后缺少内联帧")?;
    if info.region != *callee || info.layer != layer {
        return Err("内联帧的区域或层标记不符".into());
    }
    let first = frame.0 as usize;
    let end = first
        .checked_add(callee_function.frames.len())
        .ok_or("内联帧范围溢出")?;
    if end > target.frames.len() {
        return Err("变换后缺少被调者的内联帧".into());
    }
    for old in 0..callee_function.frames.len() {
        let expected = frame_site_counts(callee_function, FrameId(old as u32));
        let actual = frame_site_counts(target, FrameId((first + old) as u32));
        // 日志按整次运行的前后两份模块复核：同一帧里后来的遍可以删去位点，不能多出来。
        if !actual
            .iter()
            .all(|(site, count)| expected.get(site).is_some_and(|expected| count <= expected))
        {
            return Err("被调者的位点或位点次数被改变".into());
        }
    }
    let caller = info.caller.as_ref().ok_or("内联帧缺调用者")?;
    if caller.frame != at.frame || caller.site != at.site {
        return Err("内联帧的调用者或位点不符".into());
    }
    let expected_owner = callee_function
        .header
        .owner
        .clone()
        .or(source.frames[at.frame.0 as usize].owner.clone());
    if info.owner != expected_owner {
        return Err("内联帧归属不符".into());
    }
    // 被调者里没展开的进入下层不能搬进调用者；看变换后的被调者（它的下层已先展开）。
    let unexpanded = after
        .functions
        .get(callee)
        .ok_or("变换后缺少被调者")?
        .blocks
        .iter()
        .any(|block| matches!(block.end.term, Term::Next { .. }));
    if unexpanded
        || callee_function
            .blocks
            .iter()
            .any(|block| matches!(block.end.term, Term::Yield { .. }))
        || reaches(before, callee, callee)
    {
        return Err("内联了带层、可能挂起或递归的被调者".into());
    }
    let result = target
        .blocks
        .iter()
        .find(|block| block.id == *call)
        .ok_or("变换后缺少调用块")?;
    if result.end.at.as_ref() == Some(at) {
        return Err("调用仍留在原块".into());
    }
    if result.body.len() < block.body.len() + 1
        || result.body[..block.body.len()] != block.body
        || result.body[block.body.len()].op != Op::EnterInline(*frame)
    {
        return Err("调用处的门禁、计费或进入帧操作被改动".into());
    }
    if !target.blocks.iter().any(|block| {
        block
            .body
            .iter()
            .any(|inst| inst.op == Op::LeaveInline(*frame))
    }) {
        return Err("内联帧没有结束局部的出口".into());
    }
    Ok(())
}

fn frame_site_counts(function: &Function, frame: FrameId) -> BTreeMap<Site, usize> {
    let mut counts = BTreeMap::new();
    for block in &function.blocks {
        for at in block
            .body
            .iter()
            .filter_map(|inst| inst.at.as_ref())
            .chain(block.end.at.as_ref())
        {
            if at.frame == frame {
                *counts.entry(at.site.clone()).or_default() += 1;
            }
        }
    }
    counts
}
