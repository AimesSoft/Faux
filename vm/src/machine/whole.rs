use super::{Code, Failure, Fault, Frame, Function, Register, Registers, Root, Slot, Value, World};
use faux_exec::{abi::{Layout, Ty}, ir::{Builtin, Op, Program, Region}, number::{Number, Overflow}};
use faux_portable::{Activation, Bindings, Coordinates, Exit, HostError, HostPc, Image, Meter, WordRequest};
use std::{collections::BTreeMap, time::Instant};

fn slot<'a>(region: &'a Region, id: &str) -> Option<&'a Ty> {
    region.header.slots.get(id).or_else(|| region.header.signature.params.iter()
        .find(|(name, _)| name == id).map(|(_, ty)| ty))
}

fn first_unsupported<'a>(program: &Program, region: &'a Region) -> Option<&'a faux_exec::ir::Step> {
    region.steps.iter().find(|step| !match &step.op {
        Op::Call(..) | Op::Next(..) | Op::Return(..) | Op::Todo | Op::Mark | Op::Charge(..)
        | Op::ChargeNext | Op::Jump(..) | Op::Back(..) | Op::Branch(..) | Op::Copy(..)
        | Op::Int(..) | Op::Add(..) | Op::Add64(..) | Op::Less(..) | Op::Arithmetic32(..)
        | Op::Numeric(..) | Op::Convert(..) | Op::Equal(..) | Op::PackRecord(..)
        | Op::Local(..) | Op::ReadOnlyLocal(..) | Op::Resource(..) | Op::Field(..) | Op::Index(..)
        | Op::Read(..) | Op::Write(..) => true,
        Op::Component(..) | Op::EntityComponent(..) | Op::OpenQuery(..)
        | Op::AdvanceQuery(..) | Op::OpenEntities(..) | Op::AdvanceEntity(..) | Op::Emit(..)
        | Op::ProbeComponent(..) | Op::ProbeComponentPlace(..)
        | Op::PackSum(..) | Op::IsCase(..) | Op::Case(..) => true,
        Op::RegistryLookup(..) | Op::ProbeIndex(..) | Op::Put(..) => true,
        Op::OpenFrozen(..) | Op::AdvanceFrozen(..) | Op::IntegerRepr(..) => true,
        Op::Builtin(dst, builtin, args, _) => {
            let number = |name: &str| match slot(region, name) {
                Some(Ty::Value(id)) => Number::of(&program.config.layouts[id]),
                _ => None,
            };
            match (builtin, args.as_slice()) {
                (Builtin::Floor | Builtin::SinTurns | Builtin::CosTurns, [src]) =>
                    number(src) == Some(Number::Fix) && number(dst) == Some(Number::Fix),
                (Builtin::Abs, [_]) | (Builtin::Min | Builtin::Max, [_, _]) | (Builtin::Clamp, [_, _, _]) =>
                    matches!(number(dst), Some(Number::Fix | Number::Integer { .. }))
                    && args.iter().all(|arg| number(arg) == number(dst)),
                _ => false,
            }
        }
        _ => false,
    })
}

pub(crate) struct Linked {
    image: Image,
    arrays: Vec<String>,
    entities: bool,
    emits: bool,
    words: Option<WordPlan>,
}

fn builtin_words(request: &WordRequest<'_>) -> (&'static str, Result<u64, Fault>) {
    let Op::Builtin(_, builtin, _, _) = request.op else { unreachable!() };
    let number = Number::of(request.result).unwrap();
    let signed = |word: u64| match number {
        Number::Integer { bits, signed: true, .. } => ((word << (64 - bits)) as i64) >> (64 - bits),
        Number::Fix => word as i64,
        _ => unreachable!(),
    };
    let mut args = request.args().map(|(_, word)| word);
    let first = args.next().unwrap();
    let result = match builtin {
        Builtin::Abs => match number {
            Number::Integer { signed: false, .. } => Ok(first),
            Number::Integer { bits, signed: true, overflow } => {
                let value = signed(first);
                let magnitude = value.unsigned_abs();
                let limit = 1u64 << (bits - 1);
                if magnitude < limit { Ok(magnitude) } else { match overflow {
                    Overflow::Check => Err(Fault::Overflow),
                    Overflow::Saturate => Ok(limit - 1),
                    Overflow::Wrap => Ok(value as u64),
                } }
            }
            Number::Fix => signed(first).checked_abs().map(|value| value as u64).ok_or(Fault::Overflow),
            _ => unreachable!(),
        },
        Builtin::Floor => Ok(first & !0xffff_ffff),
        Builtin::SinTurns | Builtin::CosTurns => Ok(super::numeric::trig_turns(*builtin, first as i64) as u64),
        Builtin::Min | Builtin::Max | Builtin::Clamp => {
            let normalize = |word| match number {
                Number::Integer { signed: true, .. } => signed(word) as u64,
                _ => word,
            };
            let greater = |left: u64, right: u64| match number {
                Number::Integer { signed: false, .. } => left > right,
                _ => (left as i64) > (right as i64),
            };
            let (left, right) = (normalize(first), normalize(args.next().unwrap()));
            Ok(match builtin {
                Builtin::Min => if greater(left, right) { right } else { left },
                Builtin::Max => if greater(left, right) { left } else { right },
                Builtin::Clamp => {
                    let lower = if greater(left, right) { left } else { right };
                    let high = normalize(args.next().unwrap());
                    if greater(lower, high) { high } else { lower }
                }
                _ => unreachable!(),
            })
        }
        _ => unreachable!("内建未通过整函数宿主校验"),
    };
    let kind = match builtin {
        Builtin::Abs => "Abs", Builtin::Floor => "Floor", Builtin::SinTurns => "SinTurns",
        Builtin::CosTurns => "CosTurns", Builtin::Min => "Min", Builtin::Max => "Max",
        Builtin::Clamp => "Clamp", _ => unreachable!(),
    };
    (kind, result)
}

pub(super) type ExitStats = BTreeMap<&'static str, (u64, u128)>;

enum Argument {
    Scalar,
    Empty,
    Pair32,
    Pair64,
    MaybeEntity,
}

struct WordPlan {
    args: Vec<(usize, Argument)>,
    len: usize,
    result: Option<Layout>,
}

fn scalar(layout: &Layout) -> bool {
    use faux_exec::number::Number;
    matches!(layout, Layout::Bool | Layout::Entity | Layout::I32 | Layout::I64
        | Layout::Number(Number::Integer { .. } | Number::Fix))
}

impl WordPlan {
    fn new(program: &Program, region: &Region, image: &Image) -> Option<Self> {
        let result = image.return_layout().cloned();
        if result.as_ref().is_some_and(|layout| !scalar(layout)) { return None; }
        let args = region.header.signature.params.iter().zip(image.parameter_words())
            .map(|((_, ty), (offset, width))| {
                let Ty::Value(id) = ty else { return None };
                use faux_exec::number::Number;
                let layouts = &program.config.layouts;
                let argument = match &layouts[id] {
                    layout if width == 1 && scalar(layout) => Argument::Scalar,
                    Layout::Record(fields) if fields.is_empty() && width == 0 => Argument::Empty,
                    Layout::Record(fields) if fields.len() == 2 && width == 2 && fields.values().all(|id|
                        matches!(layouts[id], Layout::I32 | Layout::Number(Number::Integer { signed: true, bits: 8 | 16 | 32, .. }))) => Argument::Pair32,
                    Layout::Record(fields) if fields.len() == 2 && width == 2 && fields.values().all(|id|
                        matches!(layouts[id], Layout::I64 | Layout::Number(Number::Fix | Number::Integer { signed: true, bits: 64, .. }))) => Argument::Pair64,
                    Layout::Sum(cases) if width == 2 && cases.len() == 2
                        && cases.get("some").is_some_and(|id| layouts[id] == Layout::Entity)
                        && cases.get("none").is_some_and(|id| matches!(&layouts[id], Layout::Record(fields) if fields.is_empty())) => Argument::MaybeEntity,
                    _ => return None,
                };
                Some((offset, argument))
            }).collect::<Option<Vec<_>>>()?;
        Some(Self { args, len: image.argument_word_len(), result })
    }

    fn fill(&self, regs: &Registers, words: &mut Vec<u64>) -> bool {
        words.resize(self.len, 0);
        for (reg, (offset, input)) in self.args.iter().enumerate() {
            let offset = *offset;
            match input {
                Argument::Scalar => words[offset] = regs.word(reg),
                Argument::Empty => (),
                Argument::Pair32 => {
                    let Slot::Pair(bits, _) = regs.side(reg) else { return false };
                    words[offset] = (*bits as i32) as u64;
                    words[offset + 1] = ((*bits >> 32) as i32) as u64;
                }
                Argument::Pair64 => {
                    let Slot::WidePair(pair, _) = regs.side(reg) else { return false };
                    words[offset] = pair[0] as u64;
                    words[offset + 1] = pair[1] as u64;
                }
                Argument::MaybeEntity => {
                    let Slot::MaybeEntity(entity) = regs.side(reg) else { return false };
                    words[offset] = u64::from(entity.is_some());
                    words[offset + 1] = entity.unwrap_or(0);
                }
            }
        }
        true
    }
}

pub(super) enum Returned {
    Word(u64, Layout),
    Empty,
    Value(Value),
}

impl Returned {
    fn bits(word: u64, layout: &Layout) -> u64 {
        match Number::of(layout) {
            Some(Number::Integer { bits, signed: true, .. }) => {
                let shift = 64 - bits;
                (((word << shift) as i64) >> shift) as u64
            }
            Some(Number::Integer { bits, signed: false, .. }) => word & (u64::MAX >> (64 - bits)),
            _ => word,
        }
    }

    pub(super) fn store(self, regs: &mut Registers, dst: usize, func: &Function, empty: &Slot) {
        match self {
            Self::Word(word, layout) => {
                debug_assert!(matches!(regs.layout.entries[dst], Register::Word(..)));
                regs.set_word(dst, Self::bits(word, &layout));
            }
            Self::Empty => regs.set(dst, empty.clone()),
            Self::Value(value) => regs.set(dst, Slot::data(value, &faux_exec::abi::Ty::Value(func.result.clone()))),
        }
    }

    pub(super) fn value(self) -> Value {
        match self {
            Self::Word(word, layout) => {
                let bits = Self::bits(word, &layout);
                match Number::of(&layout) {
                    Some(Number::Integer { signed: true, .. } | Number::Fix) => Value::from(bits as i64),
                    _ if layout == Layout::Bool => Value::from(bits != 0),
                    _ => Value::from(bits),
                }
            }
            Self::Empty => Value::Object(Default::default()),
            Self::Value(value) => value,
        }
    }
}

pub(crate) fn link(program: &Program) -> Vec<Option<Linked>> {
    let mut supported: faux_exec::abi::Names<_> = program.regions.iter()
        .map(|(name, region)| (name.clone(), first_unsupported(program, region).is_none())).collect();
    loop {
        let rejected: Vec<_> = program.regions.iter().filter_map(|(name, region)| {
            (supported[name] && region.steps.iter().any(|step| match &step.op {
                Op::Call(_, target, _) => !supported[target],
                Op::Next(..) => !supported[region.header.lower.as_ref().unwrap()],
                _ => false,
            })).then_some(name)
        }).collect();
        if rejected.is_empty() { break; }
        for name in rejected { supported.insert(name.clone(), false); }
    }
    program.regions.keys().map(|name| {
        if !supported[name] { return None; }
        let image = Image::link(program, name).ok()?;
        let mut visited = std::collections::BTreeSet::new();
        let mut arrays = std::collections::BTreeSet::new();
        let mut pending = vec![name];
        let (mut entities, mut emits) = (false, false);
        while let Some(region) = pending.pop() {
            if !visited.insert(region) { continue; }
            let region = &program.regions[region];
            for step in &region.steps {
                match &step.op {
                    Op::Call(_, target, _) => pending.push(target),
                    Op::Next(..) => pending.push(region.header.lower.as_ref().unwrap()),
                    Op::Component(..) | Op::EntityComponent(..) | Op::OpenQuery(..) | Op::OpenEntities(..)
                    | Op::ProbeComponent(..) | Op::ProbeComponentPlace(..) => entities = true,
                    Op::Emit(..) => emits = true,
                    Op::Resource(_, key) if matches!(program.config.layouts[&program.config.resources[key].0], Layout::Array(_)) => {
                        arrays.insert(key.clone());
                    }
                    _ => (),
                }
            }
        }
        let words = WordPlan::new(program, &program.regions[name], &image);
        Some(Linked { image, arrays: arrays.into_iter().collect(), entities, emits, words })
    }).collect()
}

pub(super) struct Host<'a> {
    activations: Vec<Option<(Activation<'a>, Vec<faux_runtime::Place>, &'a Linked)>>,
    #[cfg(feature = "portable-region-v2")]
    resource_regions: Vec<Option<faux_portable::ResourceRegion<'a>>>,
    bindings: Bindings,
    args: Vec<Value>,
    words: Vec<u64>,
    pub(super) exit_stats: Option<ExitStats>,
    pub(super) empty: Slot,
}

impl<'a> Host<'a> {
    pub(super) fn new(code: &'a Code, world: &World) -> Self {
        let mut bindings = Bindings::default();
        let mut activations = Vec::new();
        if code.portable_enabled && code.whole.iter().any(Option::is_some) {
            bindings.resources.extend(code.cfg.resources.keys().map(|name| {
                (name.clone(), faux_runtime::Place { root: Root::Resource(world.resource_id(name)), path: vec![] })
            }));
            bindings.components.extend(code.cfg.components.keys().map(|name| (name.clone(), world.component_id(name))));
            bindings.events.extend(code.cfg.layouts.keys().map(|name| (name.clone(), world.id(name))));
            let fields = code.cfg.layouts.values().filter_map(|layout| match layout {
                Layout::Record(fields) => Some(fields.keys()),
                _ => None,
            }).flatten();
            for name in fields {
                bindings.fields.entry(name.clone()).or_insert_with(|| world.field_id(name));
            }
            activations.extend(code.whole.iter().map(|image| image.as_ref().map(|linked| {
                assert_eq!(linked.image.registry_ids(), &world.runtime_ids().entries, "镜像注册表编号与世界不一致");
                (linked.image.activation(), linked.arrays.iter().map(|name| bindings.resources[name].clone()).collect(), linked)
            })));
        }
        let max_words = code.whole.iter().flatten().filter_map(|linked| linked.words.as_ref())
            .map(|plan| plan.len).max().unwrap_or(0);
        #[cfg(feature = "portable-region-v2")]
        let resource_regions = activations.iter().map(|entry| {
            let (_, _, linked) = entry.as_ref()?;
            linked.words.as_ref()?;
            linked.image.bind_resource_region(world.native_read(), &bindings)
        }).collect();
        Self { activations, bindings, args: Vec::new(), words: Vec::with_capacity(max_words), exit_stats: None,
            #[cfg(feature = "portable-region-v2")]
            resource_regions,
            empty: Slot::object(Value::Object(Default::default())) }
    }

    pub(super) fn can_enter(&self, target: usize, world: &World, publish_events: bool) -> bool {
        self.activations.get(target).and_then(Option::as_ref).is_some_and(|(_, arrays, linked)| {
            if (linked.entities && !world.direct_entities()) || (linked.emits && !publish_events) { return false; }
            // 镜像允许写标量，不允许调整数组形状；在执行任何操作前验证快照上限与分页。
            let runtime = world.native_read();
            arrays.iter().all(|place| runtime.collection_len(place).is_ok_and(|len| {
                let capacity = faux_runtime::ARRAY_PAGE_ROWS;
                len == 0 || usize::try_from(len).is_ok_and(|len| len <= capacity
                    && runtime.with_array_page(place, 0, |page| page.width == 1 && page.words.len() == len) == Ok(true))
            }))
        })
    }

    pub(super) fn run(&mut self, frame: &Frame, func: &Function,
        world: &mut World, budget: &mut u64, fuel: &mut u64, event_pending: &mut bool, frame_no: u64, segment: u64) -> Result<Returned, Failure>
    {
        let (activation, _, linked) = self.activations[frame.func].as_mut().unwrap();
        let owned = frame.owner.is_some();
        let coordinates = Coordinates { frame: frame_no, segment };
        let mut meter = Meter { budget: *budget, fuel: *fuel };
        let outcome = if let Some(plan) = &linked.words && plan.fill(&frame.regs, &mut self.words) {
            // 装载时按镜像校验槽宽与布局；只传数字、布尔、实体及其受支持的复合表示，不传注册表字、文本索引或位置。
            #[allow(unsafe_code)]
            unsafe { activation.start_words(&self.words, owned) }.expect("已链接的机器字实参不合布局");
            #[cfg(feature = "portable-region-v2")]
            let region = &mut self.resource_regions[frame.func];
            Self::resume(activation, |activation, world, meter, coordinates| {
                #[cfg(feature = "portable-region-v2")]
                if let Some(region) = region {
                    return activation.run_words_in_hosted_region(world.native_data(), region, &self.bindings, meter, coordinates);
                }
                let _ = world;
                activation.run_words_compact(meter, coordinates)
            }, &mut meter, world, &self.bindings, &mut self.exit_stats, coordinates)
                .map(|word| plan.result.as_ref().map_or(Returned::Empty, |layout| Returned::Word(word, layout.clone())))
        } else {
            self.args.clear();
            self.args.extend((0..func.params).map(|reg| frame.regs.value(reg, &func.types[reg])));
            activation.start(&self.args, owned).expect("已链接的实参不合布局");
            Self::resume(activation, |activation, _, meter, coordinates| activation.run_compact(meter, coordinates),
                &mut meter, world, &self.bindings, &mut self.exit_stats, coordinates).map(Returned::Value)
        };
        *budget = meter.budget;
        *fuel = meter.fuel;
        *event_pending |= linked.emits;
        outcome
    }

    fn resume<T>(activation: &mut Activation<'a>, mut run: impl FnMut(&mut Activation<'a>, &mut World, &mut Meter, Coordinates) -> Result<Exit<T, HostPc>, HostError>,
        meter: &mut Meter, world: &mut World, bindings: &Bindings, stats: &mut Option<ExitStats>, coordinates: Coordinates) -> Result<T, Failure>
    {
        let outcome = loop {
            match run(activation, world, meter, coordinates).expect("整函数激活状态错误") {
                Exit::Returned(value) => break Ok(value),
                Exit::Fault(fault) => break Err(fault),
                Exit::Host { .. } => {
                    let start = stats.as_ref().map(|_| Instant::now());
                    let (kind, fault) = match activation.request_words() {
                        Ok(request) => {
                            let (kind, result) = builtin_words(&request);
                            // 许可表要求定点或同布局整数实参；builtin_words 规范扩展窄有符号结果。
                            #[allow(unsafe_code)]
                            let completed = unsafe { activation.complete_words(result, coordinates) };
                            (kind, completed.expect("整函数内建结果不合布局"))
                        }
                        Err(HostError::State) => ("World", activation.service_world(world.native_data(), bindings, coordinates)
                            .expect("整函数世界出口与装载契约不符").err()),
                        Err(error) => unreachable!("内建未通过整函数字槽校验：{error:?}"),
                    };
                    if let Some(start) = start {
                        let ns = start.elapsed().as_nanos();
                        let (count, total) = stats.as_mut().unwrap().entry(kind).or_default();
                        *count += 1;
                        *total += ns;
                    }
                    if let Some(fault) = fault { break Err(fault); }
                }
                Exit::Yielded { .. } => unreachable!("可挂起的调用图未接入整函数核心"),
            }
        };
        outcome.map_err(|fault| Failure { kind: fault.kind, frame: fault.coordinates.frame,
            segment: fault.coordinates.segment, site: fault.site })
    }
}
