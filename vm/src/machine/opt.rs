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
                let value = pack(shape, regs, &mut srcs.iter(), &self.world);
                let ty = &self.code.funcs[frame.func].types[*dst];
                regs.set(*dst, Slot::data(value, ty));
            }
            O::Unpack(dsts, shape, src) => {
                let ty = &self.code.funcs[frame.func].types[*src];
                let value = regs.value(*src, ty);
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
            O::Load(dsts, shape, layout, src) => {
                let value = self.world.read(&regs.side(*src).materialized(), cfg, layout)?;
                unpack(shape, &value, regs, &mut dsts.iter(), &mut self.world);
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
                // 与执行形 `FillCell` 产生同一个值，直接拼，不经 JSON 重新序列化。
                let channel = |reg: &Reg| {
                    let value = f64::from_bits(regs.word(*reg));
                    Value::from(if value.is_finite() { value } else { 0.0 })
                };
                let args = vec![
                    regs.value(*layer, &self.code.funcs[frame.func].types[*layer]),
                    Value::from(regs.word(*index)),
                    Value::Array(color.iter().map(channel).collect()),
                ];
                let mut effect = serde_json::Map::new();
                effect.insert("call".into(), Value::from("tidegarden.render.fill_cell"));
                effect.insert("args".into(), Value::Array(args));
                self.effects.push(Effect::Overlay(Value::Object(effect)));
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
