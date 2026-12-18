//! 无副作用直线区域的按布局格窗口。局部取址只消去静态固定字段，常量只从
//! 全制品证明不变的资源取得。预算不足或算术不成功时，不提交结果或账本，
//! 由原指令在正确的位点和计费次序执行。条目不存调用结果。
use super::Registers;
use super::*;
use faux_exec::number::{Number, NumericOp, Overflow};

#[derive(Clone, Copy)]
enum Cells {
    One(usize),
    Pair(usize, usize),
}
impl Cells {
    fn one(self) -> Option<usize> {
        if let Self::One(src) = self {
            Some(src)
        } else {
            None
        }
    }
}
#[derive(Clone, Copy)]
enum Op {
    Const(i64),
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
    Abs(usize),
    Floor(usize),
    ToFix(usize),
    FromFix(usize),
    Copy(usize),
}
struct Step {
    op: Op,
    min: i64,
    max: i64,
}
enum Kind {
    Cell,
    Signed,
    Narrow(Rc<[String; 2]>),
    Wide(Rc<[String; 2]>),
}
pub(super) struct Leaf {
    args: Vec<(Cells, Kind)>,
    first: usize,
    steps: Vec<Step>,
    result: (Cells, Kind),
    pub charges: u64,
}
impl Leaf {
    pub fn select(func: &Function, engine: &hot::Engine, index: usize) -> Option<Self> {
        if func.lower.is_some() || func.params == 0 {
            return None;
        }
        let kind = |reg: usize| -> Option<Kind> {
            if let Some(keys) = &engine.pairs[index][reg] {
                return Some(Kind::Narrow(keys.clone()));
            }
            if let Some(keys) = &engine.wide_pairs[index][reg] {
                return Some(Kind::Wide(keys.clone()));
            }
            let Ty::Value(id) = &func.types[reg] else {
                return None;
            };
            bounds(engine.numbers[index][reg]?)?;
            Some(if id == "i32" {
                Kind::Cell
            } else {
                Kind::Signed
            })
        };
        let mut args = vec![];
        let mut next = 0;
        let mut regs = vec![None; func.types.len()];
        for reg in 0..func.params {
            let ty = kind(reg)?;
            let cells = match ty {
                Kind::Wide(_) | Kind::Narrow(_) => {
                    next += 2;
                    Cells::Pair(next - 2, next - 1)
                }
                _ => {
                    next += 1;
                    Cells::One(next - 1)
                }
            };
            args.push((cells, ty));
            regs[reg] = Some(cells);
        }
        let first = next;
        let mut steps = vec![];
        let mut charges = 0;
        let mut pc = 0;
        while pc < func.ops.len() {
            use Ins::*;
            let address = |reg: usize| regs[reg]?.one();
            let number = |reg: usize| engine.numbers[index][reg];
            let (dst, op) = match &func.ops[pc] {
                Return(src) if pc + 1 == func.ops.len() && !steps.is_empty() && next <= 128 => {
                    return Some(Self {
                        args,
                        first,
                        steps,
                        charges,
                        result: (regs[*src]?, kind(*src)?),
                    });
                }
                Local(dst, src) | ReadOnlyLocal(dst, src) if engine.frame_locals[index][*dst] => {
                    regs[*dst] = Some(regs[*src]?);
                    pc += 1;
                    continue;
                }
                Copy(dst, src) | Read(dst, src) => {
                    regs[*dst] = Some(regs[*src]?);
                    pc += 1;
                    continue;
                }
                Field(dst, parent, key) => {
                    let Cells::Pair(left, right) = regs[*parent]? else {
                        return None;
                    };
                    let (Ty::Inout(layout) | Ty::ReadOnly(layout)) = &func.types[*parent] else {
                        return None;
                    };
                    let keys = func
                        .types
                        .iter()
                        .position(|ty| matches!(ty,Ty::Value(id) if id==layout))?;
                    let keys = engine.pairs[index][keys]
                        .as_ref()
                        .or(engine.wide_pairs[index][keys].as_ref())?;
                    regs[*dst] = Some(Cells::One(if *key == keys[0] {
                        left
                    } else if *key == keys[1] {
                        right
                    } else {
                        return None;
                    }));
                    pc += 1;
                    continue;
                }
                Record(dst, fields) if fields.len() == 2 => {
                    let left = address(fields[0].1)?;
                    let right = address(fields[1].1)?;
                    // 成对值按布局的成员顺序放，构造的实参按字段名排。
                    let keys = engine.pairs[index][*dst]
                        .as_ref()
                        .or(engine.wide_pairs[index][*dst].as_ref())?;
                    regs[*dst] = Some(if fields[0].0 == keys[0] {
                        Cells::Pair(left, right)
                    } else {
                        Cells::Pair(right, left)
                    });
                    pc += 1;
                    continue;
                }
                Resource(..) => {
                    let (dst, value) = engine.constant_reads[index][pc].as_ref()?;
                    pc += 1;
                    (*dst, Op::Const(word(value)?))
                }
                Mark => {
                    pc += 1;
                    continue;
                }
                Int(dst, value) => (*dst, Op::Const(i64::from(*value))),
                Add(dst, left, right) => (*dst, Op::Add(address(*left)?, address(*right)?)),
                Numeric(dst, operation, left, right) => {
                    let (left, right) = (address(*left)?, address(*right)?);
                    (
                        *dst,
                        match operation {
                            NumericOp::Add => Op::Add(left, right),
                            NumericOp::Sub => Op::Sub(left, right),
                            NumericOp::Mul if number(*dst)? != Number::Fix => Op::Mul(left, right),
                            _ => return None,
                        },
                    )
                }
                Convert(dst, src) => {
                    let (from, to) = (number(*src)?, number(*dst)?);
                    bounds(from)?;
                    let arg = address(*src)?;
                    (
                        *dst,
                        match (from, to) {
                            (Number::Fix, Number::Integer { .. }) => Op::FromFix(arg),
                            (Number::Integer { .. }, Number::Fix) => Op::ToFix(arg),
                            _ => Op::Copy(arg),
                        },
                    )
                }
                Builtin(dst, builtin, inputs, charged) if inputs.len() == 1 => {
                    let arg = address(inputs[0])?;
                    charges += u64::from(*charged);
                    (
                        *dst,
                        match builtin {
                            faux_exec::ir::Builtin::Abs => Op::Abs(arg),
                            faux_exec::ir::Builtin::Floor => Op::Floor(arg),
                            _ => return None,
                        },
                    )
                }
                _ => return None,
            };
            let (min, max) = bounds(number(dst)?)?;
            regs[dst] = Some(Cells::One(next));
            next += 1;
            steps.push(Step { op, min, max });
            pc += 1;
        }
        None
    }
    pub fn run(&self, words: &mut [i64; 128], regs: &Registers, args: &[(Reg, Reg)]) -> Option<Slot> {
        for &(arg, src) in args {
            match (&self.args[arg], &*regs.get(src)) {
                ((Cells::Pair(left, right), Kind::Narrow(_)), Slot::Pair(bits, _)) => {
                    words[*left] = *bits as i32 as i64;
                    words[*right] = (*bits >> 32) as i32 as i64;
                }
                ((Cells::Pair(left, right), Kind::Wide(_)), Slot::WidePair(pair, _)) => {
                    words[*left] = pair[0];
                    words[*right] = pair[1];
                }
                ((Cells::One(index), _), value) => words[*index] = word(value)?,
                _ => return None,
            }
        }
        for (index, step) in self.steps.iter().enumerate() {
            use Op::*;
            let value = match step.op {
                Const(value) => value,
                Add(left, right) => words[left].checked_add(words[right])?,
                Sub(left, right) => words[left].checked_sub(words[right])?,
                Mul(left, right) => words[left].checked_mul(words[right])?,
                Abs(src) => words[src].checked_abs()?,
                Floor(src) => words[src] & !0xffff_ffff,
                ToFix(src) => words[src].checked_mul(1i64 << 32)?,
                FromFix(src) => words[src] / (1i64 << 32),
                Copy(src) => words[src],
            };
            if value < step.min || value > step.max {
                return None;
            }
            words[self.first + index] = value;
        }
        Some(match &self.result {
            (Cells::One(src), Kind::Cell) => Slot::Cell(words[*src] as u64),
            (Cells::One(src), Kind::Signed) => Slot::Object(Value::from(words[*src])),
            (Cells::Pair(left, right), Kind::Narrow(keys)) => Slot::Pair(
                u64::from(words[*left] as u32) | ((words[*right] as u64) << 32),
                keys.clone(),
            ),
            (Cells::Pair(left, right), Kind::Wide(keys)) => {
                Slot::WidePair([words[*left], words[*right]], keys.clone())
            }
            _ => return None,
        })
    }
}
fn word(slot: &Slot) -> Option<i64> {
    match slot {
        Slot::Cell(bits) => Some(*bits as i32 as i64),
        Slot::Object(value) => value.as_i64(),
        _ => None,
    }
}
fn bounds(number: Number) -> Option<(i64, i64)> {
    match number {
        Number::Fix
        | Number::Integer {
            signed: true,
            bits: 64,
            overflow: Overflow::Check,
        } => Some((i64::MIN, i64::MAX)),
        Number::Integer {
            signed,
            bits,
            overflow: Overflow::Check,
        } if bits <= 32 => Some(if signed {
            (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
        } else {
            (0, (1i64 << bits) - 1)
        }),
        _ => None,
    }
}
