//! 仅标量处理段进入本机跳转链。宿主仍管理帧、事务、位置与续体。
#![allow(unsafe_code)]

use super::{Banks, Fault, Function, Ins, Reg, Register, WordLayout};
use faux_exec::{
    abi::Ty,
    ir::{Config, IntArithmetic},
    number::{Number, NumericOp, Overflow},
};

mod opcode {
    include!(concat!(env!("OUT_DIR"), "/portable_ops.rs"));
}
use opcode::*;

#[repr(C)]
#[derive(Clone, Copy)]
struct Instruction {
    opcode: u32,
    dst: u32,
    left: u32,
    right: u32,
    imm: u64,
}

#[repr(C)]
struct Context {
    code: *const Instruction,
    mix_quarters: *const MixQuarter,
    live: *mut u64,
    budget: u64,
    fuel: u64,
    steps: u64,
    copied: u64,
    pc: u32,
    metered: u32,
}

unsafe extern "C" {
    fn faux_vm_portable_enter(ctx: *mut Context, words: *mut u64) -> u32;
    fn faux_vm_portable_array_read(words: *const u64, witnesses: *const u64, count: usize,
        row: usize, epoch: u64, expected_epoch: u64, expected_stamp: u64, out: *mut u64) -> u32;
    fn faux_vm_portable_update_page(state: *mut ColumnState, words: *mut u64, mask: u64,
        stride: usize, left: usize, right: usize) -> u32;
    fn faux_vm_portable_array_loop(state: *mut ArrayLoop, words: *mut u64, count: usize) -> u32;
}

#[repr(C)]
pub(super) struct ArrayLoop {
    pub budget: u64,
    pub fuel: u64,
    pub multiplier: i64,
    pub shift: u32,
    pub divisor: i32,
    pub multiply: i32,
    pub index: i32,
    pub total: i32,
    pub stride: i32,
    pub limit: i32,
    pub rhs: i32,
    pub metered: u32,
}

impl ArrayLoop {
    pub fn update(&mut self, words: &mut [u64]) -> Result<(), (Fault, usize)> {
        // 独占借用覆盖整个调用。每轮 C 在访存前检查下标，不保留地址。
        let status = unsafe { faux_vm_portable_array_loop(self, words.as_mut_ptr(), words.len()) };
        match status {
            0 => Ok(()),
            1 => Err((Fault::OutOfBounds, 0)),
            2 => Err((Fault::Overflow, 3)),
            3 => Err((Fault::Overflow, 4)),
            4 => Err((Fault::Abandoned, 11)),
            5 => Err((Fault::FuelExhausted, 11)),
            6 => Err((Fault::Overflow, 9)),
            7 => Err((Fault::Overflow, 10)),
            _ => unreachable!(),
        }
    }
}

pub(in crate::machine) fn array_read(page: faux_runtime::ArrayPage<'_, &[u64]>,
    index: usize, (epoch, stamp): faux_runtime::Witness,
) -> Result<u64, Fault> {
    assert_eq!(page.width, 1);
    assert_eq!(page.words.len(), page.witnesses.len());
    let mut value = 0;
    let row = index.wrapping_sub(page.first);
    // 布局是一行一字；生成段在加载前验证行号、数组代数和元素见证。
    // 切片借用覆盖整个调用，生成段不保留地址。
    let status = unsafe { faux_vm_portable_array_read(page.words.as_ptr(), page.witnesses.as_ptr(),
        page.witnesses.len(), row, page.epoch, epoch, stamp, &mut value) };
    if status == 0 { Ok(value) } else { Err(Fault::InvalidLocation) }
}

pub(super) struct VerifiedImage {
    code: Box<[Instruction]>,
    mix_quarters: Box<[MixQuarter]>,
    starts: Box<[bool]>,
    words: usize,
}

#[repr(C)]
struct MixQuarter {
    multiplier: i64,
    index: u32,
    limit: u32,
    value: u32,
    sum: u32,
    increment: u32,
    addend: u32,
    quarter: u32,
    test: u32,
    exit: u32,
    multiply: i32,
    divisor: i32,
    shift: u32,
}

impl MixQuarter {
    fn select(func: &Function, pc: usize, word: impl Fn(Reg) -> Option<(u32, WordLayout)>) -> Option<Self> {
        use crate::code::Fixed as Kind;
        use Ins::*;
        let [Less(test, index, limit), Branch(condition, body, exit),
            MulImm(value, input, multiply), Add(added, product, addend), RemImm(remaining, numerator, divisor),
            Fixed(Kind::FromInt, quarter, converted, _), Fixed(Kind::Quarter, portion, base, _),
            Fixed(Kind::Add, sum, previous, delta), Add(bumped, old_index, increment), Back(back), ..] = func.ops[pc..] else {
            return None;
        };
        if condition != test || body != pc + 2 || back != pc || (pc..=pc + 9).contains(&exit)
            || [input, added, product, remaining, numerator, converted].iter().any(|&reg| reg != value)
            || [portion, base, delta].iter().any(|&reg| reg != quarter)
            || sum != previous || index != bumped || index != old_index || divisor <= 0
        {
            return None;
        }
        let writes = [value, sum, quarter, index, test];
        if writes.iter().enumerate().any(|(i, reg)| writes[..i].contains(reg))
            || [increment, addend, limit].iter().any(|reg| writes.contains(reg))
        {
            return None;
        }
        let shift = 32 + (divisor as u32).ilog2();
        Some(Self {
            multiplier: (1u64 << shift).div_ceil(divisor as u64) as i64,
            index: word(index)?.0, limit: word(limit)?.0, value: word(value)?.0,
            sum: word(sum)?.0, increment: word(increment)?.0, addend: word(addend)?.0,
            quarter: word(quarter)?.0, test: word(test)?.0, exit: exit as u32,
            multiply, divisor, shift,
        })
    }
}

#[repr(C)]
pub(super) struct ColumnState {
    pub budget: u64,
    pub fuel: u64,
    pub last: u64,
    pub right: u64,
    pub total: i32,
    pub metered: u32,
}

impl ColumnState {
    pub fn update_page(&mut self, words: &mut [u64], mask: u64, stride: usize,
        left: usize, right: usize) -> Result<(), (Fault, usize)>
    {
        assert!(left < stride && right < stride && Some(words.len()) == stride.checked_mul(64));
        // 位图最多 64 行；上式限定全部格偏移。独占借用覆盖调用，C 不保留地址。
        let status = unsafe { faux_vm_portable_update_page(self, words.as_mut_ptr(), mask, stride, left, right) };
        match status {
            0 => Ok(()),
            1 => Err((Fault::Overflow, 6)),
            2 => Err((Fault::Overflow, 10)),
            4 => Err((Fault::Abandoned, 11)),
            5 => Err((Fault::FuelExhausted, 11)),
            _ => unreachable!(),
        }
    }
}

pub(super) struct Meter {
    pub budget: u64,
    pub fuel: u64,
    pub metered: bool,
}

pub(super) struct Exit {
    pub pc: usize,
    pub fault: Option<Fault>,
    pub steps: u64,
    pub copied: u64,
}

impl VerifiedImage {
    pub fn new(func: &Function, cfg: &Config, ordinary: impl Fn(usize) -> bool) -> Self {
        let words = func.registers.words;
        assert!(u32::try_from(func.ops.len()).is_ok());
        let target = |pc: usize| {
            assert!(pc < func.ops.len());
            pc as u32
        };
        let word = |reg: Reg| match func.registers.entries.get(reg)? {
            Register::Word(offset, layout) if *offset < words => {
                Some((u32::try_from(*offset).ok()?, *layout))
            }
            _ => None,
        };
        let layout = |reg: Reg, expected: &str| matches!(func.types.get(reg), Some(Ty::Value(name)) if name == expected);
        let encode = |pc: usize, op: &Ins| -> Option<Instruction> {
            if !ordinary(pc) {
                return None;
            }
            let mut ins = Instruction {
                opcode: ADJUST,
                dst: 0,
                left: 0,
                right: 0,
                imm: 0,
            };
            let binary = |dst, left, right, operand, result| {
                (layout(dst, result) && layout(left, operand) && layout(right, operand))
                    .then(|| Some((word(dst)?.0, word(left)?.0, word(right)?.0)))?
            };
            ins.opcode = match *op {
                Ins::Int(dst, value) if layout(dst, "i32") => {
                    ins.dst = word(dst)?.0;
                    ins.imm = value as u64;
                    INT
                }
                Ins::Copy(dst, src) if func.types.get(dst) == func.types.get(src) => {
                    (ins.dst, ins.left) = (word(dst)?.0, word(src)?.0);
                    COPY
                }
                Ins::Add(dst, left, right) => {
                    (ins.dst, ins.left, ins.right) = binary(dst, left, right, "i32", "i32")?;
                    ADD
                }
                Ins::Add64(dst, left, right) => {
                    (ins.dst, ins.left, ins.right) = binary(dst, left, right, "i64", "i64")?;
                    ADD64
                }
                Ins::Arithmetic32(dst, kind, left, right) => {
                    (ins.dst, ins.left, ins.right) = binary(dst, left, right, "i32", "i32")?;
                    let op = match kind {
                        IntArithmetic::Sub => SUB,
                        IntArithmetic::Mul => MUL,
                        IntArithmetic::Div => DIV,
                        IntArithmetic::Rem => REM,
                    };
                    INTEGER_ARITHMETIC[2][1][0][op as usize]
                }
                Ins::Numeric(dst, kind, left, right) if !kind.shift() => {
                    let Ty::Value(ty) = func.types.get(left)? else {
                        return None;
                    };
                    let (bits, signed, policy) = match Number::of(cfg.layouts.get(ty)?)? {
                        Number::Integer {
                            bits,
                            signed,
                            overflow,
                        } if matches!(bits, 8 | 16 | 32 | 64) => (
                            bits,
                            signed,
                            match overflow {
                                Overflow::Check => 0,
                                Overflow::Saturate => 1,
                                Overflow::Wrap => 2,
                            },
                        ),
                        Number::Fix => (64, true, 3),
                        _ => return None,
                    };
                    let op = match kind {
                        NumericOp::Add => ADD_ID,
                        NumericOp::Sub => SUB,
                        NumericOp::Mul => MUL,
                        NumericOp::Div => DIV,
                        NumericOp::Rem => REM,
                        NumericOp::Eq => EQ,
                        NumericOp::Ne => NE,
                        NumericOp::Lt => LT,
                        NumericOp::Le => LE,
                        NumericOp::Gt => GT,
                        NumericOp::Ge => GE,
                        NumericOp::Shl | NumericOp::Shr => unreachable!(),
                    };
                    (ins.dst, ins.left, ins.right) = binary(
                        dst,
                        left,
                        right,
                        ty,
                        if kind.comparison() { "bool" } else { ty },
                    )?;
                    if kind.comparison() {
                        COMPARISON[(bits.trailing_zeros() - 3) as usize]
                            [usize::from(signed)][(op - EQ) as usize][0]
                    } else if policy == 3 {
                        FIX_ARITHMETIC[op as usize]
                    } else {
                        INTEGER_ARITHMETIC[(bits.trailing_zeros() - 3) as usize]
                            [usize::from(signed)][policy as usize][op as usize]
                    }
                }
                Ins::Convert(dst, src) => {
                    (ins.dst, ins.left) = (word(dst)?.0, word(src)?.0);
                    let number = |reg| {
                        let Ty::Value(ty) = func.types.get(reg)? else { return None };
                        Number::of(cfg.layouts.get(ty)?)
                    };
                    let i32_check = Number::Integer { bits: 32, signed: true, overflow: Overflow::Check };
                    match (number(src)?, number(dst)?) {
                        (Number::Fix, target) if target == i32_check => CONVERT_FIX_I32,
                        (source, Number::Fix) if source == i32_check => CONVERT_I32_FIX,
                        _ => return None,
                    }
                }
                Ins::Less(dst, left, right) => {
                    (ins.dst, ins.left, ins.right) = binary(dst, left, right, "i32", "bool")?;
                    LESS
                }
                Ins::Equal(dst, left, right, negate)
                    if layout(dst, "bool")
                        && ["i32", "i64", "bool"]
                            .iter()
                            .any(|ty| layout(left, ty) && layout(right, ty)) =>
                {
                    (ins.dst, ins.left, ins.right) = (word(dst)?.0, word(left)?.0, word(right)?.0);
                    ins.imm = u64::from(negate);
                    EQUAL
                }
                Ins::Mark => MARK,
                Ins::Charge => CHARGE,
                Ins::Jump(next) => {
                    ins.imm = target(next).into();
                    JUMP
                }
                Ins::Back(next) => {
                    ins.imm = target(next).into();
                    BACK
                }
                Ins::Branch(test, yes, no) if matches!(word(test)?.1, WordLayout::Bool) => {
                    ins.left = word(test)?.0;
                    ins.imm = target(yes).into();
                    ins.right = target(no);
                    BRANCH
                }
                _ => return None,
            };
            if !matches!(ins.opcode, JUMP | BACK | BRANCH) {
                target(pc + 1);
            }
            Some(ins)
        };
        let host = Instruction {
            opcode: ADJUST,
            dst: 0,
            left: 0,
            right: 0,
            imm: 0,
        };
        let mut code: Box<[Instruction]> = func
            .ops
            .iter()
            .enumerate()
            .map(|(pc, op)| encode(pc, op).unwrap_or(host))
            .collect();
        let mut starts: Box<[bool]> = code.iter().enumerate().map(|(pc, ins)| match ins.opcode {
            ADJUST => false,
            BRANCH => code[ins.imm as usize].opcode != ADJUST && code[ins.right as usize].opcode != ADJUST,
            JUMP | BACK => code[ins.imm as usize].opcode != ADJUST,
            _ => code[pc + 1].opcode != ADJUST,
        }).collect();
        for pc in 0..code.len().saturating_sub(1) {
            let branch = &code[pc + 1];
            if branch.opcode == BRANCH && code[pc].dst == branch.left {
                code[pc].opcode = match code[pc].opcode {
                    LESS => LESSBRANCH,
                    EQUAL => EQUALBRANCH,
                    opcode => COMPARISON.iter().flatten().flatten()
                        .find_map(|&[plain, fused]| (opcode == plain).then_some(fused))
                        .unwrap_or(opcode),
                };
            } else if branch.opcode == BACK {
                code[pc].opcode = match code[pc].opcode {
                    ADD => ADDBACK,
                    ADD64 => ADD64BACK,
                    ADD_I32_CHECK => ADD_I32_CHECKBACK,
                    ADD_I64_CHECK => ADD_I64_CHECKBACK,
                    ADD_FIX => ADD_FIXBACK,
                    opcode => opcode,
                };
            }
        }
        let mut mix_quarters = Vec::new();
        for pc in 0..code.len() {
            if let Some(plan) = MixQuarter::select(func, pc, word) {
                code[pc] = Instruction { opcode: MIXQUARTERLOOP, imm: mix_quarters.len() as u64, ..host };
                starts[pc] = true;
                mix_quarters.push(plan);
            }
        }
        Self { code, mix_quarters: mix_quarters.into_boxed_slice(), starts, words }
    }

    pub fn starts(&self, pc: usize) -> bool {
        self.starts[pc]
    }

    pub fn enter(&self, window: &mut Banks, pc: usize, meter: &mut Meter) -> Exit {
        assert!(pc < self.code.len());
        assert_eq!(window.words.len(), self.words);
        assert_eq!(window.live.len(), self.words.div_ceil(64));
        let mut ctx = Context {
            code: self.code.as_ptr(),
            mix_quarters: self.mix_quarters.as_ptr(),
            live: window.live.as_mut_ptr(),
            budget: meter.budget,
            fuel: meter.fuel,
            steps: 0,
            copied: 0,
            pc: pc as u32,
            metered: u32::from(meter.metered),
        };
        // 镜像构造保证：操作码对应固定处理段，所有后继在镜像内，所有字偏移在窗口内。
        // 定点闭环另保证描述符编号有效，故障位置是闭环范围内的原操作。
        // 字向量实际已初始化；逻辑初始化由执行形检查保证，活性位只在成功写入后置位。
        // 此调用独占两个窗口数组，不调用宿主、不扩容、不保留指针。
        let status = unsafe { faux_vm_portable_enter(&mut ctx, window.words.as_mut_ptr()) };
        (meter.budget, meter.fuel) = (ctx.budget, ctx.fuel);
        Exit {
            pc: ctx.pc as usize,
            steps: ctx.steps,
            copied: ctx.copied,
            fault: match status {
                3 => None,
                1 => Some(Fault::Overflow),
                2 => Some(Fault::DivideZero),
                4 => Some(Fault::Abandoned),
                5 => Some(Fault::FuelExhausted),
                _ => unreachable!(),
            },
        }
    }
}
