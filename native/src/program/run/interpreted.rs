use super::*;

pub(super) fn supports(op: &Op) -> bool {
    matches!(
        op,
        Op::Int(..)
            | Op::Const(..)
            | Op::Copy(..)
            | Op::Local(..)
            | Op::ReadOnlyLocal(..)
            | Op::Read(..)
            | Op::Field(..)
            | Op::Resource(..)
            | Op::Write(..)
            | Op::ProbeComponentPlace(..)
            | Op::Numeric(..)
            | Op::Call(..)
            | Op::Next(..)
            | Op::Return(..)
            | Op::Yield
            | Op::Back(..)
            | Op::Jump(..)
            | Op::Branch(..)
            | Op::Mark
            | Op::Adjust { .. }
            | Op::BorrowRead(..)
            | Op::TakeLocal(..)
            | Op::TryRead(..)
            | Op::Index(..)
            | Op::Key(..)
            | Op::KeyPlace(..)
            | Op::Case(..)
            | Op::Equal(..)
            | Op::Convert(..)
            | Op::Todo
            | Op::GuardInout(..)
            | Op::Charge(_)
            | Op::ChargeNext
            | Op::Builtin(..)
            | Op::ExternCall(..)
            | Op::ProbeIndex(..)
            | Op::PackRecord(..)
            | Op::PackSum(..)
            | Op::IsCase(..)
            | Op::Snapshot(..)
            | Op::OpenQuery(..)
            | Op::AdvanceQuery(..)
            | Op::OpenFrozen(..)
            | Op::AdvanceFrozen(..)
            | Op::OpenInputs(..)
            | Op::AdvanceInput(..)
            | Op::OpenArray(..)
            | Op::AdvanceArray(..)
            | Op::OpenEntities(..)
            | Op::AdvanceEntity(..)
            | Op::EntityComponent(..)
            | Op::RegistryLookup(..)
            | Op::Events(..)
            | Op::Emit(..)
            | Op::Schedule(..)
            | Op::Start(..)
            | Op::Spawn(..)
            | Op::Destroy(..)
            | Op::Attach(..)
            | Op::DetachEntity(..)
            | Op::ProbeComponent(..)
            | Op::Component(..)
            | Op::Install(..)
            | Op::Detach(..)
            | Op::Put(..)
            | Op::Insert(..)
            | Op::Remove(..)
            | Op::Erase(..)
            | Op::Sort(..)
            | Op::Clear(..)
    )
}

fn status_kind(status: u32) -> Fault {
    match status {
        1 => Fault::Overflow,
        2 => Fault::DivideZero,
        3 => Fault::Abandoned,
        4 => Fault::FuelExhausted,
        5 => Fault::InvalidLocation,
        6 => Fault::AlreadyInstalled,
        7 => Fault::OverlappingInout,
        9 => Fault::Todo,
        super::super::HOST_ERROR => Fault::HostError,
        _ => unreachable!("未知解释调用退出状态"),
    }
}

pub(super) struct Interpreter<'call, 'program, E> {
    pub context: &'call mut Context<'program>,
    pub program: &'program Program,
    pub image: &'program Image,
    pub entries: &'call E,
    pub checked: &'call BTreeMap<String, usize>,
    pub frame: u64,
}

impl<E: Entries> Interpreter<'_, '_, E> {
    #[cfg_attr(feature = "profile-stack", inline(never))]
    pub(super) fn interpret(
        &mut self,
        index: usize,
        args: &[u64],
        segment: u64,
        meter: &mut [u64; 2],
        inherited: bool,
        parent_activation: *const u64,
    ) -> Result<Option<u64>, ExecutionFault> {
        let region = self.context.regions[index];
        if let Some(vm) = &mut self.context.value_vm {
            let name = self.context.region_names[index];
            if vm.contains(name) {
                return vm.invoke(name, region, &self.context.codec, &mut self.context.values,
                    args, self.frame, segment, meter, inherited).map(Some);
            }
            *self.context.exec_calls.entry(name.to_owned()).or_default() += 1;
        }
        let params = region.header.signature.params.len();
        let mut pc = args.get(params).copied().unwrap_or(0) as usize;
        let mut slots: BTreeMap<_, _> = if args.len() > params {
            saved_slots(region)
                .into_keys()
                .zip(args[params + 1..].iter().copied())
                .collect()
        } else {
            region
                .header
                .signature
                .params
                .iter()
                .map(|(name, _)| name.clone())
                .zip(args.iter().copied())
                .collect()
        };
        let activation = 0u64;
        let extra = if parent_activation.is_null() {
            ptr::from_ref(&activation)
        } else {
            parent_activation
        };
        let owner = extra as usize;
        if pc != 0 {
            self.context
                .locals
                .insert(owner, std::mem::take(&mut self.context.resumed_locals));
        }
        let metered = inherited || region.header.owner.is_some();
        loop {
            let step = &region.steps[pc];
            let fault = |kind, ordinal| ExecutionFault {
                kind,
                frame: self.frame,
                segment,
                site: Site {
                    node: step.site.node.clone(),
                    ordinal: step.site.ordinal + ordinal,
                },
            };
            let mut charge = |ordinal, force_fuel| {
                meter[0] = meter[0]
                    .checked_sub(1)
                    .ok_or_else(|| fault(Fault::Abandoned, ordinal))?;
                if metered || force_fuel {
                    meter[1] = meter[1]
                        .checked_sub(1)
                        .ok_or_else(|| fault(Fault::FuelExhausted, ordinal))?;
                }
                Ok::<_, ExecutionFault>(())
            };
            let branch = |label: &str| {
                let site = label.parse::<Site>().unwrap();
                region
                    .steps
                    .iter()
                    .position(|step| step.site == site)
                    .unwrap()
            };
            let mut next = pc + 1;
            let mut world = |left, right| {
                self.context
                    .dispatch(index, pc as i64, left, right, ptr::null_mut(), extra)
            };
            let mut dispatch =
                |left, right| world(left, right).map_err(|status| fault(status_kind(status), 0));
            let value = match &step.op {
                Op::Int(dst, value) => Some((dst, i64::from(*value) as u64)),
                Op::Const(dst, _) => Some((dst, dispatch(0, 0)?.unwrap())),
                Op::Copy(dst, src) | Op::BorrowRead(dst, src) => Some((dst, slots[src])),
                Op::Local(dst, src)
                | Op::ReadOnlyLocal(dst, src)
                | Op::Read(dst, src)
                | Op::Field(dst, src, _)
                | Op::Case(dst, src, _)
                | Op::PackSum(dst, _, src)
                | Op::IsCase(dst, src, _)
                | Op::AdvanceEntity(dst, src)
                | Op::EntityComponent(dst, src, ..)
                | Op::ProbeComponent(dst, src, ..)
                | Op::OpenArray(dst, src, _)
                | Op::RegistryLookup(dst, src, ..)
                | Op::TakeLocal(dst, src)
                | Op::TryRead(dst, src) => Some((dst, dispatch(slots[src], 0)?.unwrap())),
                Op::Adjust { dst, src, conditional, .. } => {
                    let flags: Vec<_> = conditional.iter().map(|(flag, _)| slots[flag]).collect();
                    let value = self.context.dispatch(index, pc as i64, slots[src], flags.len() as u64, ptr::null_mut(), flags.as_ptr())
                        .map_err(|status| fault(status_kind(status), 0))?.unwrap();
                    Some((dst, value))
                }
                Op::Index(dst, src, key)
                | Op::Key(dst, src, key)
                | Op::KeyPlace(dst, src, key)
                | Op::Equal(dst, src, key, _)
                | Op::ProbeIndex(dst, src, key) => {
                    Some((dst, dispatch(slots[src], slots[key])?.unwrap()))
                }
                Op::Resource(dst, _)
                | Op::Component(dst, ..)
                | Op::Snapshot(dst)
                | Op::OpenQuery(dst, ..)
                | Op::OpenFrozen(dst, ..)
                | Op::OpenInputs(dst, _)
                | Op::OpenEntities(dst, _)
                | Op::Events(dst, _) => Some((dst, dispatch(0, 0)?.unwrap())),
                Op::PackRecord(dst, fields) => {
                    let words: Vec<_> = fields.values().map(|src| slots[src]).collect();
                    let value = self
                        .context
                        .dispatch(index, pc as i64, 0, 0, ptr::null_mut(), words.as_ptr())
                        .map_err(|status| fault(status_kind(status), 0))?
                        .unwrap();
                    Some((dst, value))
                }
                Op::AdvanceQuery(cursor, bindings, end) => {
                    let mut words = vec![0; bindings.len()];
                    match self.context.dispatch(
                        index,
                        pc as i64,
                        slots[cursor],
                        0,
                        words.as_mut_ptr(),
                        extra,
                    ) {
                        Ok(_) => {
                            for (dst, value) in bindings.iter().zip(words) {
                                if let Some(dst) = dst {
                                    slots.insert(dst.clone(), value);
                                }
                            }
                        }
                        Err(8) => next = branch(end),
                        Err(status) => return Err(fault(status_kind(status), 0)),
                    }
                    None
                }
                Op::AdvanceFrozen(cursor, dst, end) | Op::AdvanceInput(cursor, dst, end) => {
                    match world(slots[cursor], 0) {
                        Ok(value) => dst.as_ref().zip(value),
                        Err(8) => {
                            next = branch(end);
                            None
                        }
                        Err(status) => return Err(fault(status_kind(status), 0)),
                    }
                }
                Op::AdvanceArray(cursor, dst, end) => match world(slots[cursor], 0) {
                    Ok(Some(value)) => Some((dst, value)),
                    Err(8) => {
                        next = branch(end);
                        None
                    }
                    Err(status) => return Err(fault(status_kind(status), 0)),
                    _ => unreachable!("数组游标没有返回值"),
                },
                Op::Emit(_, src) => {
                    dispatch(slots[src], 0)?;
                    None
                }
                Op::Start(target, operands) | Op::Schedule(target, operands, _) => {
                    let (delay, ordinal) = if let Op::Schedule(_, _, delay) = &step.op {
                        (slots[delay], 0)
                    } else {
                        charge(0, false)?;
                        (0, 1)
                    };
                    let words: Vec<_> = self.program.regions[target]
                        .header
                        .signature
                        .params
                        .iter()
                        .map(|(param, _)| slots[&operands[param]])
                        .collect();
                    self.context
                        .dispatch(
                            index,
                            pc as i64,
                            delay,
                            metered.into(),
                            ptr::null_mut(),
                            words.as_ptr(),
                        )
                        .map_err(|status| fault(status_kind(status), ordinal))?;
                    None
                }
                Op::Write(dst, src) => {
                    dispatch(slots[dst], slots[src])?;
                    None
                }
                Op::Put(place, key, src) | Op::Insert(place, key, src) => {
                    let word = slots[src];
                    self.context
                        .dispatch(
                            index,
                            pc as i64,
                            slots[place],
                            slots[key],
                            ptr::null_mut(),
                            ptr::from_ref(&word),
                        )
                        .map_err(|status| fault(status_kind(status), 0))?;
                    None
                }
                Op::Remove(place, key) | Op::Erase(place, key) => {
                    dispatch(slots[place], slots[key])?;
                    None
                }
                Op::Sort(place) | Op::Clear(place) => {
                    dispatch(slots[place], 0)?;
                    None
                }
                Op::Spawn(dst) => {
                    charge(0, false)?;
                    Some((
                        dst,
                        world(0, 0)
                            .map_err(|status| fault(status_kind(status), 1))?
                            .unwrap(),
                    ))
                }
                Op::Destroy(src) | Op::DetachEntity(src, _) => {
                    dispatch(slots[src], 0)?;
                    None
                }
                Op::Attach(entity, _, src) => {
                    dispatch(slots[entity], slots[src])?;
                    None
                }
                Op::Install(_, _, src) => {
                    dispatch(0, slots[src])?;
                    None
                }
                Op::Detach(..) => {
                    dispatch(0, 0)?;
                    None
                }
                Op::ProbeComponentPlace(dst, src, _, _, end) => match world(slots[src], 0) {
                    Ok(Some(value)) => Some((dst, value)),
                    Err(8) => {
                        next = branch(end);
                        None
                    }
                    Err(status) => return Err(fault(status_kind(status), 0)),
                    _ => unreachable!(),
                },
                Op::Numeric(dst, op, left, right) => {
                    let codec = &self.context.codec;
                    let decode = |id: &str| {
                        let ty = layout_id(slot_type(region, id));
                        codec.decode(ty, &self.context.raw(ty, slots[id]))
                    };
                    let ty = layout_id(slot_type(region, left));
                    let number = Number::of(&codec.layouts[ty]).unwrap();
                    let value = number
                        .binary(*op, &decode(left), &decode(right))
                        .map_err(|kind| fault(kind, 0))?;
                    Some((
                        dst,
                        self.context
                            .value(codec.to_value(layout_id(slot_type(region, dst)), &value)),
                    ))
                }
                Op::Convert(dst, src) => {
                    let from = layout_id(slot_type(region, src));
                    let to = layout_id(slot_type(region, dst));
                    let codec = &self.context.codec;
                    let value = codec.decode(from, &self.context.raw(from, slots[src]));
                    let converted = Number::of(&codec.layouts[from])
                        .unwrap()
                        .convert(&value, Number::of(&codec.layouts[to]).unwrap())
                        .map_err(|kind| fault(kind, 0))?;
                    Some((dst, self.context.value(codec.to_value(to, &converted))))
                }
                Op::GuardInout(operands, charged) => {
                    for (index, left) in operands.iter().enumerate() {
                        let place = &self.context.places[slots[left] as usize];
                        if operands[..index].iter().any(|right| {
                            place.overlaps(&self.context.places[slots[right] as usize])
                        }) {
                            return Err(fault(Fault::OverlappingInout, 0));
                        }
                    }
                    if *charged {
                        charge(1, true)?;
                    }
                    None
                }
                Op::Charge(_) => {
                    charge(0, true)?;
                    None
                }
                Op::ChargeNext => {
                    charge(1, true)?;
                    None
                }
                Op::Todo => return Err(fault(Fault::Todo, 0)),
                Op::Builtin(dst, kind, operands, charged) => {
                    if *charged {
                        charge(1, false)?;
                    }
                    use Builtin::*;
                    use faux_exec::number::NumericOp::Gt;
                    let left = slots[&operands[0]];
                    let right = operands.get(1).map_or(0, |id| slots[id]);
                    let value = match kind {
                        Floor => left & !u64::from(u32::MAX),
                        BitAnd | BitOr | BitXor => faux_exec::builtin::bitwise_words(*kind, left, right),
                        FixBits | FixFromBits => left,
                        SinTurns | CosTurns => sine_word(left, *kind == CosTurns),
                        Min | Max | Clamp => {
                            let layout = layout_id(slot_type(region, &operands[0]));
                            let codec = &self.context.codec;
                            let decode =
                                |word| codec.decode(layout, &self.context.raw(layout, word));
                            let number = Number::of(&codec.layouts[layout]).unwrap();
                            let greater = |first, second| {
                                number.binary(Gt, &decode(first), &decode(second)).unwrap()
                                    == json!(true)
                            };
                            let select = if greater(left, right) == (*kind != Min) {
                                left
                            } else {
                                right
                            };
                            if *kind == Clamp {
                                let high = slots[&operands[2]];
                                if greater(select, high) { high } else { select }
                            } else {
                                select
                            }
                        }
                        _ => {
                            let argument = if *kind == Format {
                                meter[0]
                            } else {
                                operands.get(2).map_or(0, |id| slots[id])
                            };
                            self.context
                                .dispatch(
                                    index,
                                    pc as i64,
                                    left,
                                    right,
                                    ptr::null_mut(),
                                    ptr::from_ref(&argument),
                                )
                                .map_err(|status| {
                                    fault(status_kind(status), if *charged { 2 } else { 0 })
                                })?
                                .unwrap()
                        }
                    };
                    Some((dst, value))
                }
                Op::ExternCall(dst, _, operands, charged) => {
                    if *charged {
                        charge(1, false)?;
                    }
                    let packet: Vec<u64> = operands.iter().map(|id| slots[id]).collect();
                    let value = self
                        .context
                        .dispatch(
                            index,
                            pc as i64,
                            packet.len() as u64,
                            0,
                            ptr::null_mut(),
                            packet.as_ptr(),
                        )
                        .map_err(|status| {
                            fault(status_kind(status), if *charged { 2 } else { 0 })
                        })?
                        .unwrap();
                    Some((dst, value))
                }
                Op::Call(dst, _, operands) | Op::Next(dst, operands) => {
                    let layer = matches!(step.op, Op::Next(..));
                    let target = match &step.op {
                        Op::Call(_, name, _) => name,
                        _ => region.header.lower.as_ref().unwrap(),
                    };
                    let mut window = vec![];
                    let mut borrows: Vec<&rt::Place> = vec![];
                    for (id, ty) in &self.program.regions[target].header.signature.params {
                        let raw = operands.get(id).map_or_else(
                            || {
                                let position = region
                                    .header
                                    .signature
                                    .params
                                    .iter()
                                    .position(|(name, _)| name == id)
                                    .unwrap();
                                args[position]
                            },
                            |source| slots[source],
                        );
                        if matches!(ty, Ty::Inout(_)) {
                            let place = &self.context.places[raw as usize];
                            if borrows.iter().any(|old| old.overlaps(place)) {
                                return Err(fault(Fault::OverlappingInout, 0));
                            }
                            borrows.push(place);
                        }
                        window.push(raw);
                    }
                    charge(1, false)?;
                    let parent = if layer { extra } else { ptr::null() };
                    if self.context.schemas.contains_key(target) {
                        let callee = &self.program.regions[target];
                        let initial = saved_slots(callee)
                            .keys()
                            .map(|key| {
                                callee
                                    .header
                                    .signature
                                    .params
                                    .iter()
                                    .position(|(name, _)| name == key)
                                    .map_or(u64::MAX, |index| window[index])
                            })
                            .collect::<Vec<_>>();
                        window.push(0);
                        window.extend(initial);
                    }
                    if let Some(&target_index) = self.checked.get(target) {
                        let Some(result) =
                            self.interpret(target_index, &window, segment, meter, metered, parent)?
                        else {
                            self.context.capture_interpreted(
                                index,
                                pc,
                                &slots,
                                &args[..params],
                                owner,
                                !parent_activation.is_null(),
                                metered,
                            );
                            return Ok(None);
                        };
                        slots.insert(dst.clone(), result);
                        pc = next;
                        continue;
                    }
                    let mut result = 0;
                    let mut site = 0;
                    let status = unsafe {
                        self.entries.invoke(
                            target,
                            self.image.symbols[target],
                            ptr::from_mut(&mut *self.context).cast(),
                            meter.as_mut_ptr(),
                            &mut site,
                            &mut result,
                            window.as_ptr(),
                            parent,
                            metered,
                        )
                    };
                    if status == 10 {
                        self.context.capture_interpreted(
                            index,
                            pc,
                            &slots,
                            &args[..params],
                            owner,
                            !parent_activation.is_null(),
                            metered,
                        );
                        return Ok(None);
                    }
                    if status == 11 {
                        return Err(self.context.table_fault.take().unwrap());
                    }
                    if status != 0 {
                        return Err(ExecutionFault {
                            kind: status_kind(status),
                            frame: self.frame,
                            segment,
                            site: self.image.sites[site as usize].clone(),
                        });
                    }
                    Some((dst, result))
                }
                Op::Yield => {
                    self.context.capture_interpreted(
                        index,
                        pc,
                        &slots,
                        &args[..params],
                        owner,
                        !parent_activation.is_null(),
                        metered,
                    );
                    return Ok(None);
                }
                Op::Return(src) => {
                    if parent_activation.is_null() {
                        self.context
                            .dispatch(index, LEAVE as i64, 0, 0, ptr::null_mut(), extra)
                            .unwrap();
                    }
                    return Ok(Some(slots[src]));
                }
                Op::Back(label) => {
                    charge(0, false)?;
                    next = branch(label);
                    None
                }
                Op::Jump(label) => {
                    next = branch(label);
                    None
                }
                Op::Branch(test, yes, no) => {
                    next = branch(if slots[test] != 0 { yes } else { no });
                    None
                }
                Op::Mark => None,
                _ => unreachable!("操作不在任务解释计划内"),
            };
            if let Some((dst, value)) = value {
                slots.insert(dst.clone(), value);
            }
            pc = next;
        }
    }
}

fn sine_word(turns: u64, cosine: bool) -> u64 {
    let fraction = turns.wrapping_add(if cosine { 1 << 30 } else { 0 }) & 0xffff_ffff;
    let quadrant = fraction >> 30;
    let within = i128::from(fraction & 0x3fff_ffff);
    let within = if quadrant % 2 == 1 {
        (1 << 30) - within
    } else {
        within
    };
    let angle = (within * 6_746_518_852) >> 30;
    let square = (angle * angle) >> 32;
    let (mut term, mut sum) = (angle, angle);
    for divisor in [6, 20, 42, 72, 110] {
        term = -((term * square) >> 32) / divisor;
        sum += term;
    }
    (if quadrant >= 2 { -sum } else { sum }) as u64
}
