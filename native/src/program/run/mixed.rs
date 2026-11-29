use super::*;
use faux_exec::abi::{Binding, Domain, EntryKind, SessionPlan};
use faux_vm::{
    Code, Failure, MixedArgument, MixedEntry, MixedNative, MixedNativeContext, MixedNativeOutcome,
    MixedNativeResult, MixedSession, MixedVmOutcome,
};
use std::{cell::OnceCell, rc::Rc};

/// 把读表镜像接到快速 VM 的冻结模拟调用表。不安装根、任务或表现域的调度器。
pub struct MixedTable<'a> {
    pub program: &'a Program,
    pub image: &'a Image,
    pub library: Rc<Library>,
    pub sites: Rc<[Site]>,
}

enum Operand {
    Word(Layout),
    Composite(String),
    Place,
}

impl Operand {
    fn link(program: &Program, ty: &Ty) -> Result<Self, String> {
        match ty {
            Ty::Value(id)
                if matches!(
                    program.config.layouts[id],
                    Layout::I32
                        | Layout::I64
                        | Layout::Number(_)
                        | Layout::Bool
                        | Layout::Entity
                        | Layout::RegistryId(_)
                ) =>
            {
                Ok(Self::Word(program.config.layouts[id].clone()))
            }
            Ty::Value(id)
                if supported(&program.config.layouts, id, &mut BTreeSet::new())
                    && !matches!(program.config.layouts[id], Layout::Snapshot) =>
            {
                Ok(Self::Composite(id.clone()))
            }
            Ty::Inout(_) | Ty::ReadOnly(_) => Ok(Self::Place),
            _ => Err(format!("混合字槽桥不支持参数 {ty:?}")),
        }
    }

    fn decode(&self, word: u64, call: &Call<'_, '_, '_>) -> MixedArgument {
        match self {
            Self::Word(Layout::RegistryId(_)) => MixedArgument::Value(json!(
                call.context
                    .runtime_ids()
                    .entries
                    .identity(word as u32)
                    .unwrap()
            )),
            Self::Word(layout) => MixedArgument::Value(decode_word(layout, word)),
            Self::Composite(layout) => {
                MixedArgument::Value(call.codec().decode(layout, &call.values[word as usize]))
            }
            Self::Place => MixedArgument::Place(call.places[word as usize].clone()),
        }
    }
}

fn encode_word(layout: &Layout, value: &Value) -> u64 {
    if *layout == Layout::Bool {
        return value.as_bool().unwrap().into();
    }
    let word = value
        .as_u64()
        .unwrap_or_else(|| value.as_i64().unwrap() as u64);
    match numeric(layout) {
        Some(Num::Int(bits, ..)) => word & (u64::MAX >> (64 - bits)),
        _ => word,
    }
}

fn decode_word(layout: &Layout, word: u64) -> Value {
    if *layout == Layout::Bool {
        return json!(word != 0);
    }
    match numeric(layout) {
        Some(Num::Int(bits, true, _)) => json!(((word << (64 - bits)) as i64) >> (64 - bits)),
        Some(Num::Fix) => json!(word as i64),
        _ => json!(word),
    }
}

enum StepPlan {
    Inline,
    Constant(u64),
    Resource(u32),
    EntityComponent(String),
    Field {
        id: u32,
        result: Option<Operand>,
    },
    Case(u32),
    Index(Layout),
    Key(MapKey),
    RegistryLookup {
        rows: BTreeMap<rt::Id, rt::Value>,
        result: Operand,
    },
    Local {
        layout: String,
        input: Operand,
    },
    PackRecord(Vec<(u32, Operand)>),
    Read(Operand),
    Write(Operand),
    Edit(ContainerEdit),
    Call {
        name: String,
        args: Vec<Operand>,
        result: Operand,
        next: bool,
    },
}

enum ContainerEdit {
    Put(MapKey, Operand),
    Remove(MapKey),
    Insert(Layout, Operand),
    Erase(Layout),
    Sort,
    Clear,
}

enum MapKey {
    Int,
    Registry,
}

impl MapKey {
    fn link(layout: Layout) -> Result<Self, String> {
        match layout {
            Layout::I32 => Ok(Self::Int),
            Layout::RegistryId(_) => Ok(Self::Registry),
            _ => Err(format!("混合桥不支持映射键布局：{layout:?}")),
        }
    }

    fn decode(&self, word: u64) -> rt::Key {
        match self {
            Self::Int => rt::Key::Int(word as i32),
            Self::Registry => rt::Key::registry(word as u32),
        }
    }
}

fn index(layout: &Layout, word: u64) -> Option<i32> {
    decode_word(layout, word)
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
}

struct Linked {
    entry: Entry,
    params: Vec<Operand>,
    result: Operand,
    layouts: Rc<Names<Layout>>,
    steps: Vec<StepPlan>,
    callees: OnceCell<Vec<Option<MixedEntry>>>,
    fields: OnceCell<Rc<RegionFields>>,
    sites: Rc<[Site]>,
    _library: Rc<Library>,
}

type FieldPath = (rt::Id, Vec<rt::Id>);

struct RegionFields {
    spans: BTreeMap<FieldPath, rt::FieldSpan>,
    load: rt::RegionEntry,
    store: rt::RegionEntry,
    pairs: super::super::region::PairFields,
}

impl RegionFields {
    fn link(
        program: &Program,
        session: &MixedSession<'_>,
        library: &Library,
    ) -> Result<Self, String> {
        fn flat(layout: &str, layouts: &Names<Layout>) -> bool {
            match &layouts[layout] {
                Layout::Record(fields) => fields.values().all(|child| flat(child, layouts)),
                leaf => scalar(leaf),
            }
        }
        fn paths(
            layout: &str,
            layouts: &Names<Layout>,
            ids: &rt::DenseIds,
            path: &mut Vec<rt::Id>,
            visit: &mut impl FnMut(&[rt::Id]) -> Result<(), String>,
        ) -> Result<(), String> {
            if let Layout::Record(fields) = &layouts[layout] {
                for (field, child) in fields {
                    path.push(
                        ids.resolve(field)
                            .ok_or_else(|| format!("未链接字段：{field}"))?,
                    );
                    paths(child, layouts, ids, path, visit)?;
                    path.pop();
                }
            } else {
                visit(path)?;
            }
            Ok(())
        }

        let ids = session.runtime_ids();
        let layouts = &program.config.layouts;
        let mut spans = BTreeMap::new();
        for (name, layout) in &program.config.components {
            if !flat(layout, layouts) {
                continue;
            }
            let component = ids
                .components
                .resolve(name)
                .ok_or_else(|| format!("未链接组件：{name}"))?;
            paths(layout, layouts, &ids.fields, &mut vec![], &mut |path| {
                let span = session
                    .link_field_span(component, path)
                    .map_err(|_| format!("区域字段布局不符：{name} {path:?}"))?;
                if span.width() != 1 {
                    return Err(format!("区域字段不是单字：{name} {path:?}"));
                }
                spans.insert((component, path.into()), span);
                Ok(())
            })?;
        }
        Ok(Self {
            spans,
            load: unsafe {
                std::mem::transmute::<*mut c_void, rt::RegionEntry>(
                    library.symbol("n6_region_load")?,
                )
            },
            store: unsafe {
                std::mem::transmute::<*mut c_void, rt::RegionEntry>(
                    library.symbol("n6_region_store")?,
                )
            },
            pairs: super::super::region::PairFields::link(program, ids,
                unsafe { std::mem::transmute::<*mut c_void, rt::RegionEntry>(library.symbol("n6_region_read4")?) },
                |component, path| session.link_field_span(component, path)),
        })
    }
}

impl MixedTable<'_> {
    /// # Safety
    /// 库必须是 `lower_table` 生成的镜像；签版索引、操作序号和位点表必须对应。
    pub unsafe fn session<'code>(
        &self,
        code: &'code Code,
        plan: &SessionPlan,
    ) -> Result<MixedSession<'code>, String> {
        let names: BTreeMap<_, _> = self
            .image
            .symbols
            .iter()
            .map(|(name, index)| (format!("region{index}"), (name, *index)))
            .collect();
        for (key, binding) in &plan.entries {
            if key.domain == Domain::Sim
                && key.kind == EntryKind::Call
                && let Binding::Signed(symbol) | Binding::Bridge(symbol) = binding
                && !names
                    .get(symbol)
                    .is_some_and(|(name, _)| **name == key.region)
            {
                return Err(format!("原生符号 {symbol} 不属于区域 {}", key.region));
            }
        }
        let sleeping = sleepers(self.program);
        let mut entries = BTreeMap::<String, Rc<Linked>>::new();
        let layouts = Rc::new(self.program.config.layouts.clone());
        let mut link_error = None;
        let session = code
            .mixed_session_with_ids(plan, |binding, ids| {
                let (Binding::Signed(symbol) | Binding::Bridge(symbol)) = binding else {
                    unreachable!("解释入口不需要解析原生符号")
                };
                let linked = if let Some(linked) = entries.get(symbol) {
                    linked.clone()
                } else {
                    match names
                        .get(symbol)
                        .ok_or_else(|| format!("读表镜像缺符号：{symbol}"))
                        .and_then(|(name, index)| {
                            self.link(name, *index, ids, layouts.clone(), &sleeping)
                        }) {
                        Ok(linked) => {
                            let linked = Rc::new(linked);
                            entries.insert(symbol.clone(), linked.clone());
                            linked
                        }
                        Err(error) => {
                            link_error = Some(error);
                            return None;
                        }
                    }
                };
                let callback: MixedNative =
                    Rc::new(move |context, args| linked.invoke(context, args));
                Some(callback)
            })
            .map_err(|error| link_error.unwrap_or(error))?;
        if entries.is_empty() {
            return Ok(session);
        }
        let fields = Rc::new(RegionFields::link(self.program, &session, &self.library)?);
        for entry in entries.values() {
            assert!(entry.fields.set(fields.clone()).is_ok());
            let callees = entry
                .steps
                .iter()
                .map(|step| match step {
                    StepPlan::Call { name, .. } => session.link(name).map(Some),
                    _ => Ok(None),
                })
                .collect::<Result<_, _>>()?;
            assert!(entry.callees.set(callees).is_ok());
        }
        Ok(session)
    }

    fn link(
        &self,
        name: &str,
        index: usize,
        ids: &rt::RuntimeIds,
        layouts: Rc<Names<Layout>>,
        sleeping: &BTreeSet<String>,
    ) -> Result<Linked, String> {
        let program = self.program;
        let region = &program.regions[name];
        if sleeping.contains(name) {
            return Err(format!("混合字槽桥的原生入口不可让出：{name}"));
        }
        let (_, private_fields) = private_slots(region);
        let codec = Codec {
            layouts: &layouts,
            ids,
        };
        let operand = |slot: &str| Operand::link(program, slot_type(region, slot));
        let result = |layout: &str| Operand::link(program, &Ty::Value(layout.into()));
        let typed = |slot: &str| match operand(slot)? {
            Operand::Word(layout) => Ok(layout),
            _ => Err(format!("混合桥需要数值字槽：{name} {slot}")),
        };
        let has_place_copy =
            |slot: &str| matches!(slot_type(region, slot), Ty::Inout(_) | Ty::ReadOnly(_));
        let steps = region
            .steps
            .iter()
            .map(|step| {
                Ok(match &step.op {
                    Op::Int(_, value) => StepPlan::Constant(*value as u32 as u64),
                    Op::Resource(_, key) => StepPlan::Resource(
                        ids.resources
                            .resolve(key)
                            .ok_or_else(|| format!("未链接资源：{key}"))?,
                    ),
                    Op::EntityComponent(_, _, name, _) => {
                        ids.components
                            .resolve(name)
                            .ok_or_else(|| format!("未链接组件：{name}"))?;
                        StepPlan::EntityComponent(name.clone())
                    }
                    Op::Field(dst, _, key) => StepPlan::Field {
                        id: ids
                            .fields
                            .resolve(key)
                            .ok_or_else(|| format!("未链接字段：{key}"))?,
                        result: private_fields
                            .contains(dst)
                            .then(|| result(layout_id(slot_type(region, dst))))
                            .transpose()?,
                    },
                    Op::Case(_, _, tag) => StepPlan::Case(
                        ids.variants
                            .resolve(tag)
                            .ok_or_else(|| format!("未链接变体：{tag}"))?,
                    ),
                    Op::Index(_, _, key) => StepPlan::Index(typed(key)?),
                    Op::Key(_, _, key) => StepPlan::Key(MapKey::link(typed(key)?)?),
                    Op::RegistryLookup(dst, _, rows) => {
                        let layout = layout_id(slot_type(region, dst));
                        StepPlan::RegistryLookup {
                            rows: rows
                                .iter()
                                .map(|(name, value)| {
                                    let id = ids
                                        .entries
                                        .resolve(name)
                                        .ok_or_else(|| format!("未链接注册表条目：{name}"))?;
                                    Ok((id, codec.to_value(layout, value)))
                                })
                                .collect::<Result<_, String>>()?,
                            result: operand(dst)?,
                        }
                    }
                    Op::Local(_, src) | Op::ReadOnlyLocal(_, src) => StepPlan::Local {
                        layout: layout_id(slot_type(region, src)).to_owned(),
                        input: operand(src)?,
                    },
                    Op::PackRecord(_, fields) => StepPlan::PackRecord(
                        fields
                            .iter()
                            .map(|(key, src)| {
                                Ok((
                                    ids.fields
                                        .resolve(key)
                                        .ok_or_else(|| format!("未链接字段：{key}"))?,
                                    operand(src)?,
                                ))
                            })
                            .collect::<Result<_, String>>()?,
                    ),
                    Op::Read(dst, _) => StepPlan::Read(operand(dst)?),
                    Op::Write(_, src) => StepPlan::Write(operand(src)?),
                    Op::Put(_, key, src) => StepPlan::Edit(ContainerEdit::Put(
                        MapKey::link(typed(key)?)?,
                        operand(src)?,
                    )),
                    Op::Remove(_, key) => {
                        StepPlan::Edit(ContainerEdit::Remove(MapKey::link(typed(key)?)?))
                    }
                    Op::Insert(_, key, src) => {
                        StepPlan::Edit(ContainerEdit::Insert(typed(key)?, operand(src)?))
                    }
                    Op::Erase(_, key) => StepPlan::Edit(ContainerEdit::Erase(typed(key)?)),
                    Op::Sort(_) => StepPlan::Edit(ContainerEdit::Sort),
                    Op::Clear(_) => StepPlan::Edit(ContainerEdit::Clear),
                    Op::Call(..) | Op::Next(..) => {
                        let next = matches!(step.op, Op::Next(..));
                        let name = match &step.op {
                            Op::Call(_, name, _) => name,
                            _ => region.header.lower.as_ref().unwrap(),
                        };
                        let sig = &program.regions[name].header.signature;
                        StepPlan::Call {
                            name: name.clone(),
                            next,
                            result: result(&sig.result)?,
                            args: sig
                                .params
                                .iter()
                                .map(|(_, ty)| Operand::link(program, ty))
                                .collect::<Result<_, _>>()?,
                        }
                    }
                    Op::Copy(_, src) if has_place_copy(src) || operand(src).is_ok() => {
                        StepPlan::Inline
                    }
                    Op::BorrowRead(..) | Op::IntegerRepr(..) => StepPlan::Inline,
                    Op::Equal(_, src, ..) if typed(src).is_ok() => StepPlan::Inline,
                    Op::GuardInout(..)
                    | Op::ChargeNext
                    | Op::Charge(_)
                    | Op::Add(..)
                    | Op::Add64(..)
                    | Op::Arithmetic32(..)
                    | Op::Less(..)
                    | Op::Numeric(..)
                    | Op::Convert(..)
                    | Op::Return(_)
                    | Op::Branch(..)
                    | Op::Todo
                    | Op::Jump(_)
                    | Op::Back(_)
                    | Op::Mark => StepPlan::Inline,
                    _ => return Err(format!("混合字槽桥不支持 {name} 的位点 {}", step.site)),
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Linked {
            entry: self.library.entry(index)?,
            params: region
                .header
                .signature
                .params
                .iter()
                .map(|(_, ty)| Operand::link(program, ty))
                .collect::<Result<_, _>>()?,
            result: result(&region.header.signature.result)?,
            layouts,
            steps,
            callees: OnceCell::new(),
            fields: OnceCell::new(),
            sites: self.sites.clone(),
            _library: self.library.clone(),
        })
    }
}

struct Call<'call, 'frame, 'code> {
    linked: &'call Linked,
    context: &'call mut MixedNativeContext<'frame, 'code>,
    places: Vec<rt::Place>,
    values: Vec<rt::Value>,
    failure: Option<Failure>,
    meter: *mut [u64; 2],
}

impl Linked {
    fn invoke(
        &self,
        context: &mut MixedNativeContext<'_, '_>,
        args: Vec<MixedArgument>,
    ) -> MixedNativeResult {
        let (budget, fuel) = context.meter();
        let mut meter = [*budget, *fuel];
        let mut call = Call {
            linked: self,
            context,
            places: vec![],
            values: vec![],
            failure: None,
            meter: &raw mut meter,
        };
        let args: Vec<_> = self
            .params
            .iter()
            .zip(args)
            .map(|(ty, arg)| match (ty, arg) {
                (ty, MixedArgument::Value(value)) => call.encode(ty, &value),
                (Operand::Place, MixedArgument::Place(place)) => call.place(place),
                _ => unreachable!("混合桥实参与签名不符"),
            })
            .collect();
        let metered = call.context.metered().into();
        let activation = call.context.activation();
        let mut site = 0;
        let mut result = 0;
        let status = unsafe {
            (self.entry)(
                ptr::from_mut(&mut call).cast(),
                call.meter.cast(),
                &mut site,
                bridge,
                &mut result,
                args.as_ptr(),
                &activation,
                metered,
            )
        };
        let (budget, fuel) = call.context.meter();
        [*budget, *fuel] = meter;
        let kind = match status {
            0 => {
                let MixedArgument::Value(value) = self.result.decode(result, &call) else {
                    unreachable!("原生返回值不是位置")
                };
                return Ok(MixedNativeOutcome::Returned(value));
            }
            1 => Fault::Overflow,
            2 => Fault::DivideZero,
            3 => Fault::Abandoned,
            4 => Fault::FuelExhausted,
            5 => Fault::InvalidLocation,
            7 => Fault::OverlappingInout,
            9 => Fault::Todo,
            11 => return Err(call.failure.unwrap()),
            _ => unreachable!("混合桥收到未知退出状态：{status}"),
        };
        Err(call
            .context
            .failure(kind, self.sites[site as usize].clone()))
    }
}

impl Call<'_, '_, '_> {
    fn codec(&self) -> Codec<'_, &rt::RuntimeIds> {
        Codec {
            layouts: &self.linked.layouts,
            ids: self.context.runtime_ids(),
        }
    }

    fn value(&mut self, value: rt::Value) -> u64 {
        let handle = self.values.len() as u64;
        self.values.push(value);
        handle
    }

    fn encode(&mut self, operand: &Operand, value: &Value) -> u64 {
        match operand {
            Operand::Word(Layout::RegistryId(_)) => {
                self.codec().entry(value.as_str().unwrap()).into()
            }
            Operand::Word(layout) => encode_word(layout, value),
            Operand::Composite(layout) => self.value(self.codec().to_value(layout, value)),
            Operand::Place => unreachable!("位置不按值编码"),
        }
    }

    fn read_value(&self, operand: &Operand, word: u64) -> rt::Value {
        match operand {
            Operand::Word(_) => rt::Value::Word(word),
            Operand::Composite(_) => self.values[word as usize].clone(),
            Operand::Place => unreachable!("位置不是 ABI 值"),
        }
    }

    fn place(&mut self, place: rt::Place) -> u64 {
        let index = self.places.len() as u64;
        self.places.push(place);
        index
    }

    fn project(&mut self, handle: u64, step: rt::Step) -> rt::Result<u64> {
        let projected = self
            .context
            .world()
            .project(&self.places[handle as usize], step)?;
        Ok(self.place(projected))
    }

    fn region_word(
        &mut self,
        handle: u64,
        field: Option<rt::Id>,
        store: Option<u64>,
    ) -> Option<rt::Result<u64>> {
        let place = &self.places[handle as usize];
        let rt::Root::Component(born, component, install) = place.root else {
            return None;
        };
        let mut path = Vec::with_capacity(place.path.len() + usize::from(field.is_some()));
        for (step, witness) in &place.path {
            let (rt::Step::Field(id), (0, 0)) = (step, witness) else {
                return None;
            };
            path.push(*id);
        }
        path.extend(field);
        let fields = self.linked.fields.get().unwrap();
        let span = fields.spans.get(&(component, path))?;
        Some((|| {
            let slot = self
                .context
                .world()
                .entity_slot(born)
                .map_err(|_| rt::Fault::InvalidLocation)?;
            let mut data = super::super::region::FieldAccess {
                binding: 0,
                born,
                install,
                component,
                kind: 2,
                value: store.unwrap_or(0),
            };
            let meter = unsafe { &mut *self.meter };
            let (budget, fuel) = self.context.meter();
            [*budget, *fuel] = *meter;
            let status = self.context.with_region(
                &[(span, u64::from(slot.slot) / 64)],
                if store.is_some() {
                    fields.store
                } else {
                    fields.load
                },
                ptr::from_mut(&mut data).cast(),
            );
            let (budget, fuel) = self.context.meter();
            *meter = [*budget, *fuel];
            match status? {
                0 => Ok(data.value),
                1 => Err(rt::Fault::InvalidLocation),
                status => unreachable!("区域字段入口返回了未知状态：{status}"),
            }
        })())
    }
}

unsafe extern "C" fn bridge(
    context: *mut c_void,
    _region: u64,
    pc: u64,
    left: u64,
    right: u64,
    out: *mut u64,
    extra: *const u64,
) -> u32 {
    let call = unsafe { &mut *context.cast::<Call<'_, '_, '_>>() };
    match pc as i64 as i128 {
        LEAVE => return 0,
        OVERLAP => {
            return if call.places[left as usize].overlaps(&call.places[right as usize]) {
                7
            } else {
                0
            };
        }
        TABLE_READ_PAIR => {
            use super::super::region::read_pair_ordered;
            let [start, _] = unsafe { extra.cast::<[usize; 2]>().read() };
            let StepPlan::Field { id, .. } = call.linked.steps[start] else {
                unreachable!("成对读取起点不是字段投影")
            };
            let roots = [&call.places[left as usize], &call.places[right as usize]];
            let slots = roots.map(|place| match place.root {
                rt::Root::Component(born, ..) => call.context.world().entity_slot(born)
                    .map_err(|_| rt::Fault::InvalidLocation),
                _ => Err(rt::Fault::InvalidLocation),
            });
            let mut slots = slots.into_iter();
            let meter = unsafe { &mut *call.meter };
            let (budget, fuel) = call.context.meter();
            [*budget, *fuel] = *meter;
            let value = call.linked.fields.get().unwrap().pairs.read(roots, id,
                |_| slots.next().unwrap(),
                |fields, entry, data| call.context.with_region(fields, entry, data),
            ).unwrap_or_else(|| {
                let world = call.context.world();
                read_pair_ordered(roots, id, |root, step| world.project(root, step), |place| world.read(place))
            });
            let (budget, fuel) = call.context.meter();
            *meter = [*budget, *fuel];
            return match value {
                Ok(values) => { unsafe { out.cast::<[u64; 2]>().write(values.map(|value| call.value(value))) }; 0 }
                Err(status) => status,
            };
        }
        TABLE_CALL => {
            let StepPlan::Call {
                name: _,
                args,
                result,
                next,
            } = &call.linked.steps[left as usize]
            else {
                unreachable!("混合桥调用位点不符")
            };
            let [meter, _, window, _] = unsafe { extra.cast::<[usize; 4]>().read() };
            let meter = unsafe { &mut *(meter as *mut [u64; 2]) };
            let window = unsafe { std::slice::from_raw_parts(window as *const u64, args.len()) };
            let args = args
                .iter()
                .zip(window)
                .map(|(ty, word)| ty.decode(*word, call))
                .collect();
            let (budget, fuel) = call.context.meter();
            [*budget, *fuel] = *meter;
            let entry = call.linked.callees.get().unwrap()[left as usize]
                .as_ref()
                .unwrap();
            let outcome = if *next {
                call.context.enter_next(entry, args)
            } else {
                call.context.enter(entry, args)
            }
            .expect("已链接的混合入口参数不符");
            let (budget, fuel) = call.context.meter();
            *meter = [*budget, *fuel];
            return match outcome {
                Ok(MixedVmOutcome::Returned(value)) => {
                    unsafe { out.write(call.encode(result, &value)) };
                    0
                }
                Ok(MixedVmOutcome::Suspended(_)) => unreachable!("混合字槽桥的内层不可让出"),
                Err(failure) => {
                    call.failure = Some(failure);
                    11
                }
            };
        }
        _ => {}
    }
    let value = match &call.linked.steps[pc as usize] {
        StepPlan::Constant(value) => *value,
        StepPlan::Resource(id) => call.place(rt::Place {
            root: rt::Root::Resource(*id),
            path: vec![],
        }),
        StepPlan::EntityComponent(name) => match call.context.world().component(left, name) {
            Ok(place) => call.place(place),
            Err(_) => return 5,
        },
        StepPlan::Field { id, result } => {
            if right == 1 {
                let rt::Value::Record(fields) = &call.values[left as usize] else {
                    unreachable!("字段源值不是记录")
                };
                match (result.as_ref().unwrap(), &fields[id]) {
                    (Operand::Word(_), rt::Value::Word(word)) => {
                        unsafe { out.write(*word) };
                        return 0;
                    }
                    (Operand::Composite(_), value) => {
                        let handle = call.value(value.clone());
                        unsafe { out.write(handle) };
                        return 0;
                    }
                    _ => unreachable!("字段值与执行形不符"),
                }
            }
            if right == 2
                && let Some(result) = call.region_word(left, Some(*id), None)
            {
                return match result {
                    Ok(value) => {
                        unsafe { out.write(value) };
                        0
                    }
                    Err(_) => 5,
                };
            }
            let world = call.context.world();
            let Ok(projected) = world.project(&call.places[left as usize], rt::Step::Field(*id))
            else {
                return 5;
            };
            match right {
                0 => call.place(projected),
                2 => match world.load_place_word(&projected) {
                    Ok(value) => value,
                    Err(_) => return 5,
                },
                _ => unreachable!("混合字槽桥不接私有记录"),
            }
        }
        StepPlan::Case(tag) => match call.project(left, rt::Step::Case(*tag)) {
            Ok(handle) => handle,
            Err(_) => return 5,
        },
        StepPlan::Index(layout) => {
            let Some(index) = index(layout, right) else {
                return 5;
            };
            match call.project(left, rt::Step::Index(index)) {
                Ok(handle) => handle,
                Err(_) => return 5,
            }
        }
        StepPlan::Key(key) => match call.project(left, rt::Step::Key(key.decode(right))) {
            Ok(handle) => handle,
            Err(_) => return 5,
        },
        StepPlan::RegistryLookup { rows, result } => {
            let value = &rows[&(left as u32)];
            match (result, value) {
                (Operand::Word(_), rt::Value::Word(word)) => *word,
                (Operand::Composite(_), value) => call.value(value.clone()),
                _ => unreachable!("注册表行值与布局不符"),
            }
        }
        StepPlan::Local { layout, input } => {
            let MixedArgument::Value(value) = input.decode(left, call) else {
                unreachable!("局部位置初始值不是值")
            };
            let place = call
                .context
                .local_place(layout, &value)
                .expect("局部值不合布局");
            call.place(place)
        }
        StepPlan::PackRecord(fields) => {
            let fields = fields
                .iter()
                .enumerate()
                .map(|(index, (id, operand))| {
                    (*id, call.read_value(operand, unsafe { *extra.add(index) }))
                })
                .collect();
            call.value(rt::Value::Record(fields))
        }
        StepPlan::Read(Operand::Word(_)) => {
            match call.region_word(left, None, None).unwrap_or_else(|| {
                call.context
                    .world()
                    .load_place_word(&call.places[left as usize])
            }) {
                Ok(value) => value,
                Err(_) => return 5,
            }
        }
        StepPlan::Read(Operand::Composite(_)) => {
            let value = call.context.world().read(&call.places[left as usize]);
            match value {
                Ok(value) => call.value(value),
                Err(_) => return 5,
            }
        }
        StepPlan::Write(Operand::Word(_)) => {
            if let Some(result) = call.region_word(left, None, Some(right)) {
                return if result.is_ok() { 0 } else { 5 };
            }
            return if call
                .context
                .world()
                .store_place_word(&call.places[left as usize], right)
                .is_ok()
            {
                0
            } else {
                5
            };
        }
        StepPlan::Write(Operand::Composite(_)) => {
            let edit = rt::Edit::Write(call.values[right as usize].clone());
            return match call
                .context
                .world()
                .edit(&call.places[left as usize], &edit)
            {
                Ok(_) => 0,
                Err(_) => 5,
            };
        }
        StepPlan::Edit(operation) => {
            let edit = match operation {
                ContainerEdit::Put(key, operand) => rt::Edit::Put(
                    key.decode(right),
                    call.read_value(operand, unsafe { extra.read() }),
                ),
                ContainerEdit::Remove(key) => rt::Edit::Remove(key.decode(right)),
                ContainerEdit::Insert(layout, operand) => {
                    let Some(index) = index(layout, right) else {
                        return 5;
                    };
                    rt::Edit::Insert(index, call.read_value(operand, unsafe { extra.read() }))
                }
                ContainerEdit::Erase(layout) => {
                    let Some(index) = index(layout, right) else {
                        return 5;
                    };
                    rt::Edit::Erase(index)
                }
                ContainerEdit::Sort => rt::Edit::Sort,
                ContainerEdit::Clear => rt::Edit::Clear,
            };
            return match call
                .context
                .world()
                .edit(&call.places[left as usize], &edit)
            {
                Ok(_) => 0,
                Err(fault) => world_fault(fault),
            };
        }
        _ => unreachable!("混合桥操作位点不符"),
    };
    unsafe { out.write(value) };
    0
}
