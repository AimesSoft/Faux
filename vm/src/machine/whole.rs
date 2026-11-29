use super::{Code, Failure, Root, Value, World};
use faux_exec::{abi::{Layout, Ty}, ir::{Builtin, Op, Program, Region}, number::Number};
use faux_portable::{Activation, Bindings, Coordinates, Exit, Image, Meter};

fn supports_host(program: &Program, region: &Region) -> bool {
    let slot = |id: &str| region.header.slots.get(id).or_else(|| region.header.signature.params.iter()
        .find(|(name, _)| name == id).map(|(_, ty)| ty));
    region.steps.iter().all(|step| match &step.op {
        Op::Call(..) | Op::Next(..) | Op::Return(..) | Op::Todo | Op::Mark | Op::Charge(..)
        | Op::ChargeNext | Op::Jump(..) | Op::Back(..) | Op::Branch(..) | Op::Copy(..)
        | Op::Int(..) | Op::Add(..) | Op::Add64(..) | Op::Less(..) | Op::Arithmetic32(..)
        | Op::Numeric(..) | Op::Convert(..) | Op::Equal(..) | Op::PackRecord(..)
        | Op::Local(..) | Op::ReadOnlyLocal(..) | Op::Resource(..) | Op::Field(..) | Op::Index(..)
        | Op::Read(..) | Op::Write(..) => true,
        Op::Component(..) | Op::EntityComponent(..) | Op::OpenQuery(..)
        | Op::AdvanceQuery(..) | Op::OpenEntities(..) | Op::AdvanceEntity(..) | Op::Emit(..)
        | Op::PackSum(..) | Op::IsCase(..) | Op::Case(..) => true,
        Op::Builtin(_, Builtin::Abs, args, _) => matches!(args.as_slice(), [src]
            if matches!(slot(src), Some(Ty::Value(id)) if program.config.layouts[id] == Layout::I32)),
        _ => false,
    })
}

pub(crate) struct Linked {
    image: Image,
    arrays: Vec<String>,
    entities: bool,
    emits: bool,
}

pub(crate) fn link(program: &Program) -> Vec<Option<Linked>> {
    let mut supported: faux_exec::abi::Names<_> = program.regions.iter()
        .map(|(name, region)| (name.clone(), supports_host(program, region))).collect();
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
                    Op::Component(..) | Op::EntityComponent(..) | Op::OpenQuery(..) | Op::OpenEntities(..) => entities = true,
                    Op::Emit(..) => emits = true,
                    Op::Resource(_, key) if matches!(program.config.layouts[&program.config.resources[key].0], Layout::Array(_)) => {
                        arrays.insert(key.clone());
                    }
                    _ => (),
                }
            }
        }
        Some(Linked { image, arrays: arrays.into_iter().collect(), entities, emits })
    }).collect()
}

pub(super) struct Host<'a> {
    activations: Vec<Option<(Activation<'a>, Vec<faux_runtime::Place>, &'a Linked)>>,
    bindings: Bindings,
    args: Vec<Value>,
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
                (linked.image.activation(), linked.arrays.iter().map(|name| bindings.resources[name].clone()).collect(), linked)
            })));
        }
        Self { activations, bindings, args: Vec::new() }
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

    pub(super) fn run(&mut self, target: usize, args: impl Iterator<Item = Value>, owned: bool,
        world: &mut World, budget: &mut u64, fuel: &mut u64, event_pending: &mut bool, frame: u64, segment: u64) -> Result<Value, Failure>
    {
        let (activation, _, linked) = self.activations[target].as_mut().unwrap();
        self.args.clear();
        self.args.extend(args);
        activation.start(&self.args, owned).expect("已链接的实参不合布局");
        let coordinates = Coordinates { frame, segment };
        let mut meter = Meter { budget: *budget, fuel: *fuel };
        let outcome = loop {
            match activation.run(&mut meter, coordinates).expect("整函数激活状态错误") {
                Exit::Returned(value) => break Ok(value),
                Exit::Fault(fault) => break Err(fault),
                Exit::Host { .. } => {
                    let fault = if let Ok(request) = activation.request() {
                        let result = Number::of(&Layout::I32).unwrap().abs(&request.args[0]);
                        activation.complete(result, coordinates).expect("整函数内建结果不合布局")
                    } else {
                        activation.service_world(world.native_data(), &self.bindings, coordinates)
                            .expect("整函数世界出口与装载契约不符").err()
                    };
                    if let Some(fault) = fault { break Err(fault); }
                }
                Exit::Yielded { .. } => unreachable!("可挂起的调用图未接入整函数核心"),
            }
        };
        *budget = meter.budget;
        *fuel = meter.fuel;
        *event_pending |= linked.emits;
        outcome.map_err(|fault| Failure { kind: fault.kind, frame: fault.coordinates.frame,
            segment: fault.coordinates.segment, site: fault.site })
    }
}
