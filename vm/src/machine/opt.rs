//! 优化代码里紧凑映像（`compact.rs`）不直接执行的字层面指令：世界访问、不常见的运算。
//!
//! 数值语义逐条对照 `faux_exec::number`：整数在 i128 上算出精确值再按溢出策略收回，`fix` 是
//! Q32.32，浮点先换成 f64 计算再按目标精度取位模式。

use super::*;
use crate::opt::{
    Leaf, OptOp, Reinterpret, Shape, Step, Unary,
    eval::{arith, convert, fit, float, holds, order, real, shift, wide},
};
use faux_exec::number::Number;
use faux_mid::ir::{ChargeClass, Cmp, FloatOp};

fn word_json(leaf: &Leaf, word: u64, world: &World) -> Value {
    match leaf {
        Leaf::Registry => Value::from(world.runtime_ids().entries.identity(word as u32).expect("条目编号不属于本会话")),
        leaf => plain_word(leaf, word),
    }
}

/// 只凭字本身就能换的叶。
fn plain_word(leaf: &Leaf, word: u64) -> Value {
    match leaf {
        Leaf::Number(Number::Integer { signed: false, .. } | Number::F32 | Number::F64) | Leaf::Entity | Leaf::Snapshot => {
            Value::from(word)
        }
        Leaf::Number(_) => Value::from(word as i64),
        Leaf::Bool => Value::from(word != 0),
        Leaf::Tag(arms) => Value::from(arms[word as usize].clone()),
        Leaf::Registry | Leaf::Text => unreachable!("这个叶不能只凭字换成 JSON"),
    }
}

/// 平铺的记录或和型换成 JSON；形状须是 [`Shape::plain`]。
pub(super) fn plain_value(shape: &Shape, words: &[u64]) -> Value {
    match shape {
        Shape::Leaf(leaf) => plain_word(leaf, words[0]),
        Shape::Record(fields) => {
            let mut at = 0;
            Value::Object(fields.iter().map(|(field, shape)| {
                let from = at;
                at += shape.width();
                (field.clone(), plain_value(shape, &words[from..at]))
            }).collect())
        }
        Shape::Sum(arms, _) => {
            let (arm, shape) = &arms[words[0] as usize];
            json!({ arm: plain_value(shape, &words[1..=shape.width()]) })
        }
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

/// [`Shape::record`] 给出的记录逐叶写成字，返回用掉的个数。
pub(super) fn record_words(shape: &Shape, value: &Value, out: &mut [u64]) -> usize {
    match shape {
        Shape::Record(fields) => fields.iter().fold(0, |at, (field, shape)| at + record_words(shape, &value[field], &mut out[at..])),
        Shape::Leaf(leaf) => {
            out[0] = match leaf {
                Leaf::Number(Number::Integer { signed: false, .. } | Number::F32 | Number::F64) | Leaf::Entity | Leaf::Snapshot => {
                    value.as_u64().unwrap()
                }
                Leaf::Number(_) => value.as_i64().unwrap() as u64,
                Leaf::Bool => u64::from(value.as_bool().unwrap()),
                Leaf::Registry | Leaf::Text | Leaf::Tag(_) => unreachable!("记录里有不能直传的叶"),
            };
            1
        }
        Shape::Sum(..) => unreachable!("记录里有和型"),
    }
}

/// 注册表行里的一个叶。
pub(super) enum Cell {
    Word(u64),
    Text(Rc<Value>),
}

/// 常量行按形状拆成叶，次序同 [`unpack`]；和型载荷里有文本的拆不了（那里的字是本帧文本表的编号）。
pub(super) fn cells(shape: &Shape, value: &Value, world: &World, out: &mut Vec<Cell>) -> bool {
    match shape {
        Shape::Leaf(Leaf::Text) => out.push(Cell::Text(Rc::new(value.clone()))),
        Shape::Leaf(leaf) => out.push(Cell::Word(json_word(leaf, value, world))),
        Shape::Record(fields) => return fields.iter().all(|(field, shape)| cells(shape, &value[field], world, out)),
        Shape::Sum(arms, width) => {
            let (arm, inner) = value.as_object().unwrap().iter().next().unwrap();
            let index = arms.iter().position(|(name, _)| name == arm).unwrap();
            out.push(Cell::Word(index as u64));
            let start = out.len();
            if !cells(&arms[index].1, inner, world, out) || out[start..].iter().any(|cell| matches!(cell, Cell::Text(_))) {
                return false;
            }
            out.resize_with(start + width, || Cell::Word(0));
        }
    }
    true
}

/// 只看字的运算：操作数按 [`OptOp::reads`] 的次序给出，写 [`OptOp::writes`] 的第一个寄存器。
pub(super) fn evaluate(op: &OptOp, args: [u64; 3]) -> Outcome<u64> {
    use OptOp as O;
    let [first, second, third] = args;
    Ok(match op {
        O::Shift(_, None, op, number, right_signed, ..) => shift(*op, *number, *right_signed, first, second)?,
        O::Float(_, op, single, ..) => {
            let (left, right) = (real(*single, first), real(*single, second));
            float(*single, match op {
                FloatOp::Add => left + right,
                FloatOp::Sub => left - right,
                FloatOp::Mul => left * right,
                FloatOp::Div => left / right,
                FloatOp::Rem => left % right,
            })
        }
        O::FloatCompare(_, cmp, single, ..) => {
            let (left, right) = (real(*single, first), real(*single, second));
            u64::from(match cmp {
                Cmp::Eq => left == right,
                Cmp::Ne => left != right,
                Cmp::Lt => left < right,
                Cmp::Le => left <= right,
                Cmp::Gt => left > right,
                Cmp::Ge => left >= right,
            })
        }
        O::TotalCompare(_, cmp, single, ..) => u64::from(holds(*cmp, real(*single, first).total_cmp(&real(*single, second)))),
        O::Convert(_, from, to, _) => convert(*from, *to, first)?,
        O::Unary(_, unary, number, _) => match (unary, number) {
            (Unary::Abs, Number::Integer { bits, signed, overflow }) => {
                let abs = wide(*number, first).abs();
                fit(Some(abs), abs, *bits, *signed, *overflow)?
            }
            (Unary::Abs, Number::Fix) => (first as i64).checked_abs().ok_or(Fault::Overflow)? as u64,
            (Unary::Abs, _) => {
                let single = *number == Number::F32;
                float(single, real(single, first).abs())
            }
            (Unary::Floor, _) => ((first as i64) & !0xffff_ffff) as u64,
            (Unary::SinTurns, _) => numeric::trig_turns(faux_exec::ir::Builtin::SinTurns, first as i64) as u64,
            (Unary::CosTurns, _) => numeric::trig_turns(faux_exec::ir::Builtin::CosTurns, first as i64) as u64,
            (Unary::FitI32, _) => u64::from(i32::try_from(wide(*number, first)).is_ok()),
        },
        O::Bound(_, max, number, ..) => if order(*number, first, second).is_gt() == *max { first } else { second },
        O::Bits(_, builtin, ..) => faux_exec::builtin::bitwise_words(*builtin, first, second),
        O::Clamp(_, number, ..) => {
            let lower = if order(*number, first, second).is_gt() { first } else { second };
            if order(*number, lower, third).is_gt() { third } else { lower }
        }
        O::InBounds(_, _, _, inclusive, signed) => {
            let index = if *signed { i128::from(first as i64) } else { i128::from(first) };
            let len = i128::from(second);
            u64::from(index >= 0 && if *inclusive { index <= len } else { index < len })
        }
        _ => unreachable!("不是只看字的运算"),
    })
}

/// 叶拼成执行形的值。
pub(super) fn pack(shape: &Shape, regs: &Registers, srcs: &mut std::slice::Iter<'_, Reg>, world: &World) -> Value {
    pack_leaves(shape, regs, srcs, world, false)
}

/// `payload`：在和型载荷里，文本叶是文本表的编号。
fn pack_leaves(shape: &Shape, regs: &Registers, srcs: &mut std::slice::Iter<'_, Reg>, world: &World, payload: bool) -> Value {
    match shape {
        Shape::Leaf(Leaf::Text) if payload => world.text(regs.word(*srcs.next().unwrap())).as_ref().clone(),
        Shape::Leaf(Leaf::Text) => {
            let reg = *srcs.next().unwrap();
            regs.borrowed(reg).cloned().expect("文本寄存器为空")
        }
        Shape::Leaf(leaf) => word_json(leaf, regs.word(*srcs.next().unwrap()), world),
        Shape::Record(fields) => Value::Object(
            fields.iter().map(|(field, shape)| (field.clone(), pack_leaves(shape, regs, srcs, world, payload))).collect(),
        ),
        Shape::Sum(arms, width) => {
            let tag = regs.word(*srcs.next().unwrap()) as usize;
            let payload: Vec<Reg> = srcs.by_ref().take(*width).copied().collect();
            let (arm, shape) = &arms[tag];
            let value = pack_leaves(shape, regs, &mut payload.iter(), world, true);
            json!({ arm: value })
        }
    }
}

/// 执行形的值拆成叶。
pub(super) fn unpack(shape: &Shape, value: &Value, regs: &mut Registers, dsts: &mut std::slice::Iter<'_, Reg>, world: &mut World) {
    unpack_leaves(shape, value, regs, dsts, world, false);
}

fn unpack_leaves(shape: &Shape, value: &Value, regs: &mut Registers, dsts: &mut std::slice::Iter<'_, Reg>, world: &mut World, payload: bool) {
    match shape {
        Shape::Leaf(Leaf::Text) if payload => {
            let word = world.text_word(Rc::new(value.clone()));
            regs.set_word(*dsts.next().unwrap(), word);
        }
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
                unpack_leaves(shape, &value[field], regs, dsts, world, payload);
            }
        }
        Shape::Sum(arms, width) => {
            let (arm, inner) = value.as_object().unwrap().iter().next().unwrap();
            let index = arms.iter().position(|(name, _)| name == arm).unwrap();
            regs.set_word(*dsts.next().unwrap(), index as u64);
            let mut slots: Vec<Reg> = dsts.by_ref().take(*width).copied().collect();
            let rest = slots.split_off(arms[index].1.width());
            unpack_leaves(&arms[index].1, inner, regs, &mut slots.iter(), world, true);
            for reg in rest {
                regs.set_word(reg, 0);
            }
        }
    }
}

impl Driver<'_> {
    /// 没有紧凑映像的函数：逐条解释字节码里的字层面指令、跳转和分支，停在下一条交给执行循环的指令上。
    pub(super) fn run_plain(&mut self, frame: &mut Frame, func: &Function) -> Result<(), Failure> {
        loop {
            let pc = frame.pc;
            match &func.ops[pc] {
                Ins::Opt(OptOp::CompareBranch(cmp, signed, left, right, yes, no)) => {
                    self.count += 1;
                    let (left, right) = (frame.regs.word(*left), frame.regs.word(*right));
                    let order = if *signed { (left as i64).cmp(&(right as i64)) } else { left.cmp(&right) };
                    frame.pc = if holds(*cmp, order) { *yes } else { *no };
                }
                Ins::Opt(OptOp::TagBranch(tag, index, yes, no)) => {
                    self.count += 1;
                    frame.pc = if frame.regs.word(*tag) == *index { *yes } else { *no };
                }
                Ins::Opt(OptOp::ChargeJump(class, target)) => {
                    self.count += 1;
                    let charged = self.budget.checked_sub(1).ok_or(Fault::Abandoned).and_then(|budget| {
                        self.budget = budget;
                        let fuel = match class {
                            ChargeClass::Forced | ChargeClass::Owned => true,
                            ChargeClass::Inherited => frame.owner.is_some(),
                        };
                        if fuel {
                            self.fuel = self.fuel.checked_sub(1).ok_or(Fault::FuelExhausted)?;
                        }
                        Ok(())
                    });
                    if let Err(kind) = charged {
                        return Err(Failure { kind, frame: self.frame - 1, segment: self.segment, site: func.sites[pc].clone() });
                    }
                    frame.pc = *target;
                }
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

    pub(super) fn opt_step(&mut self, frame: &mut Frame, pc: usize, op: &OptOp) -> Outcome<()> {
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
            O::Shift(dst, Some(ok), op, number, right_signed, left, right) => {
                let (value, fits) = match shift(*op, *number, *right_signed, regs.word(*left), regs.word(*right)) {
                    Err(Fault::Overflow) => (0, 0),
                    result => (result?, 1),
                };
                regs.set_word(*dst, value);
                regs.set_word(*ok, fits);
            }
            O::Shift(dst, None, _, _, _, left, right) | O::Float(dst, _, _, left, right) | O::FloatCompare(dst, _, _, left, right)
            | O::TotalCompare(dst, _, _, left, right) | O::Bound(dst, _, _, left, right) | O::Bits(dst, _, left, right) | O::InBounds(dst, left, right, ..) => {
                let result = evaluate(op, [regs.word(*left), regs.word(*right), 0])?;
                regs.set_word(*dst, result);
            }
            O::Convert(dst, _, _, src) | O::Unary(dst, _, _, src) => {
                let result = evaluate(op, [regs.word(*src), 0, 0])?;
                regs.set_word(*dst, result);
            }
            O::Clamp(dst, _, value, low, high) => {
                let result = evaluate(op, [regs.word(*value), regs.word(*low), regs.word(*high)])?;
                regs.set_word(*dst, result);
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
            O::TextPayload(dst, src) => {
                let text = self.world.text(regs.word(*src)).clone();
                regs.set(*dst, Slot::Shared(text));
            }
            O::TextWord(dst, src) => {
                let text = match &*regs.get(*src) {
                    Slot::Shared(text) => text.clone(),
                    other => Rc::new(other.borrowed().cloned().expect("文本寄存器为空")),
                };
                let word = self.world.text_word(text);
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
                if shape.plain() {
                    let words = srcs.iter().map(|src| regs.word(*src)).collect();
                    regs.set(*dst, Slot::Flat(Rc::new(Flat { words, shape: shape.clone(), value: Default::default() })));
                    return Ok(());
                }
                let value = pack(shape, regs, &mut srcs.iter(), &self.world);
                let ty = &self.code.funcs[frame.func].types[*dst];
                regs.set(*dst, Slot::data(value, ty));
            }
            O::Unpack(dsts, shape, src) => {
                // 成块的值共用一份，拆叶时不复制整棵。
                let slot = regs.get(*src).into_owned();
                if let Slot::Flat(flat) = &slot {
                    for (dst, word) in dsts.iter().zip(&flat.words) { regs.set_word(*dst, *word); }
                    return Ok(());
                }
                let ty = &self.code.funcs[frame.func].types[*src];
                let value = slot.borrowed().map_or_else(|| std::borrow::Cow::Owned(slot.value(ty)), std::borrow::Cow::Borrowed);
                unpack(shape, &value, regs, &mut dsts.iter(), &mut self.world);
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
                let projection = match step {
                    Step::Field(_) => Projection::Field(symbol),
                    Step::Case(_) => Projection::Case(symbol),
                    Step::Index(index) => Projection::Index(regs.word(*index) as i64 as i32),
                    Step::CheckedIndex(index, signed) => {
                        let word = regs.word(*index);
                        let wide = if *signed { i128::from(word as i64) } else { i128::from(word) };
                        Projection::Index(i32::try_from(wide).map_err(|_| Fault::OutOfBounds)?)
                    }
                    Step::Key(key) => Projection::Key((regs.word(*key) as i64 as i32).into()),
                    Step::Entry(key) => Projection::Key(faux_runtime::Key::registry(regs.word(*key) as u32)),
                };
                // 目标寄存器里已有位置时就地改写，循环里不必每圈分配路径。
                if let Some((parent, target)) = regs.projection_slots(*dst, *src) {
                    self.world.project_into(&parent.materialized(), projection, target)?;
                } else {
                    let parent = place(regs, *src);
                    let target = match projection {
                        Projection::Index(index) => self.world.project_index(&parent, index)?,
                        projection @ Projection::Key(_) => self.world.project_key(&parent, projection)?,
                        projection => self.world.project(&parent, projection)?,
                    };
                    regs.set(*dst, Slot::Location(target));
                }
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
            O::Load(dsts, _, _, src) if symbol != 0
                && self.world.read_span(&regs.side(*src).materialized().into_owned(), &self.hot.spans[symbol as usize - 1],
                    |index, word| regs.set_word(dsts[index], word))? => {}
            O::Load(dsts, shape, layout, src) => {
                let value = self.world.read(&regs.side(*src).materialized(), cfg, layout)?;
                unpack(shape, &value, regs, &mut dsts.iter(), &mut self.world);
            }
            O::StoreWord(dst, src) => {
                let word = regs.word(*src);
                self.world.write_word(&regs.side(*dst).materialized(), word)?;
            }
            O::Store(dst, _, _, srcs) if symbol != 0
                && self.world.write_span(&regs.side(*dst).materialized(), &self.hot.spans[symbol as usize - 1],
                    |index| regs.word(srcs[index]))? => {}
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
            O::LoadPair(left, right, src, _) => {
                let place = regs.side(*src).materialized().into_owned();
                let (first, second) = match self.world.read_signed_pair(&place) {
                    Ok(words) if symbol == 1 => (words[1], words[0]),
                    Ok(words) => (words[0], words[1]),
                    Err(_) => {
                        let Some(Ty::ReadOnly(layout) | Ty::Inout(layout)) = self.code.funcs[frame.func].types.get(*src) else { unreachable!() };
                        let value = self.world.read(&place, cfg, layout)?;
                        let Some(Layout::Record(fields)) = cfg.layouts.get(layout) else { unreachable!() };
                        let mut keys = fields.keys();
                        let (first, second) = (keys.next().unwrap(), keys.next().unwrap());
                        (value[first].as_i64().unwrap(), value[second].as_i64().unwrap())
                    }
                };
                regs.set_word(*left, first as u64);
                regs.set_word(*right, second as u64);
            }
            O::StorePair(dst, left, right, shape, layout) => {
                let place = regs.side(*dst).materialized().into_owned();
                let (first, second) = (regs.word(*left) as i64, regs.word(*right) as i64);
                let words = if symbol == 1 { [second, first] } else { [first, second] };
                if !matches!(self.world.store_signed_pair(&place, words), Ok(true)) {
                    let value = pack(shape, regs, &mut [*left, *right].iter(), &self.world);
                    self.world.write(&place, layout, &value, cfg)?;
                }
            }
            O::NextEntity(tag, entity, cursor, arms) => {
                let Slot::Entities(rows) = regs.side_mut(*cursor) else { unreachable!() };
                let next = self.world.advance_entities(rows, false).and_then(|row| row[0]);
                regs.set_word(*tag, arms[usize::from(next.is_some())]);
                regs.set_word(*entity, next.unwrap_or(0));
            }
            O::LoadField(dst, src, _) => {
                let word = self.world.read_field_word(&regs.side(*src).materialized(), symbol)?;
                regs.set_word(*dst, word);
            }
            O::CompareBranch(..) | O::TagBranch(..) | O::ChargeJump(..) => unreachable!("转移在紧凑循环里执行"),
            O::FillCell(layer, index, color) => {
                let layer = match &*regs.get(*layer) {
                    Slot::Shared(text) => text.clone(),
                    other => Rc::new(other.borrowed().cloned().expect("文本寄存器为空")),
                };
                let color = color.map(|reg| f64::from_bits(regs.word(reg)));
                self.effects.push(Effect::Overlay(Overlay::FillCell { layer, index: regs.word(*index) as u32, color }));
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
