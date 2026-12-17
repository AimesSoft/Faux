//! 优化代码的执行：字层面指令、跳转和分支在一个紧凑循环里连续执行，遇到执行形指令
//! （原样操作、调用、返回、挂起）才交回执行循环。
//!
//! 数值语义逐条对照 `faux_exec::number`：整数在 i128 上算出精确值再按溢出策略收回，`fix` 是
//! Q32.32，浮点先换成 f64 计算再按目标精度取位模式。

use super::*;
use crate::opt::{Leaf, OptOp, Reinterpret, Shape, Step, Unary};
use faux_exec::number::{Number, Overflow};
use faux_mid::ir::{ArithOp, ChargeClass, Cmp, FloatOp};

const SCALE: i128 = 1 << 32;

fn holds(cmp: Cmp, order: std::cmp::Ordering) -> bool {
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => order.is_le(),
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => order.is_ge(),
    }
}

/// 字按数类型读成 i128。
fn wide(number: Number, word: u64) -> i128 {
    match number {
        Number::Integer { signed: false, .. } => i128::from(word),
        _ => i128::from(word as i64),
    }
}

fn bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    }
}

/// 同 `faux_exec::number::fit`，结果是字。
fn fit(exact: Option<i128>, wrapped: i128, bits: u8, signed: bool, overflow: Overflow) -> Outcome<u64> {
    let (min, max) = bounds(bits, signed);
    let result = match (exact, overflow) {
        (Some(exact), _) if (min..=max).contains(&exact) => exact,
        (_, Overflow::Check) => return Err(Fault::Overflow),
        (exact, Overflow::Saturate) => exact.map_or(max, |value| value.clamp(min, max)),
        (_, Overflow::Wrap) => {
            let low = wrapped & ((1i128 << bits) - 1);
            if signed && low > max { low - (1i128 << bits) } else { low }
        }
    };
    Ok(if signed { result as i64 as u64 } else { result as u64 })
}

/// 同 `Number::binary` 的算术部分；除数为零报 `DivideZero`。
fn arith(op: ArithOp, number: Number, left: u64, right: u64) -> Outcome<u64> {
    match number {
        Number::Integer { bits: 32, signed: true, overflow: Overflow::Check } if !matches!(op, ArithOp::Shl | ArithOp::Shr) => {
            let (left, right) = (left as i64 as i32, right as i64 as i32);
            let result = match op {
                ArithOp::Add => left.checked_add(right),
                ArithOp::Sub => left.checked_sub(right),
                ArithOp::Mul => left.checked_mul(right),
                ArithOp::Div | ArithOp::Rem if right == 0 => return Err(Fault::DivideZero),
                ArithOp::Div => left.checked_div(right),
                ArithOp::Rem => left.checked_rem(right),
                _ => unreachable!(),
            };
            result.map(|value| value as i64 as u64).ok_or(Fault::Overflow)
        }
        Number::Integer { bits, signed, overflow } => {
            let (left, right) = (wide(number, left), wide(number, right));
            if matches!(op, ArithOp::Div | ArithOp::Rem) && right == 0 {
                return Err(Fault::DivideZero);
            }
            let (exact, wrapped) = match op {
                ArithOp::Add => (left.checked_add(right), left.wrapping_add(right)),
                ArithOp::Sub => (left.checked_sub(right), left.wrapping_sub(right)),
                ArithOp::Mul => (left.checked_mul(right), left.wrapping_mul(right)),
                ArithOp::Div => (left.checked_div(right), left.wrapping_div(right)),
                ArithOp::Rem => (left.checked_rem(right), left.wrapping_rem(right)),
                ArithOp::Shl | ArithOp::Shr => unreachable!("移位不降级"),
            };
            fit(exact, wrapped, bits, signed, overflow)
        }
        Number::Fix => {
            let (left, right) = (i128::from(left as i64), i128::from(right as i64));
            if matches!(op, ArithOp::Div | ArithOp::Rem) && right == 0 {
                return Err(Fault::DivideZero);
            }
            let exact = match op {
                ArithOp::Add => left + right,
                ArithOp::Sub => left - right,
                ArithOp::Mul => (left * right) >> 32,
                ArithOp::Div => (left << 32) / right,
                ArithOp::Rem => left % right,
                ArithOp::Shl | ArithOp::Shr => unreachable!(),
            };
            i64::try_from(exact).map(|value| value as u64).map_err(|_| Fault::Overflow)
        }
        Number::F32 | Number::F64 => unreachable!("浮点走 Float"),
    }
}

/// 同 `Number::binary` 的移位：右操作数按自己的符号读。
fn shift(op: ArithOp, number: Number, right_signed: bool, left: u64, right: u64) -> Outcome<u64> {
    let Number::Integer { bits, signed, overflow } = number else { unreachable!("移位只用于整数") };
    let left = wide(number, left);
    let right = if right_signed { i128::from(right as i64) } else { i128::from(right) };
    let (exact, wrapped) = match op {
        ArithOp::Shl => (
            u32::try_from(right).ok().and_then(|count| left.checked_shl(count).filter(|value| value >> count == left)),
            left.wrapping_shl(right as u32),
        ),
        ArithOp::Shr => {
            let value = left >> right.clamp(0, 127);
            (Some(value), value)
        }
        _ => unreachable!(),
    };
    fit(exact, wrapped, bits, signed, overflow)
}

fn real(single: bool, word: u64) -> f64 {
    if single { f32::from_bits(word as u32) as f64 } else { f64::from_bits(word) }
}

fn float(single: bool, value: f64) -> u64 {
    if single { u64::from((value as f32).to_bits()) } else { value.to_bits() }
}

fn number_real(number: Number, word: u64) -> f64 {
    match number {
        Number::F32 => real(true, word),
        Number::F64 => real(false, word),
        _ => unreachable!(),
    }
}

/// 同 `Number::convert`。
fn convert(from: Number, to: Number, word: u64) -> Outcome<u64> {
    let whole = || match from {
        Number::Integer { .. } => wide(from, word),
        Number::Fix => i128::from(word as i64) / SCALE,
        _ => number_real(from, word).trunc() as i128,
    };
    match to {
        Number::Integer { bits, signed, overflow } => {
            let whole = whole();
            fit(Some(whole), whole, bits, signed, overflow)
        }
        Number::Fix => Ok(match from {
            Number::Integer { .. } => i64::try_from(whole() * SCALE).map_err(|_| Fault::Overflow)? as u64,
            Number::Fix => word,
            _ => (number_real(from, word) * SCALE as f64).round() as i64 as u64,
        }),
        Number::F32 | Number::F64 => {
            let single = to == Number::F32;
            Ok(match from {
                Number::Integer { .. } if single => u64::from((whole() as f32).to_bits()),
                Number::Integer { .. } => float(false, whole() as f64),
                Number::Fix => float(single, (word as i64) as f64 / SCALE as f64),
                _ => float(single, number_real(from, word)),
            })
        }
    }
}

fn order(number: Number, left: u64, right: u64) -> std::cmp::Ordering {
    match number {
        Number::F32 | Number::F64 => number_real(number, left).total_cmp(&number_real(number, right)),
        _ => wide(number, left).cmp(&wide(number, right)),
    }
}

fn word_json(leaf: &Leaf, word: u64, world: &World) -> Value {
    match leaf {
        Leaf::Number(Number::Integer { signed: false, .. } | Number::F32 | Number::F64) | Leaf::Entity | Leaf::Snapshot => {
            Value::from(word)
        }
        Leaf::Number(_) => Value::from(word as i64),
        Leaf::Bool => Value::from(word != 0),
        Leaf::Registry => Value::from(world.runtime_ids().entries.identity(word as u32).expect("条目编号不属于本会话")),
        Leaf::Tag(arms) => Value::from(arms[word as usize].clone()),
        Leaf::Text => unreachable!("文本不在字寄存器里"),
    }
}

fn json_word(leaf: &Leaf, value: &Value, world: &World) -> u64 {
    match leaf {
        Leaf::Number(Number::Integer { signed: false, .. } | Number::F32 | Number::F64) | Leaf::Entity | Leaf::Snapshot => {
            value.as_u64().unwrap()
        }
        Leaf::Number(_) => value.as_i64().unwrap() as u64,
        Leaf::Bool => u64::from(value.as_bool().unwrap()),
        Leaf::Registry => u64::from(world.runtime_ids().entries.resolve(value.as_str().unwrap()).expect("条目不属于本会话")),
        Leaf::Tag(arms) => arms.iter().position(|arm| Some(arm.as_str()) == value.as_str()).unwrap() as u64,
        Leaf::Text => unreachable!(),
    }
}

/// 叶拼成执行形的值。
fn pack(shape: &Shape, regs: &Registers, srcs: &mut std::slice::Iter<'_, Reg>, world: &World) -> Value {
    match shape {
        Shape::Leaf(Leaf::Text) => {
            let reg = *srcs.next().unwrap();
            regs.borrowed(reg).cloned().expect("文本寄存器为空")
        }
        Shape::Leaf(leaf) => word_json(leaf, regs.word(*srcs.next().unwrap()), world),
        Shape::Record(fields) => Value::Object(
            fields.iter().map(|(field, shape)| (field.clone(), pack(shape, regs, srcs, world))).collect(),
        ),
        Shape::Sum(arms, width) => {
            let tag = regs.word(*srcs.next().unwrap()) as usize;
            let payload: Vec<Reg> = srcs.by_ref().take(*width).copied().collect();
            let (arm, shape) = &arms[tag];
            let value = pack(shape, regs, &mut payload.iter(), world);
            json!({ arm: value })
        }
    }
}

/// 执行形的值拆成叶。
fn unpack(shape: &Shape, value: &Value, regs: &mut Registers, dsts: &mut std::slice::Iter<'_, Reg>, world: &World) {
    match shape {
        Shape::Leaf(Leaf::Text) => {
            let reg = *dsts.next().unwrap();
            regs.set(reg, Slot::object(value.clone()));
        }
        Shape::Leaf(leaf) => {
            let reg = *dsts.next().unwrap();
            regs.set_word(reg, json_word(leaf, value, world));
        }
        Shape::Record(fields) => {
            for (field, shape) in fields {
                unpack(shape, &value[field], regs, dsts, world);
            }
        }
        Shape::Sum(arms, width) => {
            let (arm, payload) = value.as_object().unwrap().iter().next().unwrap();
            let index = arms.iter().position(|(name, _)| name == arm).unwrap();
            regs.set_word(*dsts.next().unwrap(), index as u64);
            let mut slots: Vec<Reg> = dsts.by_ref().take(*width).copied().collect();
            let rest = slots.split_off(arms[index].1.width());
            unpack(&arms[index].1, payload, regs, &mut slots.iter(), world);
            for reg in rest {
                regs.set_word(reg, 0);
            }
        }
    }
}

impl Driver<'_> {
    /// 执行优化代码里连续的字层面指令、跳转和分支，停在下一条交给执行循环的指令上。
    pub(super) fn run_opt(&mut self, frame: &mut Frame, func: &Function) -> Result<(), Failure> {
        loop {
            let pc = frame.pc;
            match &func.ops[pc] {
                Ins::Opt(op) => {
                    self.count += 1;
                    frame.pc = pc + 1;
                    if let Err(kind) = self.opt_step(frame, pc, op) {
                        return Err(Failure {
                            kind,
                            frame: self.frame - 1,
                            segment: self.segment,
                            site: func.sites[pc].clone(),
                        });
                    }
                }
                Ins::Jump(target) => {
                    self.count += 1;
                    frame.pc = *target;
                }
                Ins::Branch(test, yes, no) => {
                    self.count += 1;
                    frame.pc = if frame.regs.word(*test) != 0 { *yes } else { *no };
                }
                _ => return Ok(()),
            }
        }
    }

    fn opt_step(&mut self, frame: &mut Frame, pc: usize, op: &OptOp) -> Outcome<()> {
        use OptOp as O;
        let regs = &mut frame.regs;
        let cfg = &self.code.cfg;
        let symbol = self.hot.symbols[frame.func][pc];
        let place = |regs: &Registers, reg: Reg| -> Place { regs.side(reg).materialized().into_owned() };
        match op {
            O::Word(dst, word) => regs.set_word(*dst, *word),
            O::Entry(dst, _) => regs.set_word(*dst, u64::from(symbol)),
            O::Value(dst, value) => regs.set(*dst, Slot::Shared(value.clone())),
            O::Move(dst, src) => {
                let word = regs.word(*src);
                regs.set_word(*dst, word);
            }
            O::Clone(dst, src) => {
                let value = regs.get(*src).into_owned();
                regs.set(*dst, value);
            }
            O::Compare(dst, cmp, signed, left, right) => {
                let (left, right) = (regs.word(*left), regs.word(*right));
                let order = if *signed { (left as i64).cmp(&(right as i64)) } else { left.cmp(&right) };
                regs.set_word(*dst, u64::from(holds(*cmp, order)));
            }
            O::Arith(dst, op, number, left, right) | O::Checked(dst, op, number, left, right) => {
                let result = arith(*op, *number, regs.word(*left), regs.word(*right))?;
                regs.set_word(*dst, result);
            }
            O::Overflowing(dst, ok, op, number, left, right) => {
                match arith(*op, *number, regs.word(*left), regs.word(*right)) {
                    Ok(value) => {
                        regs.set_word(*dst, value);
                        regs.set_word(*ok, 1);
                    }
                    Err(Fault::Overflow) => {
                        regs.set_word(*dst, 0);
                        regs.set_word(*ok, 0);
                    }
                    Err(fault) => return Err(fault),
                }
            }
            O::Shift(dst, ok, op, number, right_signed, left, right) => {
                let (left, right) = (regs.word(*left), regs.word(*right));
                match (shift(*op, *number, *right_signed, left, right), ok) {
                    (Ok(value), Some(ok)) => {
                        regs.set_word(*dst, value);
                        regs.set_word(*ok, 1);
                    }
                    (Err(Fault::Overflow), Some(ok)) => {
                        regs.set_word(*dst, 0);
                        regs.set_word(*ok, 0);
                    }
                    (result, _) => regs.set_word(*dst, result?),
                }
            }
            O::Float(dst, op, single, left, right) => {
                let (left, right) = (real(*single, regs.word(*left)), real(*single, regs.word(*right)));
                let value = match op {
                    FloatOp::Add => left + right,
                    FloatOp::Sub => left - right,
                    FloatOp::Mul => left * right,
                    FloatOp::Div => left / right,
                    FloatOp::Rem => left % right,
                };
                regs.set_word(*dst, float(*single, value));
            }
            O::FloatCompare(dst, cmp, single, left, right) => {
                let (left, right) = (real(*single, regs.word(*left)), real(*single, regs.word(*right)));
                let result = match cmp {
                    Cmp::Eq => left == right,
                    Cmp::Ne => left != right,
                    Cmp::Lt => left < right,
                    Cmp::Le => left <= right,
                    Cmp::Gt => left > right,
                    Cmp::Ge => left >= right,
                };
                regs.set_word(*dst, u64::from(result));
            }
            O::TotalCompare(dst, cmp, single, left, right) => {
                let (left, right) = (real(*single, regs.word(*left)), real(*single, regs.word(*right)));
                regs.set_word(*dst, u64::from(holds(*cmp, left.total_cmp(&right))));
            }
            O::Convert(dst, from, to, src) => {
                let result = convert(*from, *to, regs.word(*src))?;
                regs.set_word(*dst, result);
            }
            O::Unary(dst, unary, number, src) => {
                let word = regs.word(*src);
                let result = match (unary, number) {
                    (Unary::Abs, Number::Integer { bits, signed, overflow }) => {
                        let abs = wide(*number, word).abs();
                        fit(Some(abs), abs, *bits, *signed, *overflow)?
                    }
                    (Unary::Abs, Number::Fix) => (word as i64).checked_abs().ok_or(Fault::Overflow)? as u64,
                    (Unary::Abs, _) => {
                        let single = *number == Number::F32;
                        float(single, real(single, word).abs())
                    }
                    (Unary::Floor, _) => ((word as i64) & !0xffff_ffff) as u64,
                    (Unary::SinTurns, _) => numeric::trig_turns(faux_exec::ir::Builtin::SinTurns, word as i64) as u64,
                    (Unary::CosTurns, _) => numeric::trig_turns(faux_exec::ir::Builtin::CosTurns, word as i64) as u64,
                    (Unary::FitI32, _) => u64::from(i32::try_from(wide(*number, word)).is_ok()),
                };
                regs.set_word(*dst, result);
            }
            O::Bound(dst, max, number, left, right) => {
                let (first, second) = (regs.word(*left), regs.word(*right));
                let greater = order(*number, first, second).is_gt();
                let result = match (max, greater) {
                    (false, true) => second,
                    (false, false) => first,
                    (true, true) => first,
                    (true, false) => second,
                };
                regs.set_word(*dst, result);
            }
            O::Clamp(dst, number, value, low, high) => {
                let (first, second, high) = (regs.word(*value), regs.word(*low), regs.word(*high));
                let lower = if order(*number, first, second).is_gt() { first } else { second };
                let result = if order(*number, lower, high).is_gt() { high } else { lower };
                regs.set_word(*dst, result);
            }
            O::InBounds(dst, index, len, inclusive, signed) => {
                let index = if *signed { i128::from(regs.word(*index) as i64) } else { i128::from(regs.word(*index)) };
                let len = i128::from(regs.word(*len));
                let inside = index >= 0 && if *inclusive { index <= len } else { index < len };
                regs.set_word(*dst, u64::from(inside));
            }
            O::Select(dst, test, yes, no) => {
                let word = if regs.word(*test) != 0 { regs.word(*yes) } else { regs.word(*no) };
                regs.set_word(*dst, word);
            }
            O::SelectSide(dst, test, yes, no) => {
                let source = if regs.word(*test) != 0 { *yes } else { *no };
                let value = regs.get(source).into_owned();
                regs.set(*dst, value);
            }
            O::IsTag(dst, tag, index) => {
                let result = regs.word(*tag) == *index;
                regs.set_word(*dst, u64::from(result));
            }
            O::Payload(dst, bits, how) => {
                let word = regs.word(*bits);
                let word = match how {
                    Reinterpret::Signed(width) => {
                        let shift = 64 - u32::from(*width);
                        (((word << shift) as i64) >> shift) as u64
                    }
                    Reinterpret::Plain => word,
                };
                regs.set_word(*dst, word);
            }
            O::Check(kind, test) => {
                if regs.word(*test) == 0 {
                    return Err(*kind);
                }
            }
            O::Charge(class) => {
                self.budget = self.budget.checked_sub(1).ok_or(Fault::Abandoned)?;
                let fuel = match class {
                    ChargeClass::Forced | ChargeClass::Owned => true,
                    ChargeClass::Inherited => frame.owner.is_some(),
                };
                if fuel {
                    self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                }
            }
            O::Disjoint(dst, places) => {
                let mut disjoint = true;
                'outer: for (index, left) in places.iter().enumerate() {
                    for right in &places[..index] {
                        if regs.get(*left).overlaps(&regs.get(*right)) {
                            disjoint = false;
                            break 'outer;
                        }
                    }
                }
                regs.set_word(*dst, u64::from(disjoint));
            }
            O::Activate(dst) => {
                self.serial += 1;
                regs.set_word(*dst, self.serial);
            }
            O::Release(src) => {
                let activation = regs.word(*src);
                self.world.leave(activation);
            }
            O::Pack(dst, shape, srcs) => {
                let value = pack(shape, regs, &mut srcs.iter(), &self.world);
                let ty = &self.code.funcs[frame.func].types[*dst];
                regs.set(*dst, Slot::data(value, ty));
            }
            O::Unpack(dsts, shape, src) => {
                let ty = &self.code.funcs[frame.func].types[*src];
                let value = regs.value(*src, ty);
                unpack(shape, &value, regs, &mut dsts.iter(), &self.world);
            }
            O::EntryName(dst, src) => {
                let id = regs.word(*src) as u32;
                let name = self.world.runtime_ids().entries.identity(id).expect("条目编号不属于本会话");
                regs.set(*dst, Slot::object(Value::from(name)));
            }
            O::Valid(dst, src) => {
                let valid = self.world.check_place(&regs.side(*src).materialized()).is_ok();
                regs.set_word(*dst, u64::from(valid));
            }
            O::CheckPlace(src) => self.world.check_place(&regs.side(*src).materialized())?,
            O::Project(dst, src, step) => {
                let parent = place(regs, *src);
                let target = match step {
                    Step::Field(_) => self.world.project(&parent, Projection::Field(symbol))?,
                    Step::Case(_) => self.world.project(&parent, Projection::Case(symbol))?,
                    Step::Index(index) => self.world.project_index(&parent, regs.word(*index) as i64 as i32)?,
                    Step::Key(key) => self.world.project(&parent, Projection::Key((regs.word(*key) as i64 as i32).into()))?,
                    Step::Entry(key) => self.world.project(&parent, Projection::Key(faux_runtime::Key::registry(regs.word(*key) as u32)))?,
                };
                regs.set(*dst, Slot::Location(target));
                self.places += 1;
            }
            O::HasKey(dst, src, step) => {
                let parent = place(regs, *src);
                let key = match step {
                    Step::Key(key) => (regs.word(*key) as i64 as i32).into(),
                    Step::Entry(key) => faux_runtime::Key::registry(regs.word(*key) as u32),
                    _ => unreachable!(),
                };
                let present = self.world.project(&parent, Projection::Key(key)).is_ok();
                regs.set_word(*dst, u64::from(present));
            }
            O::Len(dst, src) => {
                let len = self.world.collection_len(&regs.side(*src).materialized())?;
                regs.set_word(*dst, len as u64);
            }
            O::LoadWord(dst, src) => {
                let word = self.world.read_word(&regs.side(*src).materialized())?;
                regs.set_word(*dst, word);
            }
            O::Load(dsts, shape, layout, src) => {
                let value = self.world.read(&regs.side(*src).materialized(), cfg, layout)?;
                unpack(shape, &value, regs, &mut dsts.iter(), &self.world);
            }
            O::StoreWord(dst, src) => {
                let word = regs.word(*src);
                self.world.write_word(&regs.side(*dst).materialized(), word)?;
            }
            O::Store(dst, shape, layout, srcs) => {
                let value = pack(shape, regs, &mut srcs.iter(), &self.world);
                self.world.write(&regs.side(*dst).materialized(), layout, &value, cfg)?;
            }
            O::Installed(dst, entity, _) => {
                let installed = self.world.entity_place(regs.word(*entity), symbol).is_ok();
                regs.set_word(*dst, u64::from(installed));
            }
            O::Component(dst, entity, _) => {
                let place = self.world.entity_place(regs.word(*entity), symbol)?;
                regs.set(*dst, Slot::Location(place));
                self.places += 1;
            }
            O::Local(dst, src, layout, activation, _) => {
                let value = regs.value(*src, &self.code.funcs[frame.func].types[*src]);
                let place = self.world.local(regs.word(*activation), layout, &value, cfg);
                if cfg.layouts[layout] == Layout::SaveTicket {
                    regs.set(*src, Slot::Empty);
                }
                regs.set(*dst, Slot::Location(place));
                self.places += 1;
            }
            O::TakeLocal(dst, src, layout, activation) => {
                let value = self.world.take_local(regs.word(*activation), &regs.side(*src).materialized(), cfg, layout)?;
                regs.set(*src, Slot::Empty);
                let ty = &self.code.funcs[frame.func].types[*dst];
                regs.set(*dst, Slot::data(value, ty));
            }
            O::Alive(dst, entity) => {
                let alive = self.world.entity_slot(regs.word(*entity)).is_ok();
                regs.set_word(*dst, u64::from(alive));
            }
            O::Spawn(dst) => {
                let entity = self.world.spawn_entity()?;
                regs.set_word(*dst, entity);
            }
            O::Start(target, args) => {
                if self.publish_events {
                    let params = self.code.funcs[*target].params;
                    let mut window = if params == 0 { vec![] } else { self.launch_windows.pop().unwrap_or_default() };
                    window.resize(params, Slot::Empty);
                    for (arg, src) in args {
                        self.copied += regs.get(*src).bytes();
                        window[*arg] = regs.get(*src).into_owned();
                    }
                    self.launches.push((None, Launch { target: *target, owner: frame.owner, args: window }));
                }
            }
            O::Tag(dst, layout, src) => {
                let value = self.world.read(&regs.side(*src).materialized(), cfg, layout)?;
                let Some(Layout::Sum(arms)) = cfg.layouts.get(layout) else { unreachable!() };
                let arm = value.as_object().unwrap().keys().next().unwrap();
                let index = arms.keys().position(|name| name == arm).unwrap();
                regs.set_word(*dst, index as u64);
            }
        }
        Ok(())
    }
}
