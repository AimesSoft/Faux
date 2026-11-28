use super::*;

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
        _ => unreachable!("未知任务退出状态"),
    }
}

impl<E: Entries> Session<'_, E> {
    #[cfg_attr(feature = "profile-stack", inline(never))]
    pub(super) fn interpret(
        &mut self,
        index: usize,
        args: &[u64],
        segment: u64,
        meter: &mut [u64; 2],
        inherited: bool,
    ) -> Result<(), ExecutionFault> {
        let region = self.context.regions[index];
        let params = region.header.signature.params.len();
        let mut pc = args[params] as usize;
        let mut slots: BTreeMap<_, _> = saved_slots(region)
            .into_keys()
            .zip(args[params + 1..].iter().copied())
            .collect();
        let activation = 0u64;
        let extra = ptr::from_ref(&activation);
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
            let mut charge = |ordinal| {
                meter[0] = meter[0]
                    .checked_sub(1)
                    .ok_or_else(|| fault(Fault::Abandoned, ordinal))?;
                if metered {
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
                Op::Int(dst, value) => Some((dst, *value as u32 as u64)),
                Op::Copy(dst, src) => Some((dst, slots[src])),
                Op::Local(dst, src)
                | Op::ReadOnlyLocal(dst, src)
                | Op::Read(dst, src)
                | Op::Field(dst, src, _) => Some((dst, dispatch(slots[src], 0)?.unwrap())),
                Op::Resource(dst, _) => Some((dst, dispatch(0, 0)?.unwrap())),
                Op::Write(dst, src) => {
                    dispatch(slots[dst], slots[src])?;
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
                Op::Builtin(dst, kind, operands, charged) => {
                    if *charged {
                        charge(1)?;
                    }
                    let left = slots[&operands[0]] as i32;
                    let right = slots[&operands[1]] as i32;
                    Some((
                        dst,
                        (if *kind == Builtin::Min {
                            left.min(right)
                        } else {
                            left.max(right)
                        }) as u32 as u64,
                    ))
                }
                Op::Call(dst, target, operands) => {
                    let mut window = vec![];
                    let mut borrows: Vec<&rt::Place> = vec![];
                    for (id, ty) in &self.program.regions[target].header.signature.params {
                        let raw = slots[&operands[id]];
                        if matches!(ty, Ty::Inout(_)) {
                            let place = &self.context.places[raw as usize];
                            if borrows.iter().any(|old| old.overlaps(place)) {
                                return Err(fault(Fault::OverlappingInout, 0));
                            }
                            borrows.push(place);
                        }
                        window.push(raw);
                    }
                    charge(1)?;
                    let mut result = 0;
                    let mut site = 0;
                    let status = unsafe {
                        self.entries.invoke(
                            target,
                            self.image.symbols[target],
                            ptr::from_mut(&mut self.context).cast(),
                            meter.as_mut_ptr(),
                            &mut site,
                            &mut result,
                            window.as_ptr(),
                            ptr::null(),
                            metered,
                        )
                    };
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
                    let mut packet = slots.values().copied().collect::<Vec<_>>();
                    packet.extend_from_slice(&args[..params]);
                    packet.push(0);
                    self.context
                        .dispatch(
                            index,
                            pc as i64,
                            owner as u64,
                            metered.into(),
                            ptr::null_mut(),
                            packet.as_ptr(),
                        )
                        .unwrap();
                    return Ok(());
                }
                Op::Return(_) => {
                    self.context
                        .dispatch(index, LEAVE as i64, 0, 0, ptr::null_mut(), extra)
                        .unwrap();
                    return Ok(());
                }
                Op::Back(label) => {
                    charge(0)?;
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
