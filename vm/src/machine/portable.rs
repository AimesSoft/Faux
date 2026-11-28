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
}

pub(super) struct VerifiedImage {
    code: Box<[Instruction]>,
    words: usize,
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
                    ins.imm = match kind {
                        IntArithmetic::Sub => SUB,
                        IntArithmetic::Mul => MUL,
                        IntArithmetic::Div => DIV,
                        IntArithmetic::Rem => REM,
                    };
                    ARITHMETIC32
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
                    ins.imm =
                        op | (u64::from(bits) << 8) | (u64::from(signed) << 16) | (policy << 17);
                    NUMERIC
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
        let code = func
            .ops
            .iter()
            .enumerate()
            .map(|(pc, op)| encode(pc, op).unwrap_or(host))
            .collect();
        Self { code, words }
    }

    pub fn starts(&self, pc: usize) -> bool {
        let opcode = self.code[pc].opcode;
        match opcode {
            ADJUST => false,
            BRANCH => {
                self.code[self.code[pc].imm as usize].opcode != ADJUST
                    && self.code[self.code[pc].right as usize].opcode != ADJUST
            }
            JUMP | BACK => self.code[self.code[pc].imm as usize].opcode != ADJUST,
            _ => self.code[pc + 1].opcode != ADJUST,
        }
    }

    pub fn enter(&self, window: &mut Banks, pc: usize, meter: &mut Meter) -> Exit {
        assert!(pc < self.code.len());
        assert_eq!(window.words.len(), self.words);
        assert_eq!(window.live.len(), self.words.div_ceil(64));
        let mut ctx = Context {
            code: self.code.as_ptr(),
            live: window.live.as_mut_ptr(),
            budget: meter.budget,
            fuel: meter.fuel,
            steps: 0,
            copied: 0,
            pc: pc as u32,
            metered: u32::from(meter.metered),
        };
        // 镜像构造保证：操作码对应固定处理段，所有后继在镜像内，所有字偏移在窗口内。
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
