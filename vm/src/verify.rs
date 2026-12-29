use crate::code::*;
use faux_exec::{abi::{Layout, Names, QueryAccess, Ty}, key::Keys};
use std::collections::{BTreeSet, VecDeque};

pub(crate) fn fits(
    value: &serde_json::Value,
    ty: &str,
    layouts: &faux_exec::abi::Names<Layout>,
) -> bool {
    let Some(layout) = layouts.get(ty) else {
        return false;
    };
    let item_fits = |value, ty: &str| fits(value, ty, layouts);
    match layout {
        Layout::I32 => value.as_i64().is_some_and(|num| i32::try_from(num).is_ok()),
        Layout::I64 => value.as_i64().is_some(),
        Layout::Entity => value.as_u64().is_some(),
        Layout::Number(number) => number.fits(value),
        Layout::Text => value.is_string(),
        Layout::RegistryId(entries) => value.as_str().is_some_and(|key| entries.iter().any(|entry| entry == key)),
        Layout::SaveTicket | Layout::Snapshot => false,
        Layout::Bool => value.is_boolean(),
        Layout::Array(item) | Layout::FixedArray(item, _) => value.as_array().is_some_and(|rows| {
            !matches!(layout, Layout::FixedArray(_, len) if *len != rows.len())
                && rows.iter().all(|row| item_fits(row, item))
        }),
        Layout::Record(fields) => value.as_object().is_some_and(|row| {
            row.len() == fields.len() && fields.iter().all(|(key, ty)| row.get(key).is_some_and(|cell| item_fits(cell, ty)))
        }),
        Layout::Map(ty, item) => value.as_object().is_some_and(|rows| rows.iter().all(|(key, row)|
            Keys::new(layouts, &Names::new()).parse(ty, key).is_some() && item_fits(row, item))),
        Layout::Sum(cases) => value.as_object().is_some_and(|row| row.len() == 1
            && row.iter().all(|(key, cell)| cases.get(key).is_some_and(|ty| item_fits(cell, ty)))),
    }
}

impl Code {
    pub fn check_cache(&self, bytes: &[u8]) -> Result<(), String> {
        let image: Code = serde_json::from_slice(bytes).map_err(|_| "字节码编码损坏")?;
        self.check_stream(&image)
    }
    pub(crate) fn check_stream(&self, image: &Code) -> Result<(), String> {
        if image.version != self.version
            || image.fixed != self.fixed
            || image.cfg != self.cfg
            || image.root != self.root
            || image.before != self.before
            || image.schemas != self.schemas
            || image.funcs.len() != self.funcs.len()
        {
            return Err("会话契约不符".into());
        }
        let sites = self.inlinable_sites();
        for (index, (func, decl)) in image.funcs.iter().zip(&self.funcs).enumerate() {
            if decl.ops.is_empty() {
                if func != decl { return Err(format!("原生入口描述不符：{}", decl.name)); }
                continue;
            }
            if func.optimized {
                self.check_optimized(func, decl, &sites[index])?;
                continue;
            }
            if func.name != decl.name
                || func.owner != decl.owner
                || func.result != decl.result
                || func.lower != decl.lower
                || func.names != decl.names
                || func.types != decl.types
                || func.registers != decl.registers
                || func.params != decl.params
                || func.sites != decl.sites
                || func.resume_slots != decl.resume_slots
                || func.resume_points != decl.resume_points
                || func.suspendable != decl.suspendable
                || func.ops.len() != func.sites.len()
                || func.labels != decl.labels
                || func.direct.len() != func.ops.len()
            {
                return Err("区域或位点契约不符".into());
            }
        }
        for func in &image.funcs {
            if !func.ops.is_empty() { image.flow(func)?; }
        }
        Ok(())
    }
    /// 每个函数优化后允许出现的位点：本区域和它经调用、进入下层可达的区域的每一步，及其后两个微操作。
    fn inlinable_sites(&self) -> Vec<BTreeSet<(String, u32)>> {
        let own: Vec<BTreeSet<(String, u32)>> = self
            .funcs
            .iter()
            .map(|func| {
                func.sites
                    .iter()
                    .flat_map(|site| (0..3).map(move |phase| (site.node.to_string(), site.ordinal + phase)))
                    .collect()
            })
            .collect();
        (0..self.funcs.len())
            .map(|start| {
                let mut seen = BTreeSet::from([start]);
                let mut pending = vec![start];
                while let Some(index) = pending.pop() {
                    for op in &self.funcs[index].ops {
                        if let Ins::Enter { target, .. } = op
                            && seen.insert(*target)
                        {
                            pending.push(*target);
                        }
                    }
                }
                seen.into_iter().flat_map(|index| own[index].iter().cloned()).collect()
            })
            .collect()
    }

    /// 优化函数的契约：签名和参数寄存器与执行形降级相同，位点属于本函数或可能被内联的区域，
    /// 恢复表的每一项落在挂起后继上、恢复点是执行形的挂起后继、活槽与执行形的规范活槽相同。
    fn check_optimized(&self, func: &Function, decl: &Function, sites: &BTreeSet<(String, u32)>) -> Result<(), String> {
        let bad = |what: &str| Err(format!("{} 优化代码契约不符：{what}", func.name));
        if func.name != decl.name || func.owner != decl.owner || func.result != decl.result || func.lower != decl.lower
            || func.params != decl.params
        {
            return bad("签名");
        }
        let size = func.types.len();
        if func.names.len() != size || func.registers.entries.len() != size
            || func.names[..func.params] != decl.names[..decl.params]
            || func.types[..func.params] != decl.types[..decl.params]
            || func.registers.entries[..func.params] != decl.registers.entries[..decl.params]
        {
            return bad("参数寄存器");
        }
        let (mut words, mut sides) = (vec![false; func.registers.words], vec![false; func.registers.sides]);
        for entry in &func.registers.entries {
            let used = match entry {
                Register::Word(index, _) => words.get_mut(*index),
                Register::Side(index) => sides.get_mut(*index),
            };
            match used {
                Some(used) if !*used => *used = true,
                _ => return bad("寄存器编号"),
            }
        }
        if !words.iter().chain(&sides).all(|used| *used) {
            return bad("寄存器编号");
        }
        let len = func.ops.len();
        if len == 0 || func.sites.len() != len || func.labels.len() != len || func.direct.len() != len
            || func.resume_slots.len() != len || func.resume_points.len() != len
            || func.direct.iter().any(Option::is_some) || func.resume_points.iter().any(|point| *point)
            || func.resume_slots.iter().any(|slots| !slots.is_empty())
            || decl.suspendable && !func.suspendable
        {
            return bad("指令表");
        }
        for site in &func.sites {
            if !sites.contains(&(site.node.to_string(), site.ordinal)) {
                return bad("位点不属于本函数及其被内联者");
            }
        }
        let mut entry = false;
        for resume in &func.resume {
            if resume.pc == 0 {
                if resume.point != decl.sites[0] || !resume.slots.is_empty() || !resume.window.is_empty() || resume.result.is_some() {
                    return bad("入口恢复点");
                }
                entry = true;
                continue;
            }
            if resume.pc >= len {
                return bad("恢复位置越界");
            }
            let Some(canonical) = decl.sites.iter().position(|site| *site == resume.point) else {
                return bad("恢复点不是执行形的位点");
            };
            if !decl.resume_points[canonical] {
                return bad("恢复点不是执行形的挂起后继");
            }
            let names: BTreeSet<&String> = resume.slots.iter().map(|carried| &carried.name).collect();
            let expected: BTreeSet<&String> = decl.resume_slots[canonical].iter().collect();
            if names != expected {
                return bad("恢复点的活槽");
            }
            match (&func.ops[resume.pc - 1], &resume.result) {
                (Ins::Yield(target), None) if *target == resume.pc => {}
                (Ins::Invoke { dst, .. }, Some((_, reg))) if dst == reg => {}
                _ => return bad("恢复位置不在挂起指令之后"),
            }
            for carried in resume.slots.iter().chain(&resume.window) {
                let ok = match &carried.shape {
                    None => carried.regs.len() == 1 && func.types.get(carried.regs[0]) == Some(&carried.ty),
                    Some(shape) => shape.width() == carried.regs.len() && carried.regs.iter().all(|reg| *reg < size),
                };
                if !ok {
                    return bad("恢复点的寄存器");
                }
            }
            if resume.window.iter().any(|carried| !decl.names[..decl.params].contains(&carried.name)) {
                return bad("恢复点的参数窗口");
            }
        }
        if !entry {
            return bad("缺入口恢复点");
        }
        for (pc, op) in func.ops.iter().enumerate() {
            let needs = match op {
                Ins::Yield(_) => true,
                Ins::Invoke { target, .. } => self.funcs.get(*target).is_some_and(|callee| callee.suspendable),
                _ => false,
            };
            if needs && !func.resume.iter().any(|resume| resume.pc == pc + 1) {
                return bad("挂起指令之后没有恢复点");
            }
        }
        Ok(())
    }


    /// 优化指令的操作数类别：哪些必须是字寄存器，哪些是旁寄存器，平铺的形状宽度与寄存器数一致。
    fn opt_classes(&self, func: &Function, op: &crate::opt::OptOp) -> Result<(), ()> {
        use crate::opt::{Leaf, OptOp as O, Shape, Step};
        let entry = |reg: Reg| func.registers.entries.get(reg).copied().ok_or(());
        let word = |reg: Reg| match entry(reg)? { Register::Word(..) => Ok(()), _ => Err(()) };
        let side = |reg: Reg| match entry(reg)? { Register::Side(..) => Ok(()), _ => Err(()) };
        let place = |reg: Reg| {
            side(reg)?;
            match func.types.get(reg) { Some(Ty::Inout(_) | Ty::ReadOnly(_)) => Ok(()), _ => Err(()) }
        };
        fn leaves(shape: &Shape, out: &mut Vec<bool>) {
            match shape {
                Shape::Leaf(leaf) => out.push(*leaf == Leaf::Text),
                Shape::Record(fields) => fields.iter().for_each(|(_, shape)| leaves(shape, out)),
                Shape::Sum(_, width) => out.extend(std::iter::repeat_n(false, 1 + width)),
            }
        }
        let flat = |shape: &Shape, regs: &[Reg]| {
            let mut texts = vec![];
            leaves(shape, &mut texts);
            if texts.len() != regs.len() {
                return Err(());
            }
            texts.iter().zip(regs).try_for_each(|(text, reg)| if *text { side(*reg) } else { word(*reg) })
        };
        let step = |step: &Step| match step {
            Step::Index(reg) | Step::Key(reg) | Step::Entry(reg) | Step::CheckedIndex(reg, _) => word(*reg),
            Step::Field(_) | Step::Case(_) => Ok(()),
        };
        match op {
            O::Value(dst, _) => side(*dst),
            O::Clone(dst, src) => { side(*dst)?; side(*src) }
            O::SelectSide(dst, test, yes, no) => { side(*dst)?; word(*test)?; side(*yes)?; side(*no) }
            O::Disjoint(dst, places) => { word(*dst)?; places.iter().try_for_each(|reg| side(*reg)) }
            O::Pack(dst, shape, srcs) => {
                if matches!(entry(*dst)?, Register::Word(..)) && !matches!(**shape, Shape::Leaf(_)) {
                    return Err(());
                }
                flat(shape, srcs)
            }
            O::Unpack(..) | O::Load(..) => {
                let (dsts, shape) = match op {
                    O::Unpack(dsts, shape, _) => (dsts, &**shape),
                    O::Load(dsts, shape, _, _) => (dsts, shape),
                    _ => unreachable!(),
                };
                if let O::Load(_, _, layout, src) = op {
                    place(*src)?;
                    self.cfg.layouts.get(layout).ok_or(())?;
                }
                flat(shape, dsts)
            }
            O::Store(dst, shape, layout, srcs) => { place(*dst)?; self.cfg.layouts.get(layout).ok_or(())?; flat(shape, srcs) }
            O::StorePair(dst, left, right, shape, layout) => {
                place(*dst)?;
                self.cfg.layouts.get(layout).ok_or(())?;
                flat(shape, &[*left, *right])
            }
            O::TextWord(dst, src) => { word(*dst)?; side(*src) }
            O::EntryName(dst, src) | O::TextPayload(dst, src) => { side(*dst)?; word(*src) }
            O::Valid(dst, src) | O::Len(dst, src) | O::LoadWord(dst, src) | O::Tag(dst, _, src) => { word(*dst)?; place(*src) }
            O::CheckPlace(src) => place(*src),
            O::Project(dst, src, projection) => { place(*dst)?; place(*src)?; step(projection) }
            O::HasKey(dst, src, projection) => { word(*dst)?; place(*src)?; step(projection) }
            O::StoreWord(dst, src) => { place(*dst)?; word(*src) }
            O::Component(dst, entity, _) => { place(*dst)?; word(*entity) }
            O::Local(dst, _, layout, activation, _) => { place(*dst)?; word(*activation)?; self.cfg.layouts.get(layout).ok_or(()).map(|_| ()) }
            O::TakeLocal(_, src, layout, activation) => { place(*src)?; word(*activation)?; self.cfg.layouts.get(layout).ok_or(()).map(|_| ()) }
            O::LoadPair(left, right, src, _) => { word(*left)?; word(*right)?; place(*src) }
            O::LoadField(dst, src, _) => { word(*dst)?; place(*src) }
            O::FillCell(layer, index, color) => {
                side(*layer)?;
                word(*index)?;
                color.iter().try_for_each(|reg| word(*reg))
            }
            O::NextEntity(tag, entity, cursor, _) => {
                word(*tag)?;
                word(*entity)?;
                side(*cursor)?;
                match func.types.get(*cursor) { Some(Ty::EntityCursor(_)) => Ok(()), _ => Err(()) }
            }
            O::Start(target, args) => {
                let callee = self.funcs.get(*target).ok_or(())?;
                if args.len() != callee.params || args.iter().any(|(arg, src)| *arg >= callee.params || func.types.get(*src) != Some(&callee.types[*arg])) {
                    return Err(());
                }
                Ok(())
            }
            other => {
                // 其余指令的操作数全是字。
                other.reads().into_iter().chain(other.writes()).try_for_each(word)
            }
        }
    }

    fn flow(&self, func: &Function) -> Result<(), String> {
        use Ins::*;
        let size = func.types.len();
        let end = func.ops.len();
        let mut states = vec![None; end];
        let mut initial = vec![false; size];
        initial[..func.params].fill(true);
        states[0] = Some(initial.clone());
        let mut queue = VecDeque::from([0]);
        // 优化函数的挂起后继：恢复时只有参数和恢复表里列出的寄存器有值。
        for resume in func.resume.iter().filter(|resume| func.optimized && resume.pc != 0) {
            let mut state = initial.clone();
            for reg in resume.slots.iter().chain(&resume.window).flat_map(|carried| &carried.regs) {
                *state.get_mut(*reg).ok_or("恢复表寄存器越界")? = true;
            }
            if let Some((_, reg)) = &resume.result {
                *state.get_mut(*reg).ok_or("恢复表寄存器越界")? = true;
            }
            let entry = states.get_mut(resume.pc).ok_or("恢复位置越界")?;
            *entry = Some(match entry.take() {
                Some(old) => old.iter().zip(state).map(|(left, right)| *left && right).collect(),
                None => state,
            });
            queue.push_back(resume.pc);
        }
        let mut edges = vec![vec![]; end];
        while let Some(pc) = queue.pop_front() {
            let op = &func.ops[pc];
            let before = states[pc].as_ref().unwrap();
            let mut after = before.clone();
            let mut successors = vec![];
            let mut fall = true;
            let bad = || format!("{} {} 字节码操作数不符", func.sites[pc], func.labels[pc]);
            let read = |reg: Reg| {
                if before.get(reg) == Some(&true) {
                    Ok(&func.types[reg])
                } else {
                    Err(format!("{} 槽未初始化或越界", func.sites[pc]))
                }
            };
            let value = |name: &str| Ty::Value(name.into());
            let expect = |reg: Reg, ty: &Ty| if read(reg)? == ty { Ok(()) } else { Err(bad()) };
            let int = |reg: Reg| expect(reg, &value("i32"));
            let index = |reg: Reg| match read(reg)? {
                Ty::Value(ty)
                    if matches!(
                        self.cfg
                            .layouts
                            .get(ty)
                            .and_then(faux_exec::number::Number::of),
                        Some(faux_exec::number::Number::Integer { .. })
                    ) =>
                {
                    Ok(())
                }
                _ => Err(bad()),
            };
            let place = |reg: Reg, write: bool| match read(reg)? {
                Ty::Inout(id) => Ok(id),
                Ty::ReadOnly(id) if !write => Ok(id),
                _ => Err(bad()),
            };
            let mut set = |reg: Reg, ty: Ty| {
                if func.types.get(reg) != Some(&ty) {
                    return Err(bad());
                }
                after[reg] = true;
                Ok(())
            };
            let optional = |reg: Reg, item: &str| {
                let Some(Ty::Value(ty)) = func.types.get(reg) else {
                    return Err(bad());
                };
                if !matches!(self.cfg.layouts.get(ty), Some(Layout::Sum(cases))
                    if cases.len() == 2 && cases.get("some").is_some_and(|key| key == item)
                    && matches!(cases.get("none").and_then(|key| self.cfg.layouts.get(key)),
                        Some(Layout::Record(fields)) if fields.is_empty()))
                {
                    return Err(bad());
                }
                Ok(value(ty))
            };
            let component = |key: &str| self.cfg.components.get(key).ok_or_else(bad);
            match op {
                Int(dst, _) => set(*dst, value("i32"))?,
                Mark | Charge | ChargeNext => (),
                GuardInout(slots, _) => {
                    for &slot in slots {
                        if !matches!(read(slot)?, Ty::Inout(_)) {
                            return Err(bad());
                        }
                    }
                }
                Builtin(dst, builtin, args, _) => {
                    use faux_exec::{ir::Builtin::*, number::Number};
                    let shape = |reg| {
                        let Ty::Value(ty) = read(reg)? else {
                            return Err(bad());
                        };
                        self.cfg.layouts.get(ty).ok_or_else(bad)
                    };
                    let kind = |reg, layout| {
                        if *shape(reg)? == layout {
                            Ok(())
                        } else {
                            Err(bad())
                        }
                    };
                    let destination = || {
                        let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                            return Err(bad());
                        };
                        Ok(ty)
                    };
                    let array = |reg, writable| {
                        let Some(Layout::Array(ty)) = self.cfg.layouts.get(place(reg, writable)?)
                        else {
                            return Err(bad());
                        };
                        Ok(ty)
                    };
                    let unit = || {
                        if !matches!(self.cfg.layouts.get("unit"), Some(Layout::Record(fields)) if fields.is_empty())
                        {
                            return Err(bad());
                        }
                        Ok(value("unit"))
                    };
                    let text = || {
                        if self.cfg.layouts.get("text") != Some(&Layout::Text) {
                            return Err(bad());
                        }
                        Ok(value("text"))
                    };
                    let ty = match (builtin, args.as_slice()) {
                        (Print, [src]) => {
                            kind(*src, Layout::Text)?;
                            unit()?
                        }
                        (WriteSave, [ticket, slot, snapshot]) => {
                            kind(*ticket, Layout::SaveTicket)?;
                            kind(*slot, Layout::Text)?;
                            kind(*snapshot, Layout::Snapshot)?;
                            unit()?
                        }
                        (PanelText, [panel, src]) => {
                            kind(*panel, Layout::Text)?;
                            kind(*src, Layout::Text)?;
                            unit()?
                        }
                        (FillCell, [label, index, src]) => {
                            kind(*label, Layout::Text)?;
                            kind(
                                *index,
                                Layout::Number(Number::integer(
                                    32,
                                    false,
                                    faux_exec::number::Overflow::Check,
                                )),
                            )?;
                            let Layout::Record(fields) = shape(*src)? else {
                                return Err(bad());
                            };
                            if fields.len() != 3
                                || ["0", "1", "2"]
                                    .iter()
                                    .any(|key| fields.get(*key).is_none_or(|ty| ty != "f64"))
                                || self.cfg.layouts.get("f64") != Some(&Layout::Number(Number::F64))
                            {
                                return Err(bad());
                            }
                            unit()?
                        }
                        (Abs | Floor | SinTurns | CosTurns, [src]) => {
                            let number = Number::of(shape(*src)?).ok_or_else(bad)?;
                            if *builtin != Abs && number != Number::Fix {
                                return Err(bad());
                            }
                            read(*src)?.clone()
                        }
                        (Min | Max, [left, right]) | (Clamp, [left, right, _]) => {
                            Number::of(shape(*left)?).ok_or_else(bad)?;
                            let ty = read(*left)?;
                            expect(*right, ty)?;
                            if *builtin == Clamp {
                                expect(args[2], ty)?;
                            }
                            ty.clone()
                        }
                        (Format, [src, digits]) => {
                            let shape = shape(*src)?;
                            if Number::of(shape).is_none()
                                && !matches!(shape, Layout::Text | Layout::Bool)
                            {
                                return Err(bad());
                            }
                            int(*digits)?;
                            text()?
                        }
                        (TextLength, [src]) => {
                            kind(*src, Layout::Text)?;
                            value("i32")
                        }
                        (TextTake | TextDrop, [src, count]) => {
                            kind(*src, Layout::Text)?;
                            int(*count)?;
                            text()?
                        }
                        (TextContains, [src, part]) => {
                            kind(*src, Layout::Text)?;
                            kind(*part, Layout::Text)?;
                            value("bool")
                        }
                        (TextConcat, [left, right]) => {
                            kind(*left, Layout::Text)?;
                            kind(*right, Layout::Text)?;
                            text()?
                        }
                        (BitAnd | BitOr | BitXor, [left, right]) => {
                            if !matches!(Number::of(shape(*left)?), Some(Number::Integer { .. })) {
                                return Err(bad());
                            }
                            let ty = read(*left)?;
                            expect(*right, ty)?;
                            ty.clone()
                        }
                        (FixBits | FixFromBits, [src]) => {
                            let bits = Number::integer(64, true, faux_exec::number::Overflow::Check);
                            let (from, to) = if *builtin == FixBits {
                                (Number::Fix, bits)
                            } else {
                                (bits, Number::Fix)
                            };
                            let ty = destination()?;
                            if Number::of(shape(*src)?) != Some(from)
                                || self.cfg.layouts.get(ty).and_then(Number::of) != Some(to)
                            {
                                return Err(bad());
                            }
                            value(ty)
                        }
                        (TextCodes, [src]) => {
                            kind(*src, Layout::Text)?;
                            let ty = destination()?;
                            if !matches!(self.cfg.layouts.get(ty), Some(Layout::Array(item))
                                if self.cfg.layouts.get(item) == Some(&Layout::I32))
                            {
                                return Err(bad());
                            }
                            value(ty)
                        }
                        (TextFromCodes, [src]) => {
                            if !matches!(shape(*src)?, Layout::Array(item)
                                if self.cfg.layouts.get(item) == Some(&Layout::I32))
                            {
                                return Err(bad());
                            }
                            text()?
                        }
                        (EntryName, [src]) => {
                            if !matches!(shape(*src)?, Layout::RegistryId(_)) {
                                return Err(bad());
                            }
                            text()?
                        }
                        (SaveSlot | IssueTicket, [src]) => {
                            kind(*src, Layout::Text)?;
                            let ty = destination()?;
                            let layout = if *builtin == IssueTicket {
                                Layout::SaveTicket
                            } else {
                                Layout::Text
                            };
                            if self.cfg.layouts.get(ty) != Some(&layout) {
                                return Err(bad());
                            }
                            value(ty)
                        }
                        (ArrayLength, [src]) => {
                            array(*src, false)?;
                            value("i32")
                        }
                        (ArrayFirst | ArrayPop, [src]) => {
                            optional(*dst, array(*src, *builtin == ArrayPop)?)?
                        }
                        (ArrayContains, [src, item]) => {
                            expect(*item, &value(array(*src, false)?))?;
                            value("bool")
                        }
                        (ArrayClear, [src]) => {
                            array(*src, true)?;
                            unit()?
                        }
                        (ArrayPush, [src, item]) => {
                            expect(*item, &value(array(*src, true)?))?;
                            unit()?
                        }
                        (MapRemove, [src, key]) => {
                            let item =
                                match self.cfg.layouts.get(place(*src, true)?).ok_or_else(bad)? {
                                    Layout::Map(ty, item) => {
                                        expect(*key, &value(ty))?;
                                        item
                                    }
                                    _ => return Err(bad()),
                                };
                            optional(*dst, item)?
                        }
                        (MapKeys, [map]) => {
                            let Some(Layout::Map(key, _)) = self.cfg.layouts.get(place(*map, false)?) else { return Err(bad()) };
                            let ty = destination()?;
                            if !matches!(self.cfg.layouts.get(ty), Some(Layout::Array(item)) if item == key) { return Err(bad()); }
                            value(ty)
                        }
                        (MapLength, [map]) => {
                            match self.cfg.layouts.get(place(*map, false)?).ok_or_else(bad)? {
                                Layout::Map(..) => value("i32"),
                                _ => return Err(bad()),
                            }
                        }
                        (ColorRgb | ColorMix, [first, second, ratio]) => {
                            let ty = destination()?;
                            let Some(Layout::Record(fields)) = self.cfg.layouts.get(ty) else {
                                return Err(bad());
                            };
                            if fields.len() != 3
                                || ["0", "1", "2"]
                                    .iter()
                                    .any(|key| fields.get(*key).is_none_or(|ty| ty != "f64"))
                                || self.cfg.layouts.get("f64") != Some(&Layout::Number(Number::F64))
                            {
                                return Err(bad());
                            }
                            kind(*ratio, Layout::Number(Number::F32))?;
                            if *builtin == ColorRgb {
                                kind(*first, Layout::Number(Number::F32))?;
                                kind(*second, Layout::Number(Number::F32))?;
                            } else {
                                expect(*first, &value(ty))?;
                                expect(*second, &value(ty))?;
                            }
                            value(ty)
                        }
                        _ => return Err(bad()),
                    };
                    set(*dst, ty)?;
                    if *builtin == WriteSave {
                        after[args[0]] = false;
                    }
                }
                ExternCall(dst, name, args, _) => {
                    if name.is_empty() {
                        return Err(bad());
                    }
                    for &arg in args {
                        let Ty::Value(ty) = read(arg)? else {
                            return Err(bad());
                        };
                        if self.cfg.layouts.get(ty) == Some(&Layout::SaveTicket) {
                            return Err(bad());
                        }
                    }
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    set(*dst, value(ty))?;
                }
                Todo => fall = false,
                Snapshot(dst) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    if self.cfg.layouts.get(ty) != Some(&Layout::Snapshot) {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?;
                }
                PackSum(dst, tag, src) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    let Some(Layout::Sum(arms)) = self.cfg.layouts.get(ty) else {
                        return Err(bad());
                    };
                    expect(*src, &value(arms.get(tag).ok_or_else(bad)?))?;
                    set(*dst, value(ty))?;
                }
                IsCase(dst, src, tag) => {
                    let Ty::Value(ty) = read(*src)? else {
                        return Err(bad());
                    };
                    if !matches!(self.cfg.layouts.get(ty), Some(Layout::Sum(arms)) if arms.contains_key(tag))
                    {
                        return Err(bad());
                    }
                    set(*dst, value("bool"))?;
                }
                Add64(dst, left, right) => {
                    expect(*left, &value("i64"))?;
                    expect(*right, &value("i64"))?;
                    set(*dst, value("i64"))?;
                }
                Adjust(dst, src, coefficients) => {
                    let Ty::Value(ty) = read(*src)? else {
                        return Err(bad());
                    };
                    use faux_exec::number::{Coefficient, Number};
                    let number = Number::of(self.cfg.layouts.get(ty).ok_or_else(bad)?).ok_or_else(bad)?;
                    if coefficients[..2].iter().any(Option::is_none)
                        || coefficients.iter().flatten().any(|text| match number {
                            Number::Integer { .. } => text.parse::<num_bigint::BigInt>().is_err(),
                            _ => text.parse::<Coefficient>().is_err(),
                        })
                    {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?;
                }
                Arithmetic32(dst, _, left, right) => {
                    int(*left)?;
                    int(*right)?;
                    set(*dst, value("i32"))?;
                }
                Equal(dst, left, right, _) => {
                    let Ty::Value(ty) = read(*left)? else {
                        return Err(bad());
                    };
                    expect(*right, &value(ty))?;
                    set(*dst, value("bool"))?;
                }
                Numeric(dst, kind, left, right) => {
                    use faux_exec::number::Number;
                    let Ty::Value(ty) = read(*left)? else {
                        return Err(bad());
                    };
                    let number =
                        Number::of(self.cfg.layouts.get(ty).ok_or_else(bad)?).ok_or_else(bad)?;
                    if kind.shift() {
                        let Ty::Value(rhs) = read(*right)? else {
                            return Err(bad());
                        };
                        if !matches!(number, Number::Integer { .. })
                            || !matches!(
                                Number::of(self.cfg.layouts.get(rhs).ok_or_else(bad)?),
                                Some(Number::Integer { .. })
                            )
                        {
                            return Err(bad());
                        }
                    } else {
                        expect(*right, &value(ty))?;
                    }
                    set(*dst, value(if kind.comparison() { "bool" } else { ty }))?;
                }
                Convert(dst, src) => {
                    let (Ty::Value(from), Some(Ty::Value(to))) =
                        (read(*src)?, func.types.get(*dst))
                    else {
                        return Err(bad());
                    };
                    for ty in [from, to] {
                        faux_exec::number::Number::of(self.cfg.layouts.get(ty).ok_or_else(bad)?)
                            .ok_or_else(bad)?;
                    }
                    set(*dst, value(to))?;
                }
                Add(dst, left, right) | Less(dst, left, right) => {
                    int(*left)?;
                    int(*right)?;
                    set(
                        *dst,
                        value(if matches!(op, Less(..)) {
                            "bool"
                        } else {
                            "i32"
                        }),
                    )?
                }
                MulImm(dst, src, _) | RemImm(dst, src, _) => {
                    if matches!(op,RemImm(_,_,num) if *num<=0) {
                        return Err(bad());
                    }
                    int(*src)?;
                    set(*dst, value("i32"))?
                }
                Fixed(kind, dst, left, right) => {
                    use crate::code::Fixed as F;
                    let input = value(if matches!(kind, F::FromInt) {
                        "i32"
                    } else {
                        "Q32.32"
                    });
                    expect(*left, &input)?;
                    expect(*right, &input)?;
                    set(
                        *dst,
                        value(if matches!(kind, F::ToInt) {
                            "i32"
                        } else {
                            "Q32.32"
                        }),
                    )?
                }
                Copy(dst, src) | Move(dst, src) => {
                    let ty = read(*src)?;
                    if matches!(ty, Ty::Cursor(_)) {
                        return Err(bad());
                    }
                    set(*dst, ty.clone())?;
                    if matches!(op, Move(..)) {
                        if dst == src {
                            return Err(bad());
                        }
                        after[*src] = false
                    }
                }
                Local(dst, src) | ReadOnlyLocal(dst, src) => {
                    let Ty::Value(ty) = read(*src)? else {
                        return Err(bad());
                    };
                    set(
                        *dst,
                        if matches!(op, Local(..)) {
                            Ty::Inout(ty.clone())
                        } else {
                            Ty::ReadOnly(ty.clone())
                        },
                    )?;
                    if self.cfg.layouts.get(ty) == Some(&Layout::SaveTicket) {
                        after[*src] = false;
                    }
                }
                BorrowRead(dst, src) => {
                    let ty = place(*src, false)?;
                    if self.cfg.layouts.get(ty) == Some(&Layout::SaveTicket) {
                        return Err(bad());
                    }
                    set(*dst, Ty::ReadOnly(ty.clone()))?;
                }
                IntegerRepr(dst, src) => {
                    use faux_exec::number::{Number, Overflow};
                    let from = place(*src, false)?;
                    let Some(Ty::ReadOnly(to)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    let Some(Number::Integer {
                        bits,
                        signed,
                        overflow,
                    }) = Number::of(self.cfg.layouts.get(from).ok_or_else(bad)?)
                    else {
                        return Err(bad());
                    };
                    if overflow == Overflow::Check
                        || Number::of(self.cfg.layouts.get(to).ok_or_else(bad)?)
                            != Some(Number::integer(bits, signed, Overflow::Check))
                    {
                        return Err(bad());
                    }
                    set(*dst, Ty::ReadOnly(to.clone()))?;
                }
                Resource(dst, key) => set(
                    *dst,
                    Ty::Inout(self.cfg.resources.get(key).ok_or_else(bad)?.0.clone()),
                )?,
                Component(dst, _, key) => set(
                    *dst,
                    Ty::Inout(self.cfg.components.get(key).ok_or_else(bad)?.clone()),
                )?,
                Field(dst, src, _) | Case(dst, src, _) | Index(dst, src, _) | Key(dst, src, _) | KeyPlace(dst, src, _) => {
                    let shape = self.cfg.layouts.get(place(*src, false)?).ok_or_else(bad)?;
                    let item = match (op, shape) {
                        (Field(_, _, key), Layout::Record(fields)) => fields.get(key).ok_or_else(bad)?,
                        (Case(_, _, key), Layout::Sum(arms)) => arms.get(key).ok_or_else(bad)?,
                        (Index(_, _, key), Layout::Array(item) | Layout::FixedArray(item, _)) => {
                            index(*key)?;
                            item
                        }
                        (Key(_, _, key) | KeyPlace(_, _, key), Layout::Map(key_ty, item)) => {
                            expect(*key, &value(key_ty))?;
                            item
                        }
                        _ => return Err(bad()),
                    };
                    set(
                        *dst,
                        if matches!(read(*src)?, Ty::Inout(_)) {
                            Ty::Inout(item.clone())
                        } else {
                            Ty::ReadOnly(item.clone())
                        },
                    )?
                }
                ProbePlace(dst, src, projection, end) => {
                    let base = place(*src, false)?;
                    let shape = self.cfg.layouts.get(base).ok_or_else(bad)?;
                    let item = match (projection, shape) {
                        (Project::Identity, _) => base,
                        (Project::Field(key), Layout::Record(fields)) => fields.get(key).ok_or_else(bad)?,
                        (Project::Case(key), Layout::Sum(arms)) => arms.get(key).ok_or_else(bad)?,
                        (
                            Project::Index(key),
                            Layout::Array(item) | Layout::FixedArray(item, _),
                        ) => {
                            index(*key)?;
                            item
                        }
                        (Project::Key(key), Layout::Map(key_ty, item)) => {
                            expect(*key, &value(key_ty))?;
                            item
                        }
                        _ => return Err(bad()),
                    };
                    let ty = match func.types.get(*dst) {
                        Some(Ty::ReadOnly(_)) => Ty::ReadOnly(item.clone()),
                        Some(Ty::Inout(_)) if matches!(read(*src)?, Ty::Inout(_)) => {
                            Ty::Inout(item.clone())
                        }
                        _ => return Err(bad()),
                    };
                    successors.push((*end, before.clone()));
                    set(*dst, ty)?;
                }
                Read(dst, src) | TryRead(dst, src) => {
                    let ty = place(*src, false)?;
                    set(
                        *dst,
                        if matches!(op, Read(..)) {
                            value(ty)
                        } else {
                            Ty::Maybe(ty.clone())
                        },
                    )?
                }
                Write(dst, src) => expect(*src, &value(place(*dst, true)?))?,
                Put(dst, key, src) | Insert(dst, key, src) => {
                    let item = match (op, self.cfg.layouts.get(place(*dst, true)?)) {
                        (Insert(..), Some(Layout::Array(item))) => {
                            int(*key)?;
                            item
                        }
                        (Put(..), Some(Layout::Map(key_ty, item))) => {
                            expect(*key, &value(key_ty))?;
                            item
                        }
                        _ => return Err(bad()),
                    };
                    expect(*src, &value(item))?
                }
                Remove(dst, key) | Erase(dst, key) => {
                    match (op, self.cfg.layouts.get(place(*dst, true)?)) {
                        (Erase(..), Some(Layout::Array(_))) => int(*key)?,
                        (Remove(..), Some(Layout::Map(key_ty, _))) => {
                            expect(*key, &value(key_ty))?
                        }
                        _ => return Err(bad()),
                    }
                }
                Sort(dst) | Clear(dst) => {
                    if !matches!(self.cfg.layouts.get(place(*dst,true)?),Some(Layout::Array(item)) if matches!(op,Clear(_))||item=="i32")
                    {
                        return Err(bad());
                    }
                }
                Install(_, key, src) | Spawn(key, src) => {
                    expect(*src, &value(self.cfg.components.get(key).ok_or_else(bad)?))?
                }
                Detach(_, key) => {
                    self.cfg.components.get(key).ok_or_else(bad)?;
                }
                DestroyRow(src) => {
                    place(*src, true)?;
                }
                Queue(target, args, delay) => {
                    let callee = self.funcs.get(*target).ok_or_else(bad)?;
                    if args.len() != callee.params {
                        return Err(bad());
                    }
                    let mut seen = BTreeSet::new();
                    for (param, src) in args {
                        if *param >= callee.params || !seen.insert(param) {
                            return Err(bad());
                        }
                        let ty = &callee.types[*param];
                        let Ty::Value(layout) = ty else {
                            return Err(bad());
                        };
                        if self.cfg.layouts.get(layout) == Some(&Layout::SaveTicket) {
                            return Err(bad());
                        }
                        expect(*src, ty)?;
                    }
                    if let Some(delay) = delay {
                        int(*delay)?;
                    }
                }
                TakeLocal(dst, src) => {
                    let ty = place(*src, true)?;
                    if !func
                        .ops
                        .iter()
                        .any(|op| matches!(op, Local(reg, _) if reg == src))
                    {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?;
                    after[*src] = false;
                }
                ProbeIndex(dst, src, key) => {
                    let item = match self.cfg.layouts.get(place(*src, false)?).ok_or_else(bad)? {
                        Layout::Array(item) | Layout::FixedArray(item, _) => {
                            index(*key)?;
                            item
                        }
                        Layout::Map(ty, item) => {
                            expect(*key, &value(ty))?;
                            item
                        }
                        _ => return Err(bad()),
                    };
                    set(*dst, optional(*dst, item)?)?;
                }
                OpenArray(dst, src, writable) => {
                    let Some(Layout::Array(item) | Layout::FixedArray(item, _)) =
                        self.cfg.layouts.get(place(*src, *writable)?)
                    else {
                        return Err(bad());
                    };
                    set(*dst, Ty::ArrayCursor(item.clone(), *writable))?;
                }
                AdvanceArray(cursor, dst, target) => {
                    let Ty::ArrayCursor(item, writable) = read(*cursor)? else {
                        return Err(bad());
                    };
                    set(
                        *dst,
                        if *writable {
                            Ty::Inout(item.clone())
                        } else {
                            Ty::ReadOnly(item.clone())
                        },
                    )?;
                    successors.push((*target, before.clone()));
                }
                OpenFrozen(dst, ty, rows) => {
                    if !self.cfg.layouts.contains_key(ty)
                        || !rows.iter().all(|row| fits(row, ty, &self.cfg.layouts))
                    {
                        return Err(bad());
                    }
                    set(*dst, Ty::FrozenCursor(ty.clone()))?;
                }
                AdvanceFrozen(cursor, dst, target) => {
                    let Ty::FrozenCursor(item) = read(*cursor)? else {
                        return Err(bad());
                    };
                    if let Some(dst) = dst {
                        set(*dst, value(item))?;
                    }
                    successors.push((*target, before.clone()));
                }
                OpenInputs(dst, ty) => {
                    if !self.cfg.layouts.contains_key(ty) {
                        return Err(bad());
                    }
                    set(*dst, Ty::InputCursor(ty.clone()))?;
                }
                AdvanceInput(cursor, dst, target) => {
                    let Ty::InputCursor(item) = read(*cursor)? else {
                        return Err(bad());
                    };
                    if let Some(dst) = dst {
                        set(*dst, value(item))?;
                    }
                    successors.push((*target, before.clone()));
                }
                Emit(ty, src) => {
                    if !matches!(self.cfg.layouts.get(ty), Some(Layout::Record(_))) {
                        return Err(bad());
                    }
                    expect(*src, &value(ty))?;
                }
                Events(dst, ty) => {
                    if !matches!(self.cfg.layouts.get(ty), Some(Layout::Record(_))) {
                        return Err(bad());
                    }
                    let Some(Ty::Value(array)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    if self.cfg.layouts.get(array) != Some(&Layout::Array(ty.clone())) {
                        return Err(bad());
                    }
                    set(*dst, value(array))?;
                }
                RegistryLookup(dst, key, rows) => {
                    let (Ty::Value(key), Some(Ty::Value(item))) =
                        (read(*key)?, func.types.get(*dst))
                    else {
                        return Err(bad());
                    };
                    let Some(Layout::RegistryId(entries)) = self.cfg.layouts.get(key) else {
                        return Err(bad());
                    };
                    if rows.len() != entries.len()
                        || !entries.iter().all(|key| {
                            rows.get(key)
                                .is_some_and(|row| fits(row, item, &self.cfg.layouts))
                        })
                    {
                        return Err(bad());
                    }
                    set(*dst, value(item))?;
                }
                SpawnEntity(dst) => {
                    if self.cfg.layouts.get("entity") != Some(&Layout::Entity) {
                        return Err(bad());
                    }
                    set(*dst, value("entity"))?;
                }
                DestroyEntity(src) => expect(*src, &value("entity"))?,
                Attach(entity, key, src) => {
                    expect(*entity, &value("entity"))?;
                    expect(*src, &value(component(key)?))?;
                }
                DetachEntity(src, key) => {
                    expect(*src, &value("entity"))?;
                    component(key)?;
                }
                EntityComponent(dst, src, key, writable, target) => {
                    expect(*src, &value("entity"))?;
                    let ty = component(key)?.clone();
                    set(
                        *dst,
                        if *writable {
                            Ty::Inout(ty)
                        } else {
                            Ty::ReadOnly(ty)
                        },
                    )?;
                    if let Some(target) = target {
                        successors.push((*target, before.clone()));
                    }
                }
                ProbeComponent(dst, src, key) => {
                    expect(*src, &value("entity"))?;
                    set(*dst, optional(*dst, component(key)?)?)?;
                }
                OpenEntities(dst, keys) => {
                    for key in keys {
                        component(key)?;
                    }
                    set(*dst, Ty::EntityCursor(keys.clone()))?;
                }
                AdvanceEntity(dst, src) => {
                    if !matches!(read(*src)?, Ty::EntityCursor(_)) {
                        return Err(bad());
                    }
                    let ty = optional(*dst, "entity")?;
                    if ty != value("optional<entity>") {
                        return Err(bad());
                    }
                    set(*dst, ty)?;
                }
                OpenQuery(dst, terms, pairs) => {
                    for (key, _) in terms {
                        component(key)?;
                    }
                    set(*dst, Ty::QueryCursor(terms.clone(), *pairs))?;
                }
                AdvanceQuery(src, bindings, target) => {
                    let Ty::QueryCursor(terms, pairs) = read(*src)? else {
                        return Err(bad());
                    };
                    let mut row = vec![value("entity")];
                    for (key, access) in terms {
                        let ty = component(key)?;
                        row.push(match access {
                            QueryAccess::Read => Ty::ReadOnly(ty.clone()),
                            QueryAccess::Write => Ty::Inout(ty.clone()),
                            QueryAccess::Optional => value(&format!("optional<{ty}>")),
                            QueryAccess::Without => continue,
                        });
                    }
                    if bindings.len() != row.len() * (1 + usize::from(*pairs)) {
                        return Err(bad());
                    }
                    for (binding, ty) in bindings.iter().zip(row.iter().cycle()) {
                        if let Some(dst) = binding {
                            set(*dst, ty.clone())?;
                        }
                    }
                    successors.push((*target, before.clone()));
                }
                Open(dst, key) => {
                    self.cfg.components.get(key).ok_or_else(bad)?;
                    set(*dst, Ty::Cursor(key.clone()))?
                }
                Row(dst, cur, target) => {
                    let Ty::Cursor(key) = read(*cur)? else {
                        return Err(bad());
                    };
                    set(*dst, Ty::Inout(self.cfg.components[key].clone()))?;
                    successors.push((*target, before.clone()))
                }
                Enter {
                    dst, target, args, ..
                }
                | Start { dst, target, args } => {
                    let callee = self.funcs.get(*target).ok_or_else(bad)?;
                    let layer = matches!(op, Enter { layer: true, .. });
                    if layer && func.lower != Some(*target) || !layer && args.len() != callee.params
                    {
                        return Err(bad());
                    }
                    let mut seen = BTreeSet::new();
                    for (arg, src) in args {
                        if *arg >= callee.params || !seen.insert(arg) {
                            return Err(bad());
                        }
                        expect(*src, &callee.types[*arg])?
                    }
                    if matches!(op, Start { .. })
                        && callee.types[..callee.params]
                            .iter()
                            .any(|ty| !matches!(ty, Ty::Value(_)))
                    {
                        return Err(bad());
                    }
                    set(*dst, value(&callee.result))?
                }
                Literal(dst, literal) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    if !self
                        .cfg
                        .resources
                        .values()
                        .any(|(id, init)| id == ty && init == literal)
                    {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?
                }
                Const(dst, constant) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    if !faux_exec::check::fits(constant, ty, &self.cfg.layouts) {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?
                }
                Record(dst, args) => {
                    let Some(Ty::Value(ty)) = func.types.get(*dst) else {
                        return Err(bad());
                    };
                    let Some(Layout::Record(fields)) = self.cfg.layouts.get(ty) else {
                        return Err(bad());
                    };
                    let mut seen = BTreeSet::new();
                    for (key, src) in args {
                        if !seen.insert(key) {
                            return Err(bad());
                        }
                        expect(*src, &value(fields.get(key).ok_or_else(bad)?))?
                    }
                    if seen.len() != fields.len() {
                        return Err(bad());
                    }
                    set(*dst, value(ty))?
                }
                Yield(target) => {
                    if *target != pc + 1 {
                        return Err(bad());
                    }
                }
                Opt(_) | Invoke { .. } if !func.optimized => return Err("执行形降级里出现优化指令".into()),
                Opt(op) => {
                    for reg in op.reads() {
                        read(reg)?;
                    }
                    self.opt_classes(func, op).map_err(|_| bad())?;
                    for reg in op.writes() {
                        if reg >= size {
                            return Err(bad());
                        }
                        after[reg] = true;
                    }
                    let mut op = op.clone();
                    let targets: Vec<usize> = op.targets_mut().into_iter().map(|target| *target).collect();
                    if !targets.is_empty() {
                        fall = false;
                        successors.extend(targets.into_iter().map(|target| (target, after.clone())));
                    }
                }
                Invoke { dst, target, layer, args } => {
                    let callee = self.funcs.get(*target).ok_or_else(bad)?;
                    // 展开了中间几层后，进入的是本函数下层链上更下面的某一层。
                    let mut lowers = std::iter::successors(func.lower, |index| self.funcs.get(*index).and_then(|func| func.lower));
                    if *layer && !lowers.any(|lower| lower == *target) || args.len() != callee.params {
                        return Err(bad());
                    }
                    let mut seen = BTreeSet::new();
                    for (arg, src) in args {
                        if *arg >= callee.params || !seen.insert(arg) {
                            return Err(bad());
                        }
                        expect(*src, &callee.types[*arg])?
                    }
                    set(*dst, value(&callee.result))?
                }
                Return(src) => {
                    expect(*src, &value(&func.result))?;
                    fall = false
                }
                Jump(target) | Back(target) => {
                    fall = false;
                    successors.push((*target, before.clone()))
                }
                Branch(test, yes, no) => {
                    expect(*test, &value("bool"))?;
                    fall = false;
                    successors.extend([(*yes, before.clone()), (*no, before.clone())])
                }
            }
            if fall {
                successors.push((pc + 1, after))
            }
            edges[pc].clear();
            for (target, state) in successors {
                let entry = states.get_mut(target).ok_or("后继越界")?;
                edges[pc].push(target);
                let merged = if let Some(old) = entry {
                    old.iter()
                        .zip(state)
                        .map(|(left, right)| *left && right)
                        .collect()
                } else {
                    state
                };
                if entry.as_ref() != Some(&merged) {
                    *entry = Some(merged);
                    queue.push_back(target)
                }
            }
        }
        // 优化代码里故障之后的落脚跳转等可以不可达，它们不会执行；执行形降级不允许。
        if !func.optimized && states.iter().any(Option::is_none) {
            return Err("不可达指令".into());
        }
        // 每个环都要经过计费：执行形里是回边，优化代码里是显式的计费指令。
        let charging = |op: &Ins| matches!(op, Back(_) | Opt(crate::opt::OptOp::Charge(_) | crate::opt::OptOp::ChargeJump(..)));
        let mut degree = vec![0usize; end];
        for (pc, targets) in edges.iter().enumerate() {
            if !charging(&func.ops[pc]) {
                for target in targets {
                    degree[*target] += 1
                }
            }
        }
        let mut ready: Vec<_> = (0..end).filter(|pc| degree[*pc] == 0).collect();
        let mut visited = 0;
        while let Some(pc) = ready.pop() {
            visited += 1;
            if !charging(&func.ops[pc]) {
                for target in &edges[pc] {
                    degree[*target] -= 1;
                    if degree[*target] == 0 {
                        ready.push(*target)
                    }
                }
            }
        }
        if visited != end {
            return Err("循环绕过计费".into());
        }
        if func.optimized {
            return Ok(());
        }
        let mut planned = func.clone();
        planned.direct.fill(None);
        if !self
            .funcs
            .iter()
            .any(|region| region.ops.iter().any(|op| matches!(op, Yield(_))))
        {
            crate::code::plan_direct(&mut planned, &self.cfg)
        }
        if planned.direct != func.direct {
            return Err("偏移或不逃逸证明不符".into());
        }
        Ok(())
    }
}
