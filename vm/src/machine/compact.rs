//! 优化代码的紧凑映像：第一次执行一个优化函数时，把它的字节码译成定长 16 字节的指令，由
//! 一个只碰字寄存器的循环执行。
//!
//! 字节码仍是唯一的权威形式：装载校验、缓存、挂起和恢复都只看它，映像不序列化，每条紧凑
//! 指令记着它来自哪个字节码位置，报故障、交回执行循环都换回那个位置。译码时按静态信息化简：
//! - 只由常量写过一次的寄存器当立即数用；块内传播复制和常量；
//! - 只有一条转移的块并进跳到它的地方，条件已知的转移直接接过去，对同一个字的上下界判断合成一条；
//! - 计费往后挪过不失败、不改世界的指令，相邻的合成一条（余量不够时逐次扣，故障位点不变）；
//! - 按字的取值区间去掉恒定的界内判断（循环变量的上下界由循环自己的判断给出）；
//! - 从资源根出发、只经字段的位置在译码时链接好；只为这种访问而算的投影不再执行；
//! - 结果没人读的纯指令删去（挂起点按恢复表算活）。
//!
//! 译不进映像的指令分两种：字层面的交给 `opt_step`，执行形的交回执行循环。

use super::*;
use crate::opt::{OptOp, Reinterpret, Step, eval};
use faux_exec::number::{Number, Overflow};
use faux_mid::ir::{ArithOp, ChargeClass, Cmp};
use faux_runtime::{ResourceArrayPlan, ResourceWordPlan};

/// 紧凑指令。寄存器是字寄存器组里的下标，转移去向是映像里的下标。
#[derive(Clone, Copy, Debug)]
enum Op {
    /// 交回执行循环。
    Exit,
    /// 由 `opt_step` 执行。
    Step,
    Word(u16, u64),
    Move(u16, u16),
    Compare(u16, Cmp, bool, u16, u16),
    CompareImm(u16, Cmp, u16, i32),
    Jump(u16),
    /// 相等、有符号小于、无符号小于。
    BranchEq(u16, u16, u16, u16),
    BranchLess(u16, u16, u16, u16),
    BranchBelow(u16, u16, u16, u16),
    BranchEqImm(u16, i32, u16, u16),
    BranchLessImm(u16, i32, u16, u16),
    /// 字减去下界后（按无符号）小于宽度。
    BranchWithin(u16, i32, u32, u16, u16),
    /// i32 算术；`*Or0` 溢出时写 0，不报故障。
    Add32(u16, u16, u16),
    Sub32(u16, u16, u16),
    Mul32(u16, u16, u16),
    Add32Imm(u16, u16, i32),
    Mul32Imm(u16, u16, i32),
    Add32Or0(u16, u16, u16),
    Sub32Or0(u16, u16, u16),
    Mul32Or0(u16, u16, u16),
    Add32ImmOr0(u16, u16, i32),
    Mul32ImmOr0(u16, u16, i32),
    /// 先乘立即数再加，两步各自溢出时写 0。
    MulAdd32Or0(u16, u16, i32, u16),
    /// 除数是非零常量，且不是 -1。
    Rem32Imm(u16, u16, i32),
    Div32Imm(u16, u16, i32),
    AddFix(u16, u16, u16),
    SubFix(u16, u16, u16),
    MulFix(u16, u16, u16),
    /// 其余整数和定点算术，运算在附表里。
    Arith(u16, u16, u16, u16),
    /// i32 转 `fix`。
    FixFrom32(u16, u16),
    /// `fix` 的整数部分（向零取整）转 i32。
    FixTo32(u16, u16),
    /// 带符号扩展：移位的位数。
    Extend(u16, u16, u8),
    Select(u16, u16, u16, u16),
    Check(Fault, u16),
    /// 计费；`Owned` 总计燃料，`Entry` 看入口的计量。
    ChargeOwned,
    ChargeEntry,
    /// 连续几次计费，各自的位置在附表里。
    ChargeOwnedMany(u16, u16),
    ChargeEntryMany(u16, u16),
    ChargeOwnedJump(u16),
    ChargeEntryJump(u16),
    /// 计一次费（总计燃料）再按有符号小于立即数转移。
    ChargeOwnedLessImm(u16, i32, u16, u16),
    /// 循环步进：加常量（溢出写 0），计一次费（总计燃料），再按有符号小于立即数转移。
    StepOwnedLessImm(u16, i16, i32, u16, u16),
    /// 静态资源位置上的一个字。
    LoadResource(u16, u16),
    StoreResource(u16, u16),
    /// 静态资源数组的一个字元素：结果、位置、下标。
    LoadElement(u16, u16, u16),
}

const NONE: u32 = u32::MAX;

pub(super) struct Image {
    code: Vec<Op>,
    /// 每条紧凑指令来自的字节码位置。
    pcs: Vec<u32>,
    /// 字节码位置 → 映像下标；只有会从执行循环进来的位置有值。
    entries: Vec<u32>,
    ariths: Vec<(ArithOp, Number, bool)>,
    charges: Vec<u32>,
    words: Vec<(ResourceWordPlan, u64)>,
    arrays: Vec<ResourceArrayPlan>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operand {
    Reg(Reg),
    Imm(i32),
}

/// 译码中的一条指令，操作数还是字节码寄存器。
#[derive(Clone, Debug)]
enum Node {
    Word(Reg, u64),
    Move(Reg, Reg),
    Compare(Reg, Cmp, bool, Reg, Operand),
    /// 最后一项：溢出时是否报故障（否则写 0）。
    Arith(Reg, ArithOp, Number, Reg, Operand, bool),
    MulAdd(Reg, Reg, i32, Reg),
    /// i32 与 `fix` 互转，都不失败；为真时是 i32 转 `fix`。
    Convert(Reg, bool, Reg),
    Extend(Reg, Reg, u8),
    Select(Reg, Reg, Reg, Reg),
    Check(Fault, Reg),
    /// 是否总计燃料；字节码位置各一项。
    Charge(bool, Vec<u32>),
    LoadResource(Reg, u16),
    StoreResource(u16, Reg),
    LoadElement(Reg, u16, Reg),
    /// 交给 `opt_step`；是否可以在结果没人读时删去。
    Step(bool),
}

#[derive(Clone, Debug)]
enum End {
    Jump(usize),
    Branch(Cmp, bool, Reg, Operand, usize, usize),
    /// 有符号闭区间 [低, 高) 内去前者，否则去后者。
    Within(Reg, i32, u32, usize, usize),
    /// 交回执行循环的指令，之后可能从这些块再进来。
    Exit(Vec<usize>),
}

struct Block {
    nodes: Vec<(u32, Node)>,
    end: End,
    end_pc: u32,
    /// 恢复表里的位置：只有恢复表列出的寄存器有值，前面学到的事实不能带过来。
    resume: bool,
}

#[derive(Clone, Copy)]
enum Fact {
    Const(u64),
    Copy(Reg),
    Compare(Cmp, bool, Reg, Operand),
}

/// 静态资源位置：能当一个字读写，或是字元素的数组，或只是中间的记录。
enum Static {
    Word(u16),
    Array(u16),
    Record,
}

const I32: Number = Number::Integer { bits: 32, signed: true, overflow: Overflow::Check };

fn negate(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Eq => Cmp::Ne,
        Cmp::Ne => Cmp::Eq,
        Cmp::Lt => Cmp::Ge,
        Cmp::Ge => Cmp::Lt,
        Cmp::Gt => Cmp::Le,
        Cmp::Le => Cmp::Gt,
    }
}

fn mirror(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Lt => Cmp::Gt,
        Cmp::Gt => Cmp::Lt,
        Cmp::Le => Cmp::Ge,
        Cmp::Ge => Cmp::Le,
        same => same,
    }
}

fn compare(cmp: Cmp, signed: bool, left: u64, right: u64) -> bool {
    eval::holds(cmp, if signed { (left as i64).cmp(&(right as i64)) } else { left.cmp(&right) })
}

/// 有符号比较立即数成立的半开区间；两端用 i64 的极值表示无界。
fn interval(cmp: Cmp, imm: i32) -> Option<(i64, i64)> {
    let imm = i64::from(imm);
    match cmp {
        Cmp::Lt => Some((i64::MIN, imm)),
        Cmp::Le => Some((i64::MIN, imm + 1)),
        Cmp::Gt => Some((imm + 1, i64::MAX)),
        Cmp::Ge => Some((imm, i64::MAX)),
        Cmp::Eq | Cmp::Ne => None,
    }
}

/// 可能报除零的算术：除数不是非零常量。
fn divides(op: ArithOp, right: Operand) -> bool {
    matches!(op, ArithOp::Div | ArithOp::Rem) && !matches!(right, Operand::Imm(value) if value != 0)
}

impl Node {
    fn reads(&self, op: &Ins, mut each: impl FnMut(Reg)) {
        let mut operand = |right: &Operand| if let Operand::Reg(reg) = right { each(*reg) };
        match self {
            Node::Word(..) | Node::Charge(..) | Node::LoadResource(..) => {}
            Node::Compare(_, _, _, left, right) | Node::Arith(_, _, _, left, right, _) => {
                operand(right);
                each(*left);
            }
            Node::MulAdd(_, left, _, right) => [*left, *right].into_iter().for_each(each),
            Node::Move(_, src) | Node::Convert(_, _, src) | Node::Extend(_, src, _) | Node::Check(_, src)
            | Node::StoreResource(_, src) | Node::LoadElement(_, _, src) => each(*src),
            Node::Select(_, test, yes, no) => [*test, *yes, *no].into_iter().for_each(each),
            Node::Step(_) => match op {
                Ins::Opt(op) => op.reads().into_iter().for_each(each),
                Ins::Resource(..) => {}
                _ => unreachable!(),
            },
        }
    }

    fn writes(&self, op: &Ins, mut each: impl FnMut(Reg)) {
        match self {
            Node::Word(dst, _) | Node::Move(dst, _) | Node::Compare(dst, ..) | Node::Arith(dst, ..)
            | Node::MulAdd(dst, ..) | Node::Convert(dst, ..) | Node::Extend(dst, ..) | Node::Select(dst, ..)
            | Node::LoadResource(dst, _) | Node::LoadElement(dst, ..) => each(*dst),
            Node::Check(..) | Node::Charge(..) | Node::StoreResource(..) => {}
            Node::Step(_) => match op {
                Ins::Opt(op) => op.writes().into_iter().for_each(each),
                Ins::Resource(dst, _) => each(*dst),
                _ => unreachable!(),
            },
        }
    }

    /// 不失败、不碰世界，结果没人读就可以删，也可以和计费换位。
    fn pure(&self) -> bool {
        match self {
            Node::Word(..) | Node::Move(..) | Node::Compare(..) | Node::MulAdd(..) | Node::Extend(..)
            | Node::Convert(..) | Node::Select(..) => true,
            Node::Arith(_, op, _, _, right, fails) => !fails && !divides(*op, *right),
            Node::Step(removable) => *removable,
            _ => false,
        }
    }
}

/// 结果没人读时可以删去的 `opt_step` 指令。
fn removable(op: &OptOp) -> bool {
    use OptOp::*;
    matches!(
        op,
        Entry(..) | Value(..) | Clone(..) | Float(..) | FloatCompare(..) | TotalCompare(..) | Bound(..)
            | Clamp(..) | InBounds(..) | SelectSide(..) | EntryName(..) | TextPayload(..) | TextWord(..)
            | Unary(_, crate::opt::Unary::Floor | crate::opt::Unary::SinTurns | crate::opt::Unary::CosTurns
                | crate::opt::Unary::FitI32, ..)
    )
}

/// 交给执行循环的指令会不会改写它提到的这个寄存器。执行形指令不区分读写，能确定只读的几种
/// 之外都当作会改写。
fn written(op: &Ins, reg: Reg) -> bool {
    match op {
        Ins::Read(dst, _) | Ins::Invoke { dst, .. } => *dst == reg,
        Ins::Return(_) | Ins::Branch(..) | Ins::Write(..) | Ins::Put(..) | Ins::Remove(..) | Ins::Insert(..)
        | Ins::Erase(..) | Ins::Sort(_) | Ins::Clear(_) => false,
        _ => true,
    }
}

/// 寄存器集合。
#[derive(Clone, PartialEq)]
struct Bits(Vec<u64>);
impl Bits {
    fn new(count: usize) -> Self { Self(vec![0; count.div_ceil(64)]) }
    fn has(&self, reg: Reg) -> bool { self.0[reg / 64] >> (reg % 64) & 1 != 0 }
    fn add(&mut self, reg: Reg) { self.0[reg / 64] |= 1 << (reg % 64); }
    fn drop(&mut self, reg: Reg) { self.0[reg / 64] &= !(1 << (reg % 64)); }
    fn merge(&mut self, other: &Self) { for (left, right) in self.0.iter_mut().zip(&other.0) { *left |= right; } }
}

struct Builder<'a> {
    func: &'a Function,
    symbols: &'a [u32],
    world: &'a World,
    /// 整个函数里只写过一次、写的是常量的寄存器。
    consts: Vec<Option<u64>>,
    /// 只写过一次的位置寄存器：资源编号和字段路径。
    places: Vec<Option<(u32, Vec<u32>)>>,
    statics: Vec<Option<Static>>,
    /// 每个寄存器被读的次数（恢复表里列出也算一次）；执行形指令提到的都算读。
    reads: Vec<u32>,
    writes: Vec<u32>,
    blocks: Vec<Block>,
    /// 字节码位置 → 以它开头的块。
    starts: Vec<usize>,
    image: Image,
}

impl Image {
    /// 译一个优化函数。寄存器或指令数超出 16 位编号的函数没有映像。
    pub(super) fn build(func: &Function, symbols: &[u32], world: &World) -> Option<Self> {
        let limit = usize::from(u16::MAX);
        if func.registers.words >= limit || func.ops.len() * 2 >= limit {
            return None;
        }
        let mut builder = Builder {
            func,
            symbols,
            world,
            consts: vec![None; func.types.len()],
            places: vec![],
            statics: vec![],
            reads: vec![0; func.types.len()],
            writes: vec![0; func.types.len()],
            blocks: vec![],
            starts: vec![usize::MAX; func.ops.len() + 1],
            image: Image { code: vec![], pcs: vec![], entries: vec![NONE; func.ops.len() + 1], ariths: vec![],
                charges: vec![], words: vec![], arrays: vec![] },
        };
        builder.scan();
        builder.split();
        builder.thread();
        builder.simplify();
        builder.bound();
        builder.thread();
        builder.merge();
        builder.step_in_place();
        builder.sink_charges();
        builder.sweep();
        builder.fuse();
        builder.encode()
    }
}

impl Builder<'_> {
    /// 单次写的常量和静态资源位置。
    fn scan(&mut self) {
        let func = self.func;
        let count = func.types.len();
        let mut writes = std::mem::take(&mut self.writes);
        writes[..func.params].fill(2);
        for op in &func.ops {
            match op {
                Ins::Opt(op) => {
                    op.writes().into_iter().for_each(|reg| writes[reg] += 1);
                    op.reads().into_iter().for_each(|reg| self.reads[reg] += 1);
                }
                other => crate::code::mentions(other, &mut |reg| {
                    writes[reg] += u32::from(written(other, reg));
                    if !matches!(other, Ins::Resource(..)) { self.reads[reg] += 1; }
                }),
            }
        }
        for reg in func.resume.iter().flat_map(|resume| resume.slots.iter().chain(&resume.window)).flat_map(|carried| &carried.regs) {
            self.reads[*reg] += 1;
        }
        self.writes = writes;
        let writes = &self.writes;
        let mut places: Vec<Option<(u32, Vec<u32>)>> = vec![None; count];
        // 定义支配使用，但编排顺序不保证先见到定义，所以扫到不再变化为止。
        loop {
            let mut changed = false;
            for (pc, op) in func.ops.iter().enumerate() {
                let (dst, place) = match op {
                    Ins::Opt(OptOp::Word(dst, word)) if writes[*dst] == 1 => {
                        self.consts[*dst] = Some(*word);
                        continue;
                    }
                    Ins::Resource(dst, _) if writes[*dst] == 1 => (*dst, Some((self.symbols[pc], vec![]))),
                    Ins::Opt(OptOp::Project(dst, src, Step::Field(_))) if writes[*dst] == 1 => {
                        (*dst, places[*src].as_ref().map(|(id, path)| {
                            (*id, path.iter().copied().chain([self.symbols[pc]]).collect())
                        }))
                    }
                    _ => continue,
                };
                if places[dst].is_none() && place.is_some() {
                    places[dst] = place;
                    changed = true;
                }
            }
            if !changed { break; }
        }
        self.statics = places.iter().map(|place| {
            let (id, path) = place.as_ref()?;
            self.link(*id, path)
        }).collect();
        self.places = places;
    }

    fn link(&mut self, id: u32, path: &[u32]) -> Option<Static> {
        let data = self.world.native_read();
        if let Ok(plan) = data.link_resource_word(id, path) {
            data.load_resource_word(&plan).ok()?;
            self.image.words.push((plan, path.len() as u64));
            return Some(Static::Word(u16::try_from(self.image.words.len() - 1).ok()?));
        }
        if let Ok(plan) = data.link_resource_array(id, path) {
            self.image.arrays.push(plan);
            return Some(Static::Array(u16::try_from(self.image.arrays.len() - 1).ok()?));
        }
        data.has_resource_record(id, path).then_some(Static::Record)
    }

    fn operand(&self, reg: Reg) -> Operand {
        match self.consts[reg].map(|word| i32::try_from(word as i64)) {
            Some(Ok(value)) => Operand::Imm(value),
            _ => Operand::Reg(reg),
        }
    }

    /// 比较规整成左边是寄存器；无符号的大小比较两边都留寄存器。
    fn comparison(&self, cmp: Cmp, signed: bool, left: Reg, right: Reg) -> (Cmp, bool, Reg, Operand) {
        if !signed && !matches!(cmp, Cmp::Eq | Cmp::Ne) {
            return (cmp, signed, left, Operand::Reg(right));
        }
        match (self.operand(left), self.operand(right)) {
            (Operand::Imm(value), Operand::Reg(right)) => (mirror(cmp), signed, right, Operand::Imm(value)),
            (_, right) => (cmp, signed, left, right),
        }
    }

    fn split(&mut self) {
        let func = self.func;
        let count = func.ops.len();
        // 资源根只在有人要逻辑位置时才造：交给执行循环，由它处理常量资源的合并读。
        let rooted: Vec<bool> = func.ops.iter().map(|op| matches!(op, Ins::Resource(dst, _)
            if self.statics[*dst].is_none() || !self.elided(*dst))).collect();
        let mut leader = vec![false; count + 1];
        leader[0] = true;
        let mut targets = vec![vec![]; count];
        for (pc, op) in func.ops.iter().enumerate() {
            let mut op = op.clone();
            targets[pc] = crate::lower::targets_mut(&mut op).into_iter().map(|target| *target).collect();
            for &target in &targets[pc] { leader[target] = true; }
            if !matches!(op, Ins::Opt(_) | Ins::Resource(..)) || rooted[pc] || !targets[pc].is_empty() { leader[pc + 1] = true; }
        }
        for resume in &func.resume { leader[resume.pc] = true; }
        let mut next = 0;
        for (pc, leader) in leader.iter().enumerate().take(count) {
            if *leader { self.starts[pc] = next; next += 1; }
        }
        let mut pc = 0;
        while pc < count {
            let resume = pc != 0 && func.resume.iter().any(|resume| resume.pc == pc);
            let mut nodes = vec![];
            let (end, end_pc) = loop {
                let at = pc as u32;
                let goto = |target: usize| self.starts[target];
                match &func.ops[pc] {
                    Ins::Jump(target) => break (End::Jump(goto(*target)), at),
                    Ins::Branch(test, yes, no) => {
                        break (End::Branch(Cmp::Ne, false, *test, Operand::Imm(0), goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::CompareBranch(cmp, signed, left, right, yes, no)) => {
                        let (cmp, signed, left, right) = self.comparison(*cmp, *signed, *left, *right);
                        break (End::Branch(cmp, signed, left, right, goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::TagBranch(tag, index, yes, no)) => {
                        break (End::Branch(Cmp::Eq, false, *tag, Operand::Imm(*index as i32), goto(*yes), goto(*no)), at);
                    }
                    Ins::Opt(OptOp::ChargeJump(class, target)) => {
                        nodes.push((at, Node::Charge(!matches!(class, ChargeClass::Inherited), vec![at])));
                        break (End::Jump(goto(*target)), at);
                    }
                    Ins::Resource(..) if !rooted[pc] => nodes.push((at, Node::Step(true))),
                    Ins::Opt(op) => {
                        let (node, skip) = self.node(pc, op);
                        nodes.push((at, node));
                        pc += skip;
                    }
                    _ => break (End::Exit(self.after(pc, &targets[pc])), at),
                }
                pc += 1;
                if leader[pc] { break (End::Jump(self.starts[pc]), at); }
            };
            pc = end_pc as usize + 1;
            // 元素读把后一条一起译掉时，块尾的位置跟着往后。
            while pc < count && !leader[pc] { pc += 1; }
            self.blocks.push(Block { nodes, end, end_pc, resume });
        }
    }

    fn after(&self, pc: usize, targets: &[usize]) -> Vec<usize> {
        let mut next: Vec<usize> = targets.iter().map(|target| self.starts[*target]).collect();
        if !matches!(self.func.ops[pc], Ins::Return(_) | Ins::Yield(_) | Ins::Back(_)) && pc + 1 < self.func.ops.len() {
            next.push(self.starts[pc + 1]);
        }
        next
    }

    /// 静态位置的寄存器：所有用到它的指令都直接按链接好的位置访问，不需要位置本身。
    fn elided(&self, reg: Reg) -> bool {
        let direct = self.func.ops.iter().enumerate().filter(|(pc, op)| match op {
            Ins::Opt(OptOp::Project(dst, src, step)) if *src == reg => match step {
                Step::Field(_) => self.statics[*dst].is_some() && self.elided(*dst),
                _ => self.element(*pc).is_some(),
            },
            Ins::Opt(OptOp::LoadWord(_, src)) if *src == reg => matches!(self.statics[reg], Some(Static::Word(_))),
            Ins::Opt(OptOp::StoreWord(dst, _)) if *dst == reg => matches!(self.statics[reg], Some(Static::Word(_))),
            Ins::Opt(OptOp::LoadField(_, src, _)) if *src == reg => self.field(*pc, reg).is_some(),
            _ => false,
        }).count();
        direct == self.reads[reg] as usize
    }

    /// 静态数组上的下标投影，后面紧跟的唯一用法是读这个元素：（数组、下标、结果）。
    fn element(&self, pc: usize) -> Option<(u16, Reg, Reg)> {
        let Ins::Opt(OptOp::Project(place, src, Step::Index(index) | Step::CheckedIndex(index, true))) = &self.func.ops[pc] else { return None };
        let Some(Static::Array(plan)) = self.statics[*src] else { return None };
        let Some(Ins::Opt(OptOp::LoadWord(dst, read))) = self.func.ops.get(pc + 1) else { return None };
        (read == place && self.reads[*place] == 1 && self.writes[*place] == 1).then_some((plan, *index, *dst))
    }

    /// 静态记录上按字段读的那个字。
    fn field(&self, pc: usize, src: Reg) -> Option<(u32, Vec<u32>)> {
        let (id, path) = self.places[src].as_ref()?;
        let path: Vec<u32> = path.iter().copied().chain([self.symbols[pc]]).collect();
        self.world.native_read().link_resource_word(*id, &path).ok()?;
        Some((*id, path))
    }

    /// 直接访问静态资源位置的指令；第二项是一起译掉的后续指令数。
    fn direct(&mut self, pc: usize, op: &OptOp) -> Option<(Node, usize)> {
        Some((match op {
            OptOp::LoadWord(dst, src) => {
                let Some(Static::Word(plan)) = self.statics[*src] else { return None };
                Node::LoadResource(*dst, plan)
            }
            OptOp::StoreWord(dst, src) => {
                let Some(Static::Word(plan)) = self.statics[*dst] else { return None };
                Node::StoreResource(plan, *src)
            }
            OptOp::LoadField(dst, src, _) => {
                let (id, path) = self.field(pc, *src)?;
                let Some(Static::Word(plan)) = self.link(id, &path) else { return None };
                Node::LoadResource(*dst, plan)
            }
            OptOp::Project(dst, _, Step::Field(_)) if self.statics[*dst].is_some() => Node::Step(true),
            OptOp::Project(..) => {
                let (plan, index, dst) = self.element(pc)?;
                return Some((Node::LoadElement(dst, plan, index), 1));
            }
            _ => return None,
        }, 0))
    }

    /// 译一条字层面指令；第二项是一起译掉的后续指令数。
    fn node(&mut self, pc: usize, op: &OptOp) -> (Node, usize) {
        use OptOp as O;
        let arith = |builder: &Self, dst: Reg, op: ArithOp, number: Number, left: Reg, right: Reg, fails: bool| {
            let small = matches!(number, Number::Integer { bits: 32, signed: true, overflow: Overflow::Check });
            if !small { return Node::Arith(dst, op, number, left, Operand::Reg(right), fails); }
            match (op, builder.operand(left), builder.operand(right)) {
                (ArithOp::Add | ArithOp::Mul, Operand::Imm(value), Operand::Reg(right)) => {
                    Node::Arith(dst, op, number, right, Operand::Imm(value), fails)
                }
                (ArithOp::Sub, _, Operand::Imm(value)) if value != i32::MIN => {
                    Node::Arith(dst, ArithOp::Add, number, left, Operand::Imm(-value), fails)
                }
                (ArithOp::Add | ArithOp::Mul, _, right @ Operand::Imm(_)) => Node::Arith(dst, op, number, left, right, fails),
                (ArithOp::Div | ArithOp::Rem, _, right @ Operand::Imm(value)) if value != 0 && value != -1 => {
                    Node::Arith(dst, op, number, left, right, false)
                }
                _ => Node::Arith(dst, op, number, left, Operand::Reg(right), fails),
            }
        };
        if let Some(direct) = self.direct(pc, op) { return direct; }
        let node = match op {
            O::Word(dst, word) => Node::Word(*dst, *word),
            O::Move(dst, src) => Node::Move(*dst, *src),
            O::Compare(dst, cmp, signed, left, right) => {
                let (cmp, signed, left, right) = self.comparison(*cmp, *signed, *left, *right);
                Node::Compare(*dst, cmp, signed, left, right)
            }
            O::IsTag(dst, tag, index) => Node::Compare(*dst, Cmp::Eq, false, *tag, Operand::Imm(*index as i32)),
            O::Arith(dst, op, number, left, right) | O::Checked(dst, op, number, left, right)
                if !matches!(op, ArithOp::Shl | ArithOp::Shr) =>
            {
                arith(self, *dst, *op, *number, *left, *right, true)
            }
            // 未溢出标志没人读：只算值。溢出时照样写 0。
            O::Overflowing(dst, ok, op, number, left, right)
                if !matches!(op, ArithOp::Shl | ArithOp::Shr) && self.reads[*ok] == 0 =>
            {
                arith(self, *dst, *op, *number, *left, *right, false)
            }
            O::Convert(dst, I32, Number::Fix, src) => Node::Convert(*dst, true, *src),
            O::Convert(dst, Number::Fix, I32, src) => Node::Convert(*dst, false, *src),
            O::Payload(dst, src, Reinterpret::Signed(width)) => Node::Extend(*dst, *src, 64 - *width),
            O::Payload(dst, src, Reinterpret::Plain) => Node::Move(*dst, *src),
            O::Select(dst, test, yes, no) => Node::Select(*dst, *test, *yes, *no),
            O::Check(kind, test) => Node::Check(*kind, *test),
            O::Charge(class) => Node::Charge(!matches!(class, ChargeClass::Inherited), vec![pc as u32]),
            other => Node::Step(removable(other)),
        };
        (node, 0)
    }

    /// 跳到空块的直接接到它的去向；跳到只有一条转移的块时把转移抄过来。
    fn thread(&mut self) {
        let follow = |blocks: &[Block], mut at: usize| {
            for _ in 0..blocks.len() {
                match &blocks[at] {
                    Block { nodes, end: End::Jump(next), resume: false, .. } if nodes.is_empty() && *next != at => at = *next,
                    _ => break,
                }
            }
            at
        };
        for index in 0..self.blocks.len() {
            let end = match &self.blocks[index].end {
                End::Jump(next) => {
                    let next = follow(&self.blocks, *next);
                    match &self.blocks[next] {
                        Block { nodes, end: end @ End::Branch(..), resume: false, end_pc } if nodes.is_empty() => {
                            let end = end.clone();
                            self.blocks[index].end_pc = *end_pc;
                            end
                        }
                        _ => End::Jump(next),
                    }
                }
                End::Branch(cmp, signed, left, right, yes, no) => {
                    End::Branch(*cmp, *signed, *left, *right, follow(&self.blocks, *yes), follow(&self.blocks, *no))
                }
                other => other.clone(),
            };
            self.blocks[index].end = end;
        }
    }

    fn successors(end: &End) -> Vec<usize> {
        match end {
            End::Jump(next) => vec![*next],
            End::Branch(.., yes, no) | End::Within(.., yes, no) => vec![*yes, *no],
            End::Exit(next) => next.clone(),
        }
    }

    /// 块内传播复制、常量和比较；只有一个前驱的块接着用前驱留下的事实。
    fn simplify(&mut self) {
        let mut incoming = vec![0u32; self.blocks.len()];
        incoming[0] = 1;
        for block in &self.blocks {
            for next in Self::successors(&block.end) { incoming[next] += 1; }
        }
        let mut handed: Vec<Option<Vec<(Reg, Fact)>>> = (0..self.blocks.len()).map(|_| None).collect();
        for index in 0..self.blocks.len() {
            let mut facts = handed[index].take().unwrap_or_default();
            if incoming[index] != 1 || self.blocks[index].resume { facts.clear(); }
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            for (pc, node) in &mut nodes {
                let op = &self.func.ops[*pc as usize];
                self.rewrite(node, &facts);
                node.writes(op, |reg| forget(&mut facts, reg));
                let fact = match node {
                    Node::Word(dst, word) => Some((*dst, Fact::Const(*word))),
                    Node::Move(dst, src) if dst != src => Some((*dst, Fact::Copy(*src))),
                    Node::Compare(dst, cmp, signed, left, right) if left != dst && *right != Operand::Reg(*dst) => {
                        Some((*dst, Fact::Compare(*cmp, *signed, *left, *right)))
                    }
                    _ => None,
                };
                if facts.len() < 48 { facts.extend(fact); }
            }
            let block = &mut self.blocks[index];
            block.nodes = nodes;
            if let End::Branch(cmp, signed, left, right, yes, no) = &block.end {
                let (mut cmp, mut signed, mut left, mut right, yes, no) = (*cmp, *signed, *left, *right, *yes, *no);
                let word = |reg: Reg| self.consts[reg].or_else(|| match find(&facts, reg) {
                    Some(Fact::Const(word)) => Some(word),
                    _ => None,
                });
                if let Some(Fact::Copy(src)) = find(&facts, left) { left = src; }
                if let Operand::Reg(reg) = right && let Some(Fact::Copy(src)) = find(&facts, reg) { right = Operand::Reg(src); }
                if right == Operand::Imm(0) && matches!(cmp, Cmp::Ne | Cmp::Eq)
                    && let Some(Fact::Compare(inner, inner_signed, inner_left, inner_right)) = find(&facts, left)
                {
                    (cmp, signed, left, right) = (if cmp == Cmp::Ne { inner } else { negate(inner) }, inner_signed, inner_left, inner_right);
                }
                let known = word(left).zip(match right {
                    Operand::Imm(value) => Some(i64::from(value) as u64),
                    Operand::Reg(reg) => word(reg),
                });
                block.end = match known {
                    Some((first, second)) => End::Jump(if compare(cmp, signed, first, second) { yes } else { no }),
                    None => End::Branch(cmp, signed, left, right, yes, no),
                };
            }
            if let End::Exit(_) = &block.end {
                let op = &self.func.ops[block.end_pc as usize];
                crate::code::mentions(op, &mut |reg| if written(op, reg) { forget(&mut facts, reg) });
            }
            for next in Self::successors(&block.end) {
                if next > index && incoming[next] == 1 { handed[next] = Some(facts.clone()); }
            }
        }
    }

    fn rewrite(&self, node: &mut Node, facts: &[(Reg, Fact)]) {
        let swap = |reg: &mut Reg| if let Some(Fact::Copy(src)) = find(facts, *reg) { *reg = src; };
        let word = |reg: Reg| self.consts[reg].or_else(|| match find(facts, reg) {
            Some(Fact::Const(word)) => Some(word),
            _ => None,
        });
        match node {
            Node::Compare(_, _, _, left, right) | Node::Arith(_, _, _, left, right, _) => {
                swap(left);
                if let Operand::Reg(reg) = right { swap(reg); }
            }
            Node::Move(_, src) | Node::Convert(_, _, src) | Node::Extend(_, src, _) | Node::Check(_, src)
            | Node::StoreResource(_, src) | Node::LoadElement(_, _, src) => swap(src),
            Node::Select(_, test, yes, no) => { swap(test); swap(yes); swap(no); }
            _ => {}
        }
        if let Node::Move(dst, src) = node && let Some(word) = word(*src) { *node = Node::Word(*dst, word); }
    }

    /// 各字的取值区间沿控制流传播，恒真或恒假的转移改成跳转。
    /// 循环里还在变的界放宽到函数里出现过的下一个常量，所以很快稳定，又停在循环自己的上下界上。
    fn bound(&mut self) {
        type Range = (i64, i64);
        const ANY: Range = (i64::MIN, i64::MAX);
        const INT: Range = (i32::MIN as i64, i32::MAX as i64);
        // 只跟踪被判断的寄存器和它们的值经复制、加、乘来自的寄存器；其余共用 0 号，恒为任意值。
        let mut slots = vec![0usize; self.func.types.len()];
        let mut registers = 1;
        let mut wanted: Vec<Reg> = self.blocks.iter().filter_map(|block| match block.end {
            End::Branch(_, _, left, Operand::Imm(_), ..) => Some(left),
            _ => None,
        }).collect();
        let mut sources: Vec<(Reg, Reg)> = vec![];
        for (_, node) in self.blocks.iter().flat_map(|block| &block.nodes) {
            match node {
                Node::Move(dst, src) => sources.push((*dst, *src)),
                Node::Arith(dst, ArithOp::Add | ArithOp::Mul, I32, left, right, _) => {
                    sources.push((*dst, *left));
                    if let Operand::Reg(right) = right { sources.push((*dst, *right)); }
                }
                _ => {}
            }
        }
        sources.sort_unstable();
        while let Some(reg) = wanted.pop() {
            if slots[reg] != 0 { continue; }
            slots[reg] = registers;
            registers += 1;
            let first = sources.partition_point(|(dst, _)| *dst < reg);
            wanted.extend(sources[first..].iter().take_while(|(dst, _)| *dst == reg).map(|(_, src)| *src));
        }
        if registers == 1 || registers * self.blocks.len() > 1 << 20 { return; }
        let slots = &slots;
        let mut marks = vec![i64::MIN, INT.0, -1, 0, 1, INT.1, i64::MAX];
        for block in &self.blocks {
            if let End::Branch(_, _, _, Operand::Imm(imm), ..) = block.end { marks.extend([-1, 0, 1].map(|step| i64::from(imm) + step)); }
            for (_, node) in &block.nodes {
                if let Node::Word(_, word) = node { marks.push(*word as i64); }
            }
        }
        marks.sort_unstable();
        marks.dedup();
        let hull = |left: Range, right: Range| (left.0.min(right.0), left.1.max(right.1));
        let exact = |low: Option<i64>, high: Option<i64>, fails: bool| -> Range {
            match (low, high) {
                (Some(low), Some(high)) if low >= INT.0 && high <= INT.1 => (low, high),
                (Some(low), Some(high)) if low <= INT.1 && high >= INT.0 => {
                    let range = (low.max(INT.0), high.min(INT.1));
                    // 不报故障的算术溢出时写 0。
                    if fails { range } else { hull(range, (0, 0)) }
                }
                _ => INT,
            }
        };
        let transfer = |block: &Block, state: &mut Vec<Range>| {
            for (pc, node) in &block.nodes {
                let int = |reg: Reg| { let range = state[slots[reg]]; if range.0 >= INT.0 && range.1 <= INT.1 { range } else { INT } };
                let value = match node {
                    Node::Word(_, word) => (*word as i64, *word as i64),
                    Node::Move(_, src) => state[slots[*src]],
                    Node::Compare(..) => (0, 1),
                    Node::Arith(_, op @ (ArithOp::Add | ArithOp::Mul), I32, left, Operand::Imm(imm), fails) => {
                        let (range, imm) = (int(*left), i64::from(*imm));
                        match op {
                            ArithOp::Add => exact(Some(range.0 + imm), Some(range.1 + imm), *fails),
                            _ => {
                                let (first, second) = (range.0 * imm, range.1 * imm);
                                exact(Some(first.min(second)), Some(first.max(second)), *fails)
                            }
                        }
                    }
                    Node::Arith(_, ArithOp::Add, I32, left, Operand::Reg(right), fails) => {
                        let (left, right) = (int(*left), int(*right));
                        exact(Some(left.0 + right.0), Some(left.1 + right.1), *fails)
                    }
                    Node::Arith(_, _, I32, ..) => INT,
                    _ => ANY,
                };
                node.writes(&self.func.ops[*pc as usize], |reg| if slots[reg] != 0 { state[slots[reg]] = value });
            }
            if let End::Exit(_) = block.end {
                let op = &self.func.ops[block.end_pc as usize];
                crate::code::mentions(op, &mut |reg| if slots[reg] != 0 && written(op, reg) { state[slots[reg]] = ANY });
            }
        };
        // 块尾和被判断的寄存器同值的寄存器：之后没有改写过的复制。
        let equals = |block: &Block, tested: Reg| -> Vec<Reg> {
            let mut same = vec![tested];
            let mut changed: Vec<Reg> = vec![];
            for (pc, node) in block.nodes.iter().rev() {
                if let Node::Move(dst, src) = node && !changed.contains(dst) && !changed.contains(src) {
                    if same.contains(src) && !same.contains(dst) { same.push(*dst); } else if same.contains(dst) && !same.contains(src) { same.push(*src); }
                }
                node.writes(&self.func.ops[*pc as usize], |reg| changed.push(reg));
                if changed.contains(&tested) { break; }
            }
            same
        };
        let decide = |block: &Block, state: &[Range]| -> Option<bool> {
            let End::Branch(cmp, signed, left, Operand::Imm(imm), ..) = block.end else { return None };
            let (range, imm) = (state[slots[left]], i64::from(imm));
            match cmp {
                Cmp::Eq | Cmp::Ne if range.1 < imm || range.0 > imm => Some(cmp == Cmp::Ne),
                Cmp::Eq | Cmp::Ne if range == (imm, imm) => Some(cmp == Cmp::Eq),
                Cmp::Lt | Cmp::Ge if signed && range.1 < imm => Some(cmp == Cmp::Lt),
                Cmp::Lt | Cmp::Ge if signed && range.0 >= imm => Some(cmp == Cmp::Ge),
                Cmp::Gt | Cmp::Le if signed && range.0 > imm => Some(cmp == Cmp::Gt),
                Cmp::Gt | Cmp::Le if signed && range.1 <= imm => Some(cmp == Cmp::Le),
                _ => None,
            }
        };
        let mut states: Vec<Option<Vec<Range>>> = vec![None; self.blocks.len()];
        let mut visits = vec![0u32; self.blocks.len()];
        let mut queue = std::collections::BTreeSet::from([0]);
        states[0] = Some(vec![ANY; registers]);
        for resume in &self.func.resume {
            let start = self.starts[resume.pc];
            states[start] = Some(vec![ANY; registers]);
            queue.insert(start);
        }
        while let Some(index) = queue.pop_first() {
            let block = &self.blocks[index];
            let mut state = states[index].clone().unwrap();
            transfer(block, &mut state);
            let edges: Vec<(usize, Option<(Vec<Reg>, Range)>)> = match &block.end {
                End::Branch(cmp, signed, left, Operand::Imm(imm), yes, no) => {
                    let decided = decide(block, &state);
                    [(*yes, *cmp, true), (*no, negate(*cmp), false)].into_iter()
                        .filter(|(.., taken)| decided.is_none_or(|known| known == *taken))
                        .map(|(next, cmp, _)| {
                            let range = match cmp {
                                Cmp::Eq => Some((i64::from(*imm), i64::from(*imm))),
                                Cmp::Ne => None,
                                _ if !signed => None,
                                _ => interval(cmp, *imm).map(|(low, high)| (low, if high == i64::MAX { high } else { high - 1 })),
                            };
                            (next, range.map(|range| (equals(block, *left), range)))
                        })
                        .collect()
                }
                end => Self::successors(end).into_iter().map(|next| (next, None)).collect(),
            };
            for (next, refine) in edges {
                let mut out = state.clone();
                if let Some((regs, range)) = refine {
                    for slot in regs.into_iter().map(|reg| slots[reg]).filter(|slot| *slot != 0) {
                        out[slot] = (out[slot].0.max(range.0), out[slot].1.min(range.1));
                    }
                }
                let changed = match &mut states[next] {
                    None => { states[next] = Some(out); true }
                    Some(known) => {
                        let mut changed = false;
                        for (old, new) in known.iter_mut().zip(out) {
                            let mut merged = hull(*old, new);
                            if merged == *old { continue; }
                            if visits[next] > 1 {
                                if merged.0 < old.0 { merged.0 = marks[marks.partition_point(|mark| *mark <= merged.0) - 1]; }
                                if merged.1 > old.1 { merged.1 = marks[marks.partition_point(|mark| *mark < merged.1)]; }
                            }
                            *old = merged;
                            changed = true;
                        }
                        changed
                    }
                };
                if changed { visits[next] += 1; queue.insert(next); }
            }
        }
        let mut ends = vec![];
        for (index, block) in self.blocks.iter().enumerate() {
            let Some(state) = &states[index] else { continue };
            let End::Branch(.., yes, no) = block.end else { continue };
            let mut state = state.clone();
            transfer(block, &mut state);
            if let Some(known) = decide(block, &state) { ends.push((index, if known { yes } else { no })); }
        }
        for (index, target) in ends { self.blocks[index].end = End::Jump(target); }
    }

    /// 只有一个前驱、由它直接跳来的块并进前驱。
    fn merge(&mut self) {
        let reachable = self.reachable();
        let mut incoming = vec![0u32; self.blocks.len()];
        incoming[0] = 2;
        for resume in &self.func.resume { incoming[self.starts[resume.pc]] = 2; }
        for (block, _) in self.blocks.iter().zip(&reachable).filter(|(_, reachable)| **reachable) {
            // 从执行循环进来的块要有自己的入口。
            let weight = if matches!(block.end, End::Exit(_)) { 2 } else { 1 };
            for next in Self::successors(&block.end) { incoming[next] += weight; }
        }
        for index in 0..self.blocks.len() {
            if !reachable[index] { continue; }
            while let End::Jump(next) = self.blocks[index].end && next != index && incoming[next] == 1 {
                let nodes = std::mem::take(&mut self.blocks[next].nodes);
                self.blocks[index].nodes.extend(nodes);
                self.blocks[index].end = self.blocks[next].end.clone();
                self.blocks[index].end_pc = self.blocks[next].end_pc;
                // 并走的块不再可达；它的去向由前驱接手，入边数不变。
                incoming[next] = 0;
                self.blocks[next].end = End::Jump(next);
            }
        }
    }

    /// 循环头上先算好的 `n = x + k` 在回边上写回 `x`：如果到那里 `x` 还没变过，就在 `x` 上原地加，
    /// 之后的判断也看 `x`；`n` 没有别人读时随后删去。
    fn step_in_place(&mut self) {
        let mut sums = std::collections::BTreeMap::new();
        for (_, node) in self.blocks.iter().flat_map(|block| &block.nodes) {
            if let Node::Arith(next, ArithOp::Add, I32, from, Operand::Imm(step), _) = node && self.writes[*next] == 1 && next != from {
                sums.insert(*next, (*from, *step));
            }
        }
        let pairs: std::collections::BTreeSet<(Reg, Reg)> = self.blocks.iter().flat_map(|block| &block.nodes).filter_map(|(_, node)| match node {
            Node::Move(dst, next) if sums.get(next).is_some_and(|(from, _)| from == dst) => Some((*next, *dst)),
            _ => None,
        }).collect();
        for (next, from) in pairs {
            let step = sums[&next].1;
            // `n = x + k` 是否成立：算出 `n` 时成立，改写 `x` 后不成立；各入边都成立才算成立。
            let walk = |block: &Block, mut holds: bool| {
                for (pc, node) in &block.nodes {
                    let mut hit = false;
                    node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == from || reg == next);
                    if hit { holds = matches!(node, Node::Arith(dst, ArithOp::Add, ..) if *dst == next); }
                }
                if let End::Exit(_) = block.end {
                    let op = &self.func.ops[block.end_pc as usize];
                    crate::code::mentions(op, &mut |reg| if (reg == from || reg == next) && written(op, reg) { holds = false });
                }
                holds
            };
            let mut entry = vec![true; self.blocks.len()];
            entry[0] = false;
            for resume in &self.func.resume { entry[self.starts[resume.pc]] = false; }
            loop {
                let mut changed = false;
                for (index, block) in self.blocks.iter().enumerate() {
                    if walk(block, entry[index]) { continue; }
                    for successor in Self::successors(&block.end) { changed |= std::mem::replace(&mut entry[successor], false); }
                }
                if !changed { break; }
            }
            for (index, block) in self.blocks.iter_mut().enumerate() {
                let mut holds = entry[index];
                let mut same = false;
                for (pc, node) in &mut block.nodes {
                    if holds && matches!(node, Node::Move(dst, src) if *dst == from && *src == next) {
                        *node = Node::Arith(from, ArithOp::Add, I32, from, Operand::Imm(step), false);
                        (holds, same) = (false, true);
                        continue;
                    }
                    let mut hit = false;
                    node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == from || reg == next);
                    if hit {
                        holds = matches!(node, Node::Arith(dst, ArithOp::Add, ..) if *dst == next);
                        same = false;
                    }
                }
                if same && let End::Branch(_, _, left, ..) = &mut block.end && *left == next { *left = from; }
            }
        }
    }

    /// 计费往后挪到下一条可能失败或碰世界的指令之前，相邻的合起来。
    fn sink_charges(&mut self) {
        for block in &mut self.blocks {
            let mut out: Vec<(u32, Node)> = Vec::with_capacity(block.nodes.len());
            let mut held: Option<(u32, bool, Vec<u32>)> = None;
            for (pc, node) in block.nodes.drain(..) {
                match node {
                    Node::Charge(owned, mut pcs) => match &mut held {
                        Some((_, same, list)) if *same == owned => list.append(&mut pcs),
                        _ => {
                            if let Some((pc, owned, list)) = held.replace((pc, owned, pcs)) { out.push((pc, Node::Charge(owned, list))); }
                        }
                    },
                    node => {
                        if !node.pure() && let Some((pc, owned, list)) = held.take() { out.push((pc, Node::Charge(owned, list))); }
                        out.push((pc, node));
                    }
                }
            }
            if let Some((pc, owned, list)) = held { out.push((pc, Node::Charge(owned, list))); }
            block.nodes = out;
        }
    }

    /// 从块 0 和执行循环会进来的地方能走到的块。
    fn reachable(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        let mut queue = vec![0];
        queue.extend(self.func.resume.iter().map(|resume| self.starts[resume.pc]));
        while let Some(index) = queue.pop() {
            if !std::mem::replace(&mut seen[index], true) { queue.extend(Self::successors(&self.blocks[index].end)); }
        }
        seen
    }

    fn end_reads(&self, block: &Block, mut each: impl FnMut(Reg)) {
        match &block.end {
            End::Branch(_, _, left, right, ..) => {
                each(*left);
                if let Operand::Reg(reg) = right { each(*reg); }
            }
            End::Within(left, ..) => each(*left),
            End::Exit(_) => crate::code::mentions(&self.func.ops[block.end_pc as usize], &mut each),
            End::Jump(_) => {}
        }
    }

    /// 各块出口处活着的寄存器。
    fn live_out(&self) -> Vec<Bits> {
        let count = self.func.types.len();
        let mut carried = vec![None; self.blocks.len()];
        for resume in self.func.resume.iter().filter(|resume| resume.pc != 0) {
            let mut bits = Bits::new(count);
            for reg in resume.slots.iter().chain(&resume.window).flat_map(|carried| &carried.regs) { bits.add(*reg); }
            if let Some((_, reg)) = &resume.result { bits.add(*reg); }
            carried[self.starts[resume.pc]] = Some(bits);
        }
        let mut entry = vec![Bits::new(count); self.blocks.len()];
        let mut out = vec![Bits::new(count); self.blocks.len()];
        loop {
            let mut changed = false;
            for (index, block) in self.blocks.iter().enumerate().rev() {
                let mut live = Bits::new(count);
                for next in Self::successors(&block.end) { live.merge(&entry[next]); }
                out[index] = live.clone();
                self.end_reads(block, |reg| live.add(reg));
                for (pc, node) in block.nodes.iter().rev() {
                    let op = &self.func.ops[*pc as usize];
                    let mut used = !node.pure();
                    node.writes(op, |reg| used |= live.has(reg));
                    if !used { continue; }
                    node.writes(op, |reg| live.drop(reg));
                    node.reads(op, |reg| live.add(reg));
                }
                if let Some(bits) = &carried[index] { live.merge(bits); }
                if live != entry[index] { entry[index] = live; changed = true; }
            }
            if !changed { break; }
        }
        out
    }

    /// 删去结果没人读的纯指令，乘加合成一条。
    fn sweep(&mut self) {
        let outs = self.live_out();
        for (index, mut live) in outs.into_iter().enumerate() {
            self.end_reads(&self.blocks[index], |reg| live.add(reg));
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            let mut kept: Vec<(u32, Node)> = Vec::with_capacity(nodes.len());
            while let Some((pc, mut node)) = nodes.pop() {
                let op = &self.func.ops[pc as usize];
                let mut used = !node.pure();
                node.writes(op, |reg| used |= live.has(reg));
                if !used { continue; }
                node.writes(op, |reg| live.drop(reg));
                if let Node::Arith(dst, ArithOp::Add, I32, left, Operand::Reg(right), false) = node {
                    for (product, other) in [(left, right), (right, left)] {
                        if product == other || live.has(product) { continue; }
                        let Some(at) = nodes.iter().rposition(|(pc, node)| {
                            let mut hit = false;
                            node.writes(&self.func.ops[*pc as usize], |reg| hit |= reg == product);
                            hit
                        }) else { continue };
                        let Node::Arith(_, ArithOp::Mul, I32, source, Operand::Imm(scale), false) = nodes[at].1 else { continue };
                        // 乘法挪到加法处：中间不能有人读积，也不能改写乘数。
                        let blocked = source == product || nodes[at + 1..].iter().any(|(pc, node)| {
                            let op = &self.func.ops[*pc as usize];
                            let mut hit = false;
                            node.reads(op, |reg| hit |= reg == product);
                            node.writes(op, |reg| hit |= reg == source);
                            hit
                        });
                        if blocked { continue; }
                        nodes.remove(at);
                        node = Node::MulAdd(dst, source, scale, other);
                        break;
                    }
                }
                node.reads(op, |reg| live.add(reg));
                kept.push((pc, node));
            }
            kept.reverse();
            self.blocks[index].nodes = kept;
        }
    }

    /// 对同一个字的连续上下界判断，不成立时去同一处的，合成一条区间判断。
    fn fuse(&mut self) {
        self.thread();
        for index in 0..self.blocks.len() {
            let End::Branch(cmp, true, reg, Operand::Imm(imm), yes, no) = self.blocks[index].end else { continue };
            let Some(first) = interval(cmp, imm) else { continue };
            let Some(other) = interval(negate(cmp), imm) else { continue };
            for (range, inside, outside) in [(first, yes, no), (other, no, yes)] {
                let Block { nodes, end: End::Branch(cmp, true, next, Operand::Imm(imm), yes, no), resume: false, .. } = &self.blocks[inside] else { continue };
                if !nodes.is_empty() || *next != reg || inside == index { continue; }
                let (cmp, target) = if *no == outside { (*cmp, *yes) } else if *yes == outside { (negate(*cmp), *no) } else { continue };
                let Some(second) = interval(cmp, *imm) else { continue };
                let (low, high) = (range.0.max(second.0), range.1.min(second.1));
                if let (Ok(low), Ok(_)) = (i32::try_from(low), i32::try_from(high)) && high > i64::from(low) {
                    self.blocks[index].end = End::Within(reg, low, (high - i64::from(low)) as u32, target, outside);
                    break;
                }
            }
        }
    }

    fn word(&self, reg: Reg) -> u16 {
        let Register::Word(index, _) = self.func.registers.entries[reg] else { unreachable!("{} 不是字寄存器", self.func.names[reg]) };
        index as u16
    }

    fn encode(mut self) -> Option<Image> {
        let reachable = self.reachable();
        let mut entry = vec![0u16; self.blocks.len()];
        let mut code: Vec<Op> = vec![];
        let mut pcs: Vec<u32> = vec![];
        for index in 0..self.blocks.len() {
            if !reachable[index] { continue; }
            entry[index] = code.len() as u16;
            let next = (index + 1..self.blocks.len()).find(|&next| reachable[next]);
            let mut nodes = std::mem::take(&mut self.blocks[index].nodes);
            // 块尾的计费和转移合成一条。
            let mut tail = None;
            if let Some((pc, Node::Charge(owned, list))) = nodes.last() && list.len() == 1 {
                tail = match &self.blocks[index].end {
                    End::Jump(target) if Some(*target) != next => {
                        Some(if *owned { Op::ChargeOwnedJump(*target as u16) } else { Op::ChargeEntryJump(*target as u16) })
                    }
                    End::Branch(cmp @ (Cmp::Lt | Cmp::Ge), true, left, Operand::Imm(imm), yes, no) if *owned => {
                        let (yes, no) = if *cmp == Cmp::Lt { (*yes, *no) } else { (*no, *yes) };
                        Some(Op::ChargeOwnedLessImm(self.word(*left), *imm, yes as u16, no as u16))
                    }
                    _ => None,
                }.map(|op| (*pc, op));
                if tail.is_some() { nodes.pop(); }
            }
            if let Some((_, Op::ChargeOwnedLessImm(reg, imm, yes, no))) = tail
                && let Some((_, Node::Arith(dst, ArithOp::Add, I32, from, Operand::Imm(step), false))) = nodes.last()
                && dst == from && self.word(*dst) == reg && let Ok(step) = i16::try_from(*step)
            {
                tail = tail.map(|(pc, _)| (pc, Op::StepOwnedLessImm(reg, step, imm, yes, no)));
                nodes.pop();
            }
            for (pc, node) in &nodes {
                code.push(self.op(node)?);
                pcs.push(*pc);
            }
            let block = &self.blocks[index];
            let (pc, op) = match tail {
                Some(tail) => tail,
                None => (block.end_pc, match &block.end {
                    End::Jump(target) if Some(*target) == next => continue,
                    End::Jump(target) => Op::Jump(*target as u16),
                    End::Exit(_) => Op::Exit,
                    End::Within(reg, low, width, yes, no) => Op::BranchWithin(self.word(*reg), *low, *width, *yes as u16, *no as u16),
                    End::Branch(cmp, signed, left, right, yes, no) => self.branch(*cmp, *signed, *left, *right, *yes as u16, *no as u16),
                }),
            };
            code.push(op);
            pcs.push(pc);
        }
        if code.len() >= usize::from(u16::MAX) { return None; }
        for op in &mut code {
            match op {
                Op::Jump(target) | Op::ChargeOwnedJump(target) | Op::ChargeEntryJump(target) => *target = entry[usize::from(*target)],
                Op::BranchEq(.., yes, no) | Op::BranchLess(.., yes, no) | Op::BranchBelow(.., yes, no)
                | Op::BranchEqImm(.., yes, no) | Op::BranchLessImm(.., yes, no) | Op::BranchWithin(.., yes, no)
                | Op::ChargeOwnedLessImm(.., yes, no) | Op::StepOwnedLessImm(.., yes, no) => {
                    (*yes, *no) = (entry[usize::from(*yes)], entry[usize::from(*no)]);
                }
                _ => {}
            }
        }
        for (pc, &start) in self.starts.iter().enumerate() {
            if start != usize::MAX && reachable[start] { self.image.entries[pc] = u32::from(entry[start]); }
        }
        self.image.code = code;
        self.image.pcs = pcs;
        Some(self.image)
    }

    fn op(&mut self, node: &Node) -> Option<Op> {
        Some(match node {
            Node::Word(dst, word) => Op::Word(self.word(*dst), *word),
            Node::Move(dst, src) => Op::Move(self.word(*dst), self.word(*src)),
            Node::Compare(dst, cmp, signed, left, Operand::Reg(right)) => {
                Op::Compare(self.word(*dst), *cmp, *signed, self.word(*left), self.word(*right))
            }
            // 能当立即数的比较要么有符号，要么只比相等，按 i64 比都对。
            Node::Compare(dst, cmp, _, left, Operand::Imm(imm)) => Op::CompareImm(self.word(*dst), *cmp, self.word(*left), *imm),
            Node::Arith(dst, op, number, left, right, fails) => {
                let (dst, left) = (self.word(*dst), self.word(*left));
                let right = match right {
                    Operand::Imm(imm) => return Some(match (op, fails) {
                        (ArithOp::Add, true) => Op::Add32Imm(dst, left, *imm),
                        (ArithOp::Add, false) => Op::Add32ImmOr0(dst, left, *imm),
                        (ArithOp::Mul, true) => Op::Mul32Imm(dst, left, *imm),
                        (ArithOp::Mul, false) => Op::Mul32ImmOr0(dst, left, *imm),
                        (ArithOp::Div, _) => Op::Div32Imm(dst, left, *imm),
                        (ArithOp::Rem, _) => Op::Rem32Imm(dst, left, *imm),
                        _ => unreachable!(),
                    }),
                    Operand::Reg(right) => self.word(*right),
                };
                match (op, *number, fails) {
                    (ArithOp::Add, I32, true) => Op::Add32(dst, left, right),
                    (ArithOp::Add, I32, false) => Op::Add32Or0(dst, left, right),
                    (ArithOp::Sub, I32, true) => Op::Sub32(dst, left, right),
                    (ArithOp::Sub, I32, false) => Op::Sub32Or0(dst, left, right),
                    (ArithOp::Mul, I32, true) => Op::Mul32(dst, left, right),
                    (ArithOp::Mul, I32, false) => Op::Mul32Or0(dst, left, right),
                    (ArithOp::Add, Number::Fix, true) => Op::AddFix(dst, left, right),
                    (ArithOp::Sub, Number::Fix, true) => Op::SubFix(dst, left, right),
                    (ArithOp::Mul, Number::Fix, true) => Op::MulFix(dst, left, right),
                    _ => {
                        let entry = (*op, *number, *fails);
                        let at = self.image.ariths.iter().position(|other| *other == entry).unwrap_or_else(|| {
                            self.image.ariths.push(entry);
                            self.image.ariths.len() - 1
                        });
                        Op::Arith(dst, left, right, at as u16)
                    }
                }
            }
            Node::MulAdd(dst, left, scale, right) => Op::MulAdd32Or0(self.word(*dst), self.word(*left), *scale, self.word(*right)),
            Node::Convert(dst, true, src) => Op::FixFrom32(self.word(*dst), self.word(*src)),
            Node::Convert(dst, false, src) => Op::FixTo32(self.word(*dst), self.word(*src)),
            Node::Extend(dst, src, shift) => Op::Extend(self.word(*dst), self.word(*src), *shift),
            Node::Select(dst, test, yes, no) => Op::Select(self.word(*dst), self.word(*test), self.word(*yes), self.word(*no)),
            Node::Check(kind, test) => Op::Check(*kind, self.word(*test)),
            Node::Charge(owned, list) => match (owned, list.len()) {
                (true, 1) => Op::ChargeOwned,
                (false, 1) => Op::ChargeEntry,
                (owned, count) => {
                    let at = u16::try_from(self.image.charges.len()).ok()?;
                    self.image.charges.extend(list);
                    if *owned { Op::ChargeOwnedMany(at, count as u16) } else { Op::ChargeEntryMany(at, count as u16) }
                }
            },
            Node::LoadResource(dst, plan) => Op::LoadResource(self.word(*dst), *plan),
            Node::StoreResource(plan, src) => Op::StoreResource(*plan, self.word(*src)),
            Node::LoadElement(dst, plan, index) => Op::LoadElement(self.word(*dst), *plan, self.word(*index)),
            Node::Step(_) => Op::Step,
        })
    }

    fn branch(&self, cmp: Cmp, signed: bool, left: Reg, right: Operand, yes: u16, no: u16) -> Op {
        let first = self.word(left);
        match (cmp, right) {
            (Cmp::Eq, Operand::Imm(imm)) => Op::BranchEqImm(first, imm, yes, no),
            (Cmp::Ne, Operand::Imm(imm)) => Op::BranchEqImm(first, imm, no, yes),
            (Cmp::Lt, Operand::Imm(imm)) => Op::BranchLessImm(first, imm, yes, no),
            (Cmp::Ge, Operand::Imm(imm)) => Op::BranchLessImm(first, imm, no, yes),
            // 大于立即数就是不小于它加一；加一越界时恒不成立。
            (Cmp::Gt, Operand::Imm(imm)) => imm.checked_add(1).map_or(Op::Jump(no), |imm| Op::BranchLessImm(first, imm, no, yes)),
            (Cmp::Le, Operand::Imm(imm)) => imm.checked_add(1).map_or(Op::Jump(yes), |imm| Op::BranchLessImm(first, imm, yes, no)),
            (cmp, Operand::Reg(right)) => {
                let second = self.word(right);
                let less = if signed { Op::BranchLess } else { Op::BranchBelow };
                match cmp {
                    Cmp::Eq => Op::BranchEq(first, second, yes, no),
                    Cmp::Ne => Op::BranchEq(first, second, no, yes),
                    Cmp::Lt => less(first, second, yes, no),
                    Cmp::Ge => less(first, second, no, yes),
                    Cmp::Gt => less(second, first, yes, no),
                    Cmp::Le => less(second, first, no, yes),
                }
            }
        }
    }
}

fn find(facts: &[(Reg, Fact)], reg: Reg) -> Option<Fact> {
    facts.iter().find(|(known, _)| *known == reg).map(|(_, fact)| *fact)
}

/// 寄存器被改写：关于它的和引用它的事实都作废。
fn forget(facts: &mut Vec<(Reg, Fact)>, reg: Reg) {
    facts.retain(|(known, fact)| *known != reg && match fact {
        Fact::Const(_) => true,
        Fact::Copy(src) => *src != reg,
        Fact::Compare(_, _, left, right) => *left != reg && *right != Operand::Reg(reg),
    });
}

/// 循环停下的原因。
enum Stop {
    Exit,
    Step,
    /// 在这个字节码位置失败。
    Fault(Fault, u32),
}

impl Driver<'_> {
    /// 执行优化函数，停在下一条交给执行循环的指令上。
    pub(super) fn run_opt(&mut self, frame: &mut Frame, func: &Function) -> Result<(), Failure> {
        let linked = &mut self.hot.images[frame.func];
        let image = match linked {
            Some(image) => image.clone(),
            None => {
                let image = Rc::new(Image::build(func, &self.hot.symbols[frame.func], &self.world));
                #[cfg(feature = "count")]
                if let (Some(image), Ok(names)) = (image.as_ref(), std::env::var("FAUX_VM_DUMP"))
                    && names.split(',').any(|name| func.name.contains(name))
                {
                    eprintln!("== {} 紧凑映像", func.name);
                    for (ip, op) in image.code.iter().enumerate() {
                        eprintln!("{ip:4} {op:?} @{} {}", image.pcs[ip], func.labels[image.pcs[ip] as usize]);
                    }
                }
                linked.insert(image).clone()
            }
        };
        let Some(image) = image.as_ref() else { return self.run_plain(frame, func) };
        let metered = frame.owner.is_some();
        let code = image.code.as_slice();
        let mut ip = image.entries[frame.pc] as usize;
        loop {
            let stop = self.run_words(image, code, &mut ip, metered, frame.regs.active().words.as_mut_slice());
            let pc = image.pcs[ip - 1] as usize;
            let failed = match stop {
                Stop::Exit => {
                    frame.pc = pc;
                    return Ok(());
                }
                Stop::Step => {
                    let Ins::Opt(op) = &func.ops[pc] else { unreachable!() };
                    match self.opt_step(frame, pc, op) {
                        Ok(()) => continue,
                        Err(kind) => (kind, pc),
                    }
                }
                Stop::Fault(kind, pc) => (kind, pc as usize),
            };
            let (kind, pc) = failed;
            return Err(Failure { kind, frame: self.frame - 1, segment: self.segment, site: func.sites[pc].clone() });
        }
    }

    fn run_words(&mut self, image: &Image, code: &[Op], at: &mut usize, metered: bool, words: &mut [u64]) -> Stop {
        let (mut budget, mut fuel) = (self.budget, self.fuel);
        let mut ip = *at;
        macro_rules! get { ($reg:expr) => { words[usize::from($reg)] }; }
        macro_rules! int { ($reg:expr) => { words[usize::from($reg)] as i32 }; }
        macro_rules! set { ($dst:expr, $value:expr) => {{ let value = $value; words[usize::from($dst)] = value; }}; }
        macro_rules! put { ($dst:expr, $value:expr) => {{ let value: i32 = $value; words[usize::from($dst)] = i64::from(value) as u64; }}; }
        macro_rules! stop { ($kind:expr) => { break Stop::Fault($kind, image.pcs[ip - 1]) }; }
        macro_rules! checked { ($value:expr) => { match $value { Some(value) => value, None => stop!(Fault::Overflow) } }; }
        macro_rules! jump { ($test:expr, $yes:expr, $no:expr) => { ip = usize::from(if $test { $yes } else { $no }) }; }
        macro_rules! charge {
            ($fuel:expr) => {{
                if budget == 0 { stop!(Fault::Abandoned); }
                budget -= 1;
                if $fuel {
                    if fuel == 0 { stop!(Fault::FuelExhausted); }
                    fuel -= 1;
                }
            }};
        }
        macro_rules! charges {
            ($at:expr, $count:expr, $fuel:expr) => {{
                let count = u64::from($count);
                if budget >= count && (!$fuel || fuel >= count) {
                    budget -= count;
                    if $fuel { fuel -= count; }
                } else {
                    // 余量撑不到最后一次：先用尽的那一次报故障，同一次里先看预算。
                    let short = $fuel && fuel < budget;
                    let (kind, done) = if short { (Fault::FuelExhausted, fuel) } else { (Fault::Abandoned, budget) };
                    budget -= done + u64::from(short);
                    if $fuel { fuel -= done; }
                    break Stop::Fault(kind, image.charges[usize::from($at) + done as usize]);
                }
            }};
        }
        let stop = loop {
            let op = code[ip];
            ip += 1;
            if cfg!(feature = "count") { self.count += 1; }
            match op {
                Op::Exit => break Stop::Exit,
                Op::Step => break Stop::Step,
                Op::Word(dst, word) => set!(dst, word),
                Op::Move(dst, src) => set!(dst, get!(src)),
                Op::Compare(dst, cmp, signed, left, right) => set!(dst, u64::from(compare(cmp, signed, get!(left), get!(right)))),
                Op::CompareImm(dst, cmp, left, imm) => set!(dst, u64::from(compare(cmp, true, get!(left), i64::from(imm) as u64))),
                Op::Jump(target) => ip = usize::from(target),
                Op::BranchEq(left, right, yes, no) => jump!(get!(left) == get!(right), yes, no),
                Op::BranchLess(left, right, yes, no) => jump!((get!(left) as i64) < get!(right) as i64, yes, no),
                Op::BranchBelow(left, right, yes, no) => jump!(get!(left) < get!(right), yes, no),
                Op::BranchEqImm(left, imm, yes, no) => jump!(get!(left) == i64::from(imm) as u64, yes, no),
                Op::BranchLessImm(left, imm, yes, no) => jump!((get!(left) as i64) < i64::from(imm), yes, no),
                Op::BranchWithin(left, low, width, yes, no) => {
                    jump!((get!(left) as i64).wrapping_sub(i64::from(low)) as u64 <= u64::from(width) - 1, yes, no)
                }
                Op::Add32(dst, left, right) => put!(dst, checked!(int!(left).checked_add(int!(right)))),
                Op::Sub32(dst, left, right) => put!(dst, checked!(int!(left).checked_sub(int!(right)))),
                Op::Mul32(dst, left, right) => put!(dst, checked!(int!(left).checked_mul(int!(right)))),
                Op::Add32Imm(dst, left, imm) => put!(dst, checked!(int!(left).checked_add(imm))),
                Op::Mul32Imm(dst, left, imm) => put!(dst, checked!(int!(left).checked_mul(imm))),
                Op::Add32Or0(dst, left, right) => put!(dst, int!(left).checked_add(int!(right)).unwrap_or(0)),
                Op::Sub32Or0(dst, left, right) => put!(dst, int!(left).checked_sub(int!(right)).unwrap_or(0)),
                Op::Mul32Or0(dst, left, right) => put!(dst, int!(left).checked_mul(int!(right)).unwrap_or(0)),
                Op::Add32ImmOr0(dst, left, imm) => put!(dst, int!(left).checked_add(imm).unwrap_or(0)),
                Op::Mul32ImmOr0(dst, left, imm) => put!(dst, int!(left).checked_mul(imm).unwrap_or(0)),
                Op::MulAdd32Or0(dst, left, scale, right) => {
                    put!(dst, int!(left).checked_mul(scale).unwrap_or(0).checked_add(int!(right)).unwrap_or(0))
                }
                Op::Rem32Imm(dst, left, imm) => put!(dst, int!(left).wrapping_rem(imm)),
                Op::Div32Imm(dst, left, imm) => put!(dst, int!(left).wrapping_div(imm)),
                Op::AddFix(dst, left, right) => set!(dst, checked!((get!(left) as i64).checked_add(get!(right) as i64)) as u64),
                Op::SubFix(dst, left, right) => set!(dst, checked!((get!(left) as i64).checked_sub(get!(right) as i64)) as u64),
                Op::MulFix(dst, left, right) => {
                    let wide = (i128::from(get!(left) as i64) * i128::from(get!(right) as i64)) >> 32;
                    set!(dst, checked!(i64::try_from(wide).ok()) as u64)
                }
                Op::Arith(dst, left, right, entry) => {
                    let (op, number, fails) = image.ariths[usize::from(entry)];
                    match eval::arith(op, number, get!(left), get!(right)) {
                        Ok(value) => set!(dst, value),
                        Err(Fault::Overflow) if !fails => set!(dst, 0),
                        Err(kind) => stop!(kind),
                    }
                }
                Op::FixFrom32(dst, src) => set!(dst, (i64::from(int!(src)) << 32) as u64),
                Op::FixTo32(dst, src) => set!(dst, (get!(src) as i64 / (1 << 32)) as u64),
                Op::Extend(dst, src, shift) => set!(dst, (((get!(src) << shift) as i64) >> shift) as u64),
                Op::Select(dst, test, yes, no) => set!(dst, if get!(test) != 0 { get!(yes) } else { get!(no) }),
                Op::Check(kind, test) => if get!(test) == 0 { stop!(kind) },
                Op::ChargeOwned => charge!(true),
                Op::ChargeEntry => charge!(metered),
                Op::ChargeOwnedMany(at, count) => charges!(at, count, true),
                Op::ChargeEntryMany(at, count) => charges!(at, count, metered),
                Op::ChargeOwnedJump(target) => {
                    charge!(true);
                    ip = usize::from(target);
                }
                Op::ChargeEntryJump(target) => {
                    charge!(metered);
                    ip = usize::from(target);
                }
                Op::ChargeOwnedLessImm(left, imm, yes, no) => {
                    charge!(true);
                    jump!((get!(left) as i64) < i64::from(imm), yes, no)
                }
                Op::StepOwnedLessImm(reg, step, imm, yes, no) => {
                    put!(reg, int!(reg).checked_add(i32::from(step)).unwrap_or(0));
                    charge!(true);
                    jump!((get!(reg) as i64) < i64::from(imm), yes, no)
                }
                Op::LoadResource(dst, plan) => {
                    match self.world.native_read().load_resource_word(&image.words[usize::from(plan)].0) {
                        Ok(word) => set!(dst, word),
                        Err(_) => stop!(Fault::InvalidLocation),
                    }
                }
                Op::StoreResource(plan, src) => {
                    let (plan, witnesses) = &image.words[usize::from(plan)];
                    if let Err(kind) = self.world.store_resource_word(plan, *witnesses, get!(src)) { stop!(kind) }
                }
                Op::LoadElement(dst, plan, index) => {
                    match self.world.native_read().load_resource_element(&image.arrays[usize::from(plan)], get!(index) as i64) {
                        Ok(Some(word)) => set!(dst, word),
                        Ok(None) => stop!(Fault::OutOfBounds),
                        Err(_) => stop!(Fault::InvalidLocation),
                    }
                }
            }
        };
        (self.budget, self.fuel) = (budget, fuel);
        *at = ip;
        stop
    }
}
