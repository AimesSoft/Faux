use super::*;
use faux_exec::{abi::{Names, QueryAccess, Ty}, ir::{IntArithmetic, Region}, number::{NumericOp, Overflow}};
use std::collections::{BTreeSet, btree_map::Entry};

fn reject(message: impl Into<String>) -> LinkError { LinkError(message.into()) }

fn shape(layouts: &Names<Layout>, id: &str) -> Result<Shape, LinkError> {
    let layout = &layouts[id];
    Ok(match layout {
        Layout::Record(fields) => Shape::Record(fields.iter().map(|(name, id)| {
            let child = shape(layouts, id)?;
            if matches!(child, Shape::Array) { return Err(reject("记录字段不支持内嵌数组")); }
            Ok((name.clone(), child))
        }).collect::<Result<_, _>>()?),
        Layout::Text => Shape::FrozenText,
        Layout::Array(id) if matches!(layouts[id], Layout::I32 | Layout::RegistryId(_) | Layout::Entity) => Shape::Array,
        Layout::Sum(cases) if cases.len() == 2
            && cases.get("some").is_some_and(|id| matches!(layouts[id], Layout::Entity | Layout::I32 | Layout::RegistryId(_)))
            && cases.get("none").is_some_and(|id| matches!(&layouts[id], Layout::Record(fields) if fields.is_empty())) =>
                Shape::OptionalWord(layouts[&cases["some"]].clone()),
        Layout::Sum(cases) => {
            let cases: Vec<_> = cases.iter().map(|(name, id)| {
                let child = shape(layouts, id)?;
                if matches!(child, Shape::Array) { return Err(reject("和型载荷不支持内嵌数组")); }
                Ok((name.clone(), child))
            }).collect::<Result<_, _>>()?;
            let width = cases.iter().map(|(_, child)| child.width()).max().unwrap_or(0);
            Shape::Sum(cases, width)
        }
        _ if matches!(layout, Layout::Bool | Layout::Entity | Layout::RegistryId(_)) || Number::of(layout).is_some() => Shape::Word(layout.clone()),
        _ => return Err(reject(format!("不支持布局 {id}"))),
    })
}

fn shape_row(program: &Program, layout: &str) -> Result<Shape, LinkError> {
    let row = shape(&program.config.layouts, layout)?;
    if matches!(row, Shape::Array) { return Err(reject("冻结行不支持数组值")); }
    Ok(row)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaceKind { Frame, World }

struct Slots {
    offsets: Names<(u32, Shape)>, local: Names<u32>, original: Names<u32>, kinds: Names<PlaceKind>,
    place_slots: BTreeSet<String>, width: u32,
    #[cfg(feature = "region-v2")]
    component_places: Names<ComponentPlace>,
    #[cfg(feature = "region-v2")]
    array_places: Names<ArrayPlace>,
}

#[cfg(feature = "region-v2")]
#[derive(Clone)]
struct ArrayPlace { shape: region::ArrayShape, words: u32, sign: u32 }

#[cfg(feature = "region-v2")]
struct ComponentPlace {
    component: String,
    field: String,
    words: u32,
}

fn branch_targets(op: &Op) -> Vec<&String> {
    match op {
        Op::Jump(target) | Op::Back(target) | Op::AdvanceQuery(_, _, target) | Op::AdvanceFrozen(_, _, target)
        | Op::ProbeComponentPlace(_, _, _, _, target) => vec![target],
        Op::Branch(_, yes, no) => vec![yes, no],
        _ => Vec::new(),
    }
}

fn projection(op: &Op) -> Option<(&String, &String)> {
    match op {
        Op::Field(dst, src, _) | Op::Index(dst, src, _) | Op::Case(dst, src, _) | Op::IntegerRepr(dst, src) => Some((dst, src)),
        _ => None,
    }
}

fn reusable_local(region: &Region, successors: &[Vec<usize>], init: usize, root: &str) -> bool {
    let mut aliases = BTreeSet::from([root]);
    loop {
        let mut changed = false;
        for (dst, src) in region.steps.iter().filter_map(|step| projection(&step.op)) {
            if aliases.contains(src.as_str()) { changed |= aliases.insert(dst.as_str()); }
        }
        if !changed { break; }
    }
    aliases.remove(root);
    aliases.into_iter().all(|alias| {
        let mut pending = successors[init].clone();
        let mut seen = BTreeSet::new();
        while let Some(index) = pending.pop() {
            if !seen.insert(index) { continue; }
            let op = &region.steps[index].op;
            if let Some((dst, src)) = projection(op) {
                if src == alias { return false; }
                if dst == alias { continue; }
            } else if mentions(&serde_json::to_value(op).unwrap(), alias) {
                return false;
            }
            pending.extend(&successors[index]);
        }
        true
    })
}

impl Slots {
    fn new(program: &Program, region: &Region) -> Result<Self, LinkError> {
        let mut slots = Self { offsets: Names::new(), local: Names::new(), original: Names::new(),
            kinds: Names::new(), place_slots: BTreeSet::new(), width: 0,
            #[cfg(feature = "region-v2")]
            component_places: Names::new(),
            #[cfg(feature = "region-v2")]
            array_places: Names::new(),
        };
        for (id, ty) in region.header.signature.params.iter().map(|(id, ty)| (id, ty)).chain(region.header.slots.iter()) {
            let unused = || !region.header.signature.params.iter().any(|(param, _)| param == id)
                && region.steps.iter().all(|step| !mentions(&serde_json::to_value(&step.op).unwrap(), id));
            let (layout, place) = match ty {
                Ty::Value(layout) => (layout, false),
                Ty::Inout(layout) | Ty::ReadOnly(layout) => (layout, true),
                Ty::FrozenCursor(_) => {
                    let offset = slots.reserve(2)?;
                    slots.offsets.insert(id.clone(), (offset, Shape::PlaceOnly));
                    continue;
                }
                Ty::EntityCursor(_) | Ty::QueryCursor(..) => {
                    let offset = slots.reserve(1)?;
                    slots.offsets.insert(id.clone(), (offset, Shape::Word(Layout::Entity)));
                    continue;
                }
                _ if unused() => continue,
                _ => return Err(reject(format!("不支持格类型 {id}"))),
            };
            if slots.offsets.contains_key(id) { continue; }
            let shape = match shape(&program.config.layouts, layout) {
                Ok(shape) => shape,
                Err(_) if unused() => continue,
                Err(_) if place => Shape::PlaceOnly,
                Err(error) => return Err(error),
            };
            let width = if place { 1 } else { shape.width().max(1) };
            let offset = slots.reserve(width)?;
            slots.offsets.insert(id.clone(), (offset, shape));
            if place { slots.place_slots.insert(id.clone()); }
        }
        for (id, ty) in &region.header.signature.params {
            let place = !matches!(ty, Ty::Value(_));
            if place { slots.bind(id, PlaceKind::World)?; }
            else if matches!(slots.offsets[id].1, Shape::Array) { return Err(reject("调用窗口不支持数组值实参")); }
            if region.steps.iter().any(|step| matches!(&step.op, Op::Next(_, args) if !args.contains_key(id))) {
                let offset = slots.reserve(if place { 1 } else { slots.offsets[id].1.width().max(1) })?;
                slots.original.insert(id.clone(), offset);
            }
        }
        let positions: BTreeMap<_, _> = region.steps.iter().enumerate().map(|(index, step)| (&step.site, index)).collect();
        let mut loops = Vec::new();
        let successors: Vec<_> = region.steps.iter().enumerate().map(|(index, step)| {
            let mut edges = Vec::new();
            for target in branch_targets(&step.op) {
                let target = positions[&target.parse::<Site>().unwrap()];
                if target <= index { loops.push(target..=index); }
                edges.push(target);
            }
            if !matches!(step.op, Op::Jump(_) | Op::Back(_) | Op::Branch(..) | Op::Return(_) | Op::Todo) {
                edges.push(index + 1);
            }
            edges
        }).collect();
        for (index, step) in region.steps.iter().enumerate() {
            match &step.op {
                Op::Local(dst, _) | Op::ReadOnlyLocal(dst, _) => {
                    if slots.local.contains_key(dst) || (loops.iter().any(|range| range.contains(&index))
                        && (matches!(slots.offsets[dst].1, Shape::Array) || !reusable_local(region, &successors, index, dst))) {
                        return Err(reject("不能固定重复创建的局部位置"));
                    }
                    slots.bind(dst, PlaceKind::Frame)?;
                    if matches!(slots.offsets[dst].1, Shape::PlaceOnly) {
                        return Err(reject("局部位置需要帧值布局"));
                    }
                    let offset = slots.reserve(slots.offsets[dst].1.width())?;
                    slots.local.insert(dst.clone(), offset);
                }
                Op::Resource(dst, _) | Op::Component(dst, ..) | Op::EntityComponent(dst, ..)
                | Op::ProbeComponentPlace(dst, ..) => { slots.bind(dst, PlaceKind::World)?; }
                Op::AdvanceQuery(cursor, row, _) => {
                    let kind = region.header.slots.get(cursor).unwrap();
                    let Ty::QueryCursor(terms, pairs) = kind else { unreachable!() };
                    let width = row.len() / if *pairs { 2 } else { 1 };
                    let accesses = terms.iter().map(|(_, access)| *access).filter(|access| *access != QueryAccess::Without);
                    for fields in row.chunks_exact(width) {
                        for (dst, access) in fields[1..].iter().zip(accesses.clone()) {
                            if let Some(dst) = dst && matches!(access, QueryAccess::Read | QueryAccess::Write) {
                                slots.bind(dst, PlaceKind::World)?;
                            }
                        }
                    }
                }
                _ => ()
            }
        }
        loop {
            let mut changed = false;
            for step in &region.steps {
                if let Some((dst, src)) = projection(&step.op)
                    && let Some(kind) = slots.kinds.get(src).copied() {
                    changed |= slots.bind(dst, kind)?;
                }
            }
            if !changed { break; }
        }
        if region.steps.iter().any(|step| projection(&step.op).is_some_and(|(dst, _)| slots.local.contains_key(dst))) {
            return Err(reject("投影不能覆盖固定局部位置"));
        }
        #[cfg(feature = "region-v2")]
        slots.link_component_places(region)?;
        #[cfg(feature = "region-v2")]
        slots.link_array_places(program, region)?;
        Ok(slots)
    }

    #[cfg(feature = "region-v2")]
    fn link_array_places(&mut self, program: &Program, region: &Region) -> Result<(), LinkError> {
        let operands: Vec<_> = region.steps.iter().map(|step| serde_json::to_value(&step.op).unwrap()).collect();
        let one_user = |slot: &str, def: usize| {
            if region.header.signature.params.iter().any(|(param, _)| param == slot) { return None; }
            let mut users = operands.iter().enumerate().filter(|(index, op)| *index != def && mentions(op, slot));
            users.next().filter(|_| users.next().is_none()).map(|(index, _)| index)
        };
        for (bind, step) in region.steps.iter().enumerate() {
            let Op::Resource(root, resource) = &step.op else { continue };
            let Some(project) = one_user(root, bind) else { continue };
            let Op::Field(array, source, field) = &region.steps[project].op else { continue };
            if source != root || array == root { continue; }
            let Some(index) = one_user(array, project) else { continue };
            let Op::Index(element, source, subscript) = &region.steps[index].op else { continue };
            if source != array || element == array || element == root { continue; }
            let Some(write) = one_user(element, index) else { continue };
            let Op::Write(dst, value) = &region.steps[write].op else { continue };
            if dst != element || value == element { continue; }
            let Some(Number::Integer { .. }) = Number::of(self.layout(subscript)?) else { continue };
            let Some(Ty::Inout(layout) | Ty::ReadOnly(layout)) = region.header.slots.get(array) else { continue };
            if !matches!(program.config.layouts[layout], Layout::FixedArray(..)) { continue; }
            let Shape::Record(fields) = &self.offsets[value].1 else { continue };
            if fields.is_empty() || fields.len() > 32 { continue; }
            let mut sign = 0;
            let Some(fields) = fields.iter().enumerate().map(|(index, (name, shape))| {
                let scalar = match shape {
                    Shape::Word(Layout::I32) => { sign |= 1 << index; faux_runtime::Scalar::I32 }
                    Shape::Word(Layout::I64) => faux_runtime::Scalar::I64,
                    Shape::Word(Layout::Number(Number::Fix)) => faux_runtime::Scalar::Fix,
                    _ => return None,
                };
                Some((name.clone(), scalar))
            }).collect::<Option<Vec<_>>>() else { continue; };
            let words = self.reserve(3)?;
            let linked = ArrayPlace { shape: region::ArrayShape { resource: resource.clone(), field: field.clone(), fields }, words, sign };
            for slot in [root, array, element] { self.array_places.insert(slot.clone(), linked.clone()); }
        }
        Ok(())
    }

    #[cfg(feature = "region-v2")]
    fn link_component_places(&mut self, region: &Region) -> Result<(), LinkError> {
        let operands: Vec<_> = region.steps.iter().map(|step| serde_json::to_value(&step.op).unwrap()).collect();
        let parameter = |slot: &str| region.header.signature.params.iter().any(|(name, _)| name == slot);
        for (bind, step) in region.steps.iter().enumerate() {
            let (root, component) = match &step.op {
                Op::Component(root, _, component) | Op::EntityComponent(root, _, component, _) => (root, component),
                _ => continue,
            };
            if parameter(root) { continue; }
            let mut users = operands.iter().enumerate().filter(|(index, encoded)| *index != bind && mentions(encoded, root));
            let Some((project, _)) = users.next() else { continue };
            if users.next().is_some() { continue; }
            let Op::Field(place, source, field) = &region.steps[project].op else { continue };
            if source != root || place == root || parameter(place) || !matches!(self.offsets[place].1, Shape::Word(_)) {
                continue;
            }
            if !region.steps.iter().zip(&operands).enumerate().all(|(index, (step, encoded))|
                index == project || !mentions(encoded, place) || matches!(&step.op,
                    Op::Read(value, target) | Op::Write(target, value) if target == place && value != place))
            { continue; }
            for slot in [root, place] {
                let words = self.reserve(2)?;
                self.component_places.insert(slot.clone(), ComponentPlace { component: component.clone(), field: field.clone(), words });
            }
        }
        Ok(())
    }

    fn reserve(&mut self, width: u32) -> Result<u32, LinkError> {
        let offset = self.width;
        self.width = self.width.checked_add(width).filter(|size| *size < 1_000_000).ok_or_else(|| reject("帧太大"))?;
        Ok(offset)
    }

    fn bind(&mut self, slot: &str, new: PlaceKind) -> Result<bool, LinkError> {
        match self.kinds.entry(slot.into()) {
            Entry::Vacant(entry) => { entry.insert(new); Ok(true) }
            Entry::Occupied(entry) if *entry.get() == new => Ok(false),
            _ => Err(reject("同一格混用局部和世界位置")),
        }
    }
    fn where_is(&self, slot: &str) -> Result<PlaceKind, LinkError> {
        self.kinds.get(slot).copied().ok_or_else(|| reject(format!("未绑定位置 {slot}")))
    }
    fn layout(&self, slot: &str) -> Result<&Layout, LinkError> {
        match &self.offsets[slot].1 {
            Shape::Word(layout) => Ok(layout),
            _ => Err(reject(format!("非标量格 {slot}"))),
        }
    }
}

fn mentions(value: &Value, id: &str) -> bool {
    match value {
        Value::String(value) => value == id,
        Value::Array(values) => values.iter().any(|value| mentions(value, id)),
        Value::Object(values) => values.values().any(|value| mentions(value, id)),
        _ => false,
    }
}

#[cfg(feature = "region-v2")]
fn resource_fields(region: &Region, slots: &Slots) -> Names<(String, Option<String>)> {
    let operands: Vec<_> = region.steps.iter().map(|step| serde_json::to_value(&step.op).unwrap()).collect();
    let parameter = |slot: &str| region.header.signature.params.iter().any(|(name, _)| name == slot);
    let mut roots = BTreeMap::new();
    let mut fields = Names::new();
    for (index, step) in region.steps.iter().enumerate() {
        let Op::Resource(dst, resource) = &step.op else { continue };
        if !parameter(dst) && region.steps.iter().zip(&operands).enumerate().all(|(other, (step, encoded))|
            other == index || !mentions(encoded, dst) || matches!(&step.op, Op::Field(field, src, _) if src == dst && field != dst))
        {
            roots.insert(dst, resource);
        }
        if !parameter(dst) && (matches!(slots.offsets[dst].1, Shape::Word(_))
            || matches!(&slots.offsets[dst].1, Shape::Record(fields) if fields.is_empty()))
            && region.steps.iter().zip(&operands).enumerate().all(|(other, (step, encoded))|
                other == index || !mentions(encoded, dst) || matches!(&step.op, Op::Read(out, place) if place == dst && out != dst))
        {
            fields.insert(dst.clone(), (resource.clone(), None));
        }
    }
    for (index, step) in region.steps.iter().enumerate() {
        let Op::Field(dst, src, field) = &step.op else { continue };
        let Some(resource) = roots.get(src) else { continue };
        if !parameter(dst) && matches!(slots.offsets[dst].1, Shape::Word(_))
            && region.steps.iter().zip(&operands).enumerate().all(|(other, (step, encoded))|
                other == index || !mentions(encoded, dst) || matches!(&step.op,
                    Op::Read(out, place) | Op::Write(place, out) if place == dst && out != dst))
        {
            fields.insert(dst.clone(), ((*resource).clone(), Some(field.clone())));
        }
    }
    fields
}

fn optional_entity_tag(tag: &str) -> u64 {
    match tag { "none" => 0, "some" => 1, _ => unreachable!() }
}

pub(super) fn link(program: &Program, root: &str, places: bool) -> Result<Image, LinkError> {
    let mut reachable = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    let mut depths = Names::new();
    collect(program, root, &mut visiting, &mut reachable, &mut depths)?;
    let root_params = &program.regions[root].header.signature.params;
    let has_places = root_params.iter().any(|(_, ty)| !matches!(ty, Ty::Value(_)));
    if has_places && (!places || root_params.iter().any(|(_, ty)| !matches!(ty, Ty::Value(_) | Ty::Inout(_) | Ty::ReadOnly(_)))) {
        return Err(reject("根入口不接受位置实参"));
    }
    let layouts = reachable.iter().map(|name| Ok((name.clone(), Slots::new(program, &program.regions[name])?)))
        .collect::<Result<Names<_>, LinkError>>()?;
    let stride = layouts.values().map(|slots| slots.width).max().unwrap().max(1);
    let depth = depths[root];
    if u64::from(stride) * u64::from(depth) > 1_000_000 { return Err(reject("调用窗口太大")); }
    let (result, result_words) = result_layout(program, &program.regions[root].header.signature.result)?;
    let params = program.regions[root].header.signature.params.iter().map(|(id, _)| layouts[root].offsets[id].clone()).collect();
    let params: Vec<(_, Shape)> = params;
    if params.iter().zip(root_params).any(|((_, shape), (_, ty))| matches!(ty, Ty::Value(_)) && shape.contains_frozen_text()) {
        return Err(reject("根入口不接受文本实参"));
    }
    let place_params = if has_places { root_params.iter().map(|(_, ty)| !matches!(ty, Ty::Value(_))).collect() } else { vec![] };
    let registry = program.config.layouts.values().filter_map(|layout| match layout {
        Layout::RegistryId(entries) => Some(entries.iter().cloned()),
        _ => None,
    }).flatten().collect();
    let variants = program.config.layouts.values().filter_map(|layout| match layout {
        Layout::Sum(cases) => Some(cases.keys().cloned()),
        _ => None,
    }).flatten().collect();
    let mut linker = Linker { image: Image { code: vec![], sites: vec![], hosts: vec![], entries: [0; 2],
        stride, depth, params, result, result_words, place_params, registry, variants, frozen: Vec::new(), texts: Vec::new(),
        #[cfg(feature = "region-v2")]
        region_fields: Vec::new(),
        #[cfg(feature = "region-v2")]
        region_arrays: Vec::new(),
        #[cfg(feature = "region-v2")]
        region_queries: false,
    }, entries: BTreeMap::new(), transfers: vec![] };
    for region in reachable {
        let header = &program.regions[&region].header;
        if matches!(shape(&program.config.layouts, &header.signature.result)?, Shape::Array) {
            return Err(reject(format!("{region}: 调用窗口不支持数组结果")));
        }
        for metered in [false, true] {
            let owned = metered || header.owner.is_some();
            if !linker.entries.contains_key(&(region.clone(), owned)) {
                linker.entries.insert((region.clone(), owned), linker.pc());
                linker.region(program, &region, owned, &layouts)?;
            }
        }
    }
    for (index, callee) in linker.transfers {
        let entry = linker.entries[&callee];
        let code = &mut linker.image.code;
        let call = &code[index];
        let tail = Some(call.opcode) == opcode("LibraryTailWord");
        if (tail || Some(call.opcode) == opcode("LibraryCallWord"))
            && program.regions[&callee.0].header.owner.is_none()
            && let Some(leaf) = code.get(entry as usize..entry as usize + WORD_LEAF.len())
            && word_leaf(leaf, call.bits)
        {
            code[index].opcode = opcode(if tail { "LibraryTailLeaf" } else { "LibraryCallLeaf" }).unwrap();
        } else if tail && call.flags == 1 && call.right == call.bits {
            code[index].opcode = opcode("LibraryTailSameMetered").unwrap();
        }
        code[index].imm = entry.into();
    }
    for inherited in [false, true] {
        linker.image.entries[usize::from(inherited)] = linker.entries[&(root.into(), inherited || program.regions[root].header.owner.is_some())];
    }
    Ok(linker.image)
}

fn result_layout(program: &Program, id: &str) -> Result<(Option<Layout>, Option<Shape>), LinkError> {
    match shape(&program.config.layouts, id)? {
        Shape::Word(layout) => Ok((Some(layout), None)),
        Shape::FrozenText => Ok((Some(Layout::Text), None)),
        Shape::Record(fields) if fields.is_empty() => Ok((None, None)),
        result @ (Shape::Record(_) | Shape::Sum(..) | Shape::OptionalWord(_)) => Ok((Some(program.config.layouts[id].clone()), Some(result))),
        _ => Err(reject("根返回不支持该布局")),
    }
}

fn collect(program: &Program, name: &str, active: &mut BTreeSet<String>, done: &mut BTreeSet<String>, depths: &mut Names<u32>) -> Result<u32, LinkError> {
    if done.contains(name) { return Ok(depths[name]); }
    if !active.insert(name.into()) { return Err(reject("不支持递归调用图")); }
    let region = program.regions.get(name).ok_or_else(|| reject(format!("区域不存在：{name}")))?;
    let mut depth = 1;
    for step in &region.steps {
        let target = match &step.op {
            Op::Call(_, callee, _) => callee,
            Op::Next(..) => region.header.lower.as_ref().unwrap(),
            _ => continue,
        };
        depth = depth.max(1 + collect(program, target, active, done, depths)?);
    }
    active.remove(name);
    done.insert(name.into());
    depths.insert(name.into(), depth);
    Ok(depth)
}

struct Linker {
    image: Image, entries: BTreeMap<(String, bool), u32>,
    transfers: Vec<(usize, (String, bool))>,
}

fn field_word(slots: &Slots, slot: &str, field: &str, base: u32) -> Result<u32, LinkError> {
    let Shape::Record(fields) = &slots.offsets[slot].1 else { return Err(reject("非平铺记录投影")); };
    Ok(base + fields.iter().take_while(|(name, _)| name != field).map(|(_, shape)| shape.width()).sum::<u32>())
}

fn materialized_places(region: &Region, slots: &Slots, leaders: &BTreeSet<Site>) -> Result<BTreeSet<String>, LinkError> {
    let mut direct = slots.local.clone();
    let mut materialized = BTreeSet::new();
    for step in &region.steps {
        if leaders.contains(&step.site) { direct.clone_from(&slots.local); }
        match &step.op {
            Op::Field(dst, src, field) if slots.where_is(src)? == PlaceKind::Frame => {
                if let Some(&base) = direct.get(src) {
                    let word = field_word(slots, src, field, base)?;
                    direct.insert(dst.clone(), word);
                } else {
                    materialized.insert(src.clone());
                    direct.remove(dst);
                }
            }
            Op::IntegerRepr(dst, src) if slots.where_is(src)? == PlaceKind::Frame => {
                if let Some(&word) = direct.get(src) { direct.insert(dst.clone(), word); }
                else { materialized.insert(src.clone()); direct.remove(dst); }
            }
            Op::Index(dst, src, _) | Op::Case(dst, src, _) if slots.where_is(src)? == PlaceKind::Frame => {
                if !direct.contains_key(src) { materialized.insert(src.clone()); }
                direct.remove(dst);
            }
            Op::Read(_, place) | Op::Write(place, _) if slots.where_is(place)? == PlaceKind::Frame => {
                if !direct.contains_key(place) { materialized.insert(place.clone()); }
            }
            _ => {}
        }
    }
    Ok(materialized)
}

impl Linker {
    fn pc(&self) -> u32 { self.image.code.len().try_into().unwrap() }

    fn region(&mut self, program: &Program, name: &str, owned: bool, all: &Names<Slots>) -> Result<(), LinkError> {
        let region = &program.regions[name];
        let start = self.image.code.len();
        let slots = &all[name];
        let loc = |id: &str| slots.offsets[id].0;
        let shape = |id: &str| &slots.offsets[id].1;
        let registry_map = |id: &str| {
            let ty = region.header.slots.get(id).or_else(|| region.header.signature.params.iter()
                .find(|(name, _)| name == id).map(|(_, ty)| ty)).unwrap();
            matches!(ty, Ty::Inout(layout) | Ty::ReadOnly(layout)
                if matches!(&program.config.layouts[layout], Layout::Map(key, item)
                    if matches!(program.config.layouts[key], Layout::RegistryId(_)) && program.config.layouts[item] == Layout::I32))
        };
        let mut targets = BTreeMap::new();
        let mut branches = Vec::new();
        let leaders: BTreeSet<Site> = region.steps.iter().flat_map(|step| branch_targets(&step.op))
            .map(|label| label.parse().unwrap()).collect();
        let materialized = materialized_places(region, slots, &leaders)?;
        #[cfg(feature = "region-v2")]
        let resource_region = resource_fields(region, slots);
        let mut direct = slots.local.clone();
        let first = &region.steps[0].site;
        let mut originals = Vec::new();
        for (id, &original) in &slots.original {
            if slots.place_slots.contains(id) { originals.push((original, loc(id), false)); }
            else { self.copy(first, original, loc(id), shape(id))?; }
        }
        if !originals.is_empty() {
            self.emit("LibraryHost", first, Instruction::default(), Some(Host::PlaceWindow(originals)))?;
        }
        for (index, step) in region.steps.iter().enumerate() {
            let site = &step.site;
            if leaders.contains(site) { direct.clone_from(&slots.local); }
            let mut body = site.clone();
            let mut host = None;
            let mut ins = Instruction::default();
            targets.insert(site.clone(), self.pc());
            let handler = match &step.op {
                Op::Int(dst, value) => { ins.dst = loc(dst); ins.imm = *value as u64; ins.flags = 1; "Int".into() }
                Op::Const(dst, value) => {
                    // 常量值按目标格布局平铺成字：每个字发一条 `Int`。空布局只需一个 `Mark`。
                    let target = shape(dst).clone();
                    if matches!(target, Shape::Array | Shape::PlaceOnly) {
                        return Err(reject(format!("{name}:{site} 常量不支持数组或纯位置布局")));
                    }
                    if target.width() == 0 { "Mark".into() } else {
                        let mut words = vec![0; target.width() as usize];
                        encode_value(&target, value, &mut words, &self.image.registry, Some(&mut self.image.texts))
                            .ok_or_else(|| reject(format!("{name}:{site} 常量值不合布局")))?;
                        for (offset, word) in words.into_iter().enumerate() {
                            self.emit("Int", site, Instruction { dst: loc(dst) + offset as u32, imm: word, flags: 1, ..Default::default() }, None)?;
                        }
                        continue;
                    }
                }
                Op::Add(dst, left, right) | Op::Add64(dst, left, right) | Op::Less(dst, left, right) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right);
                    match step.op { Op::Add(..) => "Add", Op::Add64(..) => "Add64", _ => "Less" }.into()
                }
                Op::Arithmetic32(dst, kind, left, right) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right);
                    if *kind == IntArithmetic::Rem && !leaders.contains(site)
                        && let Some(previous) = index.checked_sub(1)
                        && let Op::Int(constant, divisor) = &region.steps[previous].op
                        && constant == right && *divisor > 0 {
                        ins.imm = *divisor as u64;
                        ins.bits = u32::MAX / *divisor as u32;
                        "LibraryRemPositive".into()
                    } else { format!("{kind:?}_i32_Check") }
                }
                Op::Numeric(dst, kind, left, right) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right);
                    let layout = slots.layout(left)?;
                    let (tag, policy) = numeric(layout)?;
                    if !kind.comparison() && let Some(number @ (Number::F32 | Number::F64)) = Number::of(layout) {
                        host = Some(Host::Float(FloatOp::Binary(number, *kind)));
                    }
                    let pow2 = if tag == "fix" && *kind == NumericOp::Div && index >= 2
                        && !leaders.contains(site) && !leaders.contains(&region.steps[index - 1].site) {
                        match (&region.steps[index - 1].op, &region.steps[index - 2].op) {
                            (Op::Convert(output, source), Op::Int(input, value)) if output == right && source == input =>
                                u32::try_from(*value).ok().filter(|value| value.is_power_of_two()),
                            _ => None,
                        }
                    } else { None };
                    if let Some(value) = pow2 {
                        ins.bits = value.trailing_zeros(); "LibraryDivFixPow2".into()
                    } else if kind.comparison() || policy.is_empty() { format!("{kind:?}_{tag}") }
                    else {
                        let wider = kind.shift() && matches!(Number::of(slots.layout(right)?), Some(Number::Integer { signed:false, bits:64, .. }));
                        format!("{kind:?}_{tag}_{policy}{}", if wider { "_U64Count" } else { "" })
                    }
                }
                Op::Convert(dst, src) => {
                    ins.dst = loc(dst); ins.left = loc(src);
                    let source = slots.layout(src)?;
                    let target = slots.layout(dst)?;
                    let (from, _) = numeric(source)?;
                    let (to, policy) = numeric(target)?;
                    if let (Some(src @ (Number::F32 | Number::F64)), Some(dst @ (Number::F32 | Number::F64))) =
                        (Number::of(source), Number::of(target)) {
                        host = Some(Host::Float(FloatOp::Convert(src, dst)));
                    }
                    if matches!((from.as_str(), to.as_str(), policy), ("fix", "i32", "Check") | ("i32", "fix", "")) || policy.is_empty() {
                        format!("Convert_{from}_{to}")
                    } else { format!("Convert_{from}_{to}_{policy}") }
                }
                Op::Copy(dst, src) | Op::Local(dst, src) | Op::ReadOnlyLocal(dst, src) => {
                    if slots.place_slots.contains(src) { return Err(reject("位置格不能作为平铺值复制")); }
                    let local = slots.local.get(dst).copied().filter(|_| !matches!(step.op, Op::Copy(..)));
                    self.copy(site, local.unwrap_or(loc(dst)), loc(src), shape(src))?;
                    if let Some(base) = local {
                        if !materialized.contains(dst) { continue; }
                        ins.dst = loc(dst); ins.imm = base.into(); ins.flags = 1;
                        "Int".into()
                    } else { continue; }
                }
                Op::PackRecord(dst, fields) => {
                    let Shape::Record(layout) = shape(dst) else { unreachable!() };
                    let mut offset = loc(dst);
                    for (field, child) in layout {
                        self.copy(site, offset, loc(&fields[field]), child)?;
                        offset += child.width();
                    }
                    if !layout.is_empty() { continue; }
                    "Mark".into()
                }
                Op::Resource(dst, id) => {
                    let check_unit = region.steps.get(index + 1).is_some_and(|read| !leaders.contains(&read.site)
                        && matches!(&read.op, Op::Read(out, src) if src == dst
                            && matches!(shape(out), Shape::Record(fields) if fields.is_empty())));
                    host = Some(Host::Resource { dst: loc(dst), id: id.clone(), check_unit });
                    "LibraryHost".into()
                }
                Op::Component(dst, _, id) | Op::EntityComponent(dst, _, id, _) => {
                    let born = match &step.op {
                        Op::Component(_, born, _) => EntitySource::Literal(*born),
                        Op::EntityComponent(_, entity, _, _) => EntitySource::Slot(loc(entity)),
                        _ => unreachable!(),
                    };
                    host = Some(Host::Component { dst: loc(dst), born, id: id.clone() });
                    "LibraryHost".into()
                }
                Op::Destroy(entity) => {
                    host = Some(Host::Destroy(loc(entity)));
                    "LibraryHost".into()
                }
                Op::ProbeComponentPlace(dst, entity, id, _, end) => {
                    host = Some(Host::ProbeComponentPlace { dst: loc(dst), born: loc(entity), id: id.clone() });
                    branches.push((self.pc(), end.parse().unwrap(), None));
                    "LibraryHost".into()
                }
                Op::ProbeComponent(dst, entity, id) => {
                    if !shape(dst).flat_world_value() { return Err(reject("组件探测仅支持平铺值")); }
                    host = Some(Host::ProbeComponentValue { dst: loc(dst), born: loc(entity), id: id.clone(), shape: shape(dst).clone() });
                    "LibraryHost".into()
                }
                Op::Emit(layout, src) => {
                    if !shape(src).world_record() { return Err(reject("事件载荷需要单字字段")); }
                    let Shape::Record(fields) = shape(src) else { unreachable!() };
                    host = Some(Host::Emit { src: loc(src), layout: layout.clone(), fields: fields.clone() });
                    "LibraryHost".into()
                }
                Op::OpenQuery(dst, terms, pairs) => {
                    let mut required = Vec::new();
                    let mut optional = Vec::new();
                    let mut without = Vec::new();
                    for (component, access) in terms {
                        match access {
                            QueryAccess::Read | QueryAccess::Write => required.push(component.clone()),
                            QueryAccess::Without => without.push(component.clone()),
                            QueryAccess::Optional => optional.push(component.clone()),
                        }
                    }
                    host = Some(Host::OpenQuery { dst: loc(dst), required, optional, without, pairs: *pairs });
                    "LibraryHost".into()
                }
                Op::OpenFrozen(dst, layout, rows) => {
                    ins.dst = loc(dst);
                    ins.imm = self.image.frozen.len() as u64;
                    self.image.frozen.push(rows.len() as u64);
                    if region.steps.iter().any(|step| matches!(&step.op, Op::AdvanceFrozen(cursor, Some(_), _) if cursor == dst)) {
                        let shape = shape_row(program, layout)?;
                        let width = shape.width() as usize;
                        let mut words = vec![0; width];
                        for row in rows {
                            encode_value(&shape, row, &mut words, &self.image.registry, Some(&mut self.image.texts))
                                .ok_or_else(|| reject("冻结行不能编码"))?;
                            self.image.frozen.extend_from_slice(&words);
                        }
                    }
                    "LibraryOpenFrozen".into()
                }
                Op::AdvanceFrozen(cursor, dst, end) => {
                    ins.left = loc(cursor);
                    if let Some(dst) = dst { ins.dst = loc(dst); ins.bits = shape(dst).width(); }
                    branches.push((self.pc(), end.parse::<Site>().unwrap(), None));
                    "LibraryAdvanceFrozen".into()
                }
                Op::RegistryLookup(dst, key, rows) => {
                    let shape = shape(dst);
                    if matches!(shape, Shape::Array) { return Err(reject("冻结注册表不支持数组值")); }
                    let width = shape.width();
                    if rows.is_empty() { return Err(reject("空注册表没有可查找的编号")); }
                    ins.dst = loc(dst);
                    ins.left = loc(key);
                    ins.bits = width;
                    ins.imm = self.image.frozen.len() as u64;
                    let mut ordered: Vec<_> = rows.iter().map(|(key, row)| (self.image.registry.resolve(key).unwrap(), row)).collect();
                    ordered.sort_unstable_by_key(|(key, _)| *key);
                    self.image.frozen.push(ordered.len() as u64);
                    let mut words = vec![0; width as usize];
                    for (key, row) in ordered {
                        encode_value(shape, row, &mut words, &self.image.registry, Some(&mut self.image.texts)).ok_or_else(|| reject("冻结注册表行不能编码"))?;
                        self.image.frozen.push(key.into());
                        self.image.frozen.extend_from_slice(&words);
                    }
                    "LibraryRegistryLookup".into()
                }
                Op::OpenEntities(dst, keys) => {
                    host = Some(Host::OpenQuery { dst: loc(dst), required: keys.clone(), optional: vec![], without: vec![], pairs: false });
                    "LibraryHost".into()
                }
                Op::AdvanceEntity(dst, cursor) => {
                    host = Some(Host::AdvanceEntity { dst: loc(dst), cursor: loc(cursor) });
                    #[cfg(feature = "region-v2")]
                    {
                        self.image.region_queries = true;
                        ins.dst = loc(dst);
                        ins.left = loc(cursor);
                        self.emit("LibraryRegionEntity", &body, ins, host)?;
                        continue;
                    }
                    #[cfg(not(feature = "region-v2"))]
                    "LibraryHost".into()
                }
                Op::PackSum(dst, tag, src) if matches!(shape(dst), Shape::OptionalWord(_)) => {
                    let tag = optional_entity_tag(tag);
                    if tag != 0 { self.copy(site, loc(dst) + 1, loc(src), shape(src))?; }
                    else { self.emit("Int", site, Instruction { dst: loc(dst) + 1, flags: 1, ..Default::default() }, None)?; }
                    ins.dst = loc(dst); ins.flags = 1; ins.imm = tag;
                    "Int".into()
                }
                Op::PackSum(dst, tag, src) if matches!(shape(dst), Shape::Sum(..)) => {
                    let Shape::Sum(cases, max) = shape(dst) else { unreachable!() };
                    let tag = cases.iter().position(|(name, _)| name == tag).unwrap();
                    if shape(src).width() != 0 { self.copy(site, loc(dst) + 1, loc(src), shape(src))?; }
                    for index in shape(src).width()..*max {
                        self.emit("Int", site, Instruction { dst: loc(dst) + 1 + index, flags: 1, ..Default::default() }, None)?;
                    }
                    ins.dst = loc(dst); ins.flags = 1; ins.imm = tag as u64;
                    "Int".into()
                }
                Op::IsCase(dst, src, tag) if matches!(shape(src), Shape::OptionalWord(_)) => {
                    ins.dst = loc(dst); ins.left = loc(src); ins.imm = optional_entity_tag(tag);
                    "LibraryIsOptionalEntityCase".into()
                }
                Op::IsCase(dst, src, tag) if matches!(shape(src), Shape::Sum(..)) => {
                    let Shape::Sum(cases, _) = shape(src) else { unreachable!() };
                    ins.dst = loc(dst); ins.left = loc(src);
                    ins.imm = cases.iter().position(|(name, _)| name == tag).unwrap() as u64;
                    "LibraryIsOptionalEntityCase".into()
                }
                Op::Equal(dst, left, right, negate) if matches!(shape(left), Shape::OptionalWord(_)) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right); ins.imm = u64::from(*negate);
                    "LibraryEqualOptionalEntity".into()
                }
                Op::Equal(dst, left, right, negate) if matches!(shape(left), Shape::Word(Layout::RegistryId(_))) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right);
                    ins.imm = u64::from(*negate); ins.flags = 1;
                    "Equal".into()
                }
                Op::Equal(dst, left, right, negate) if matches!(shape(left), Shape::Sum(..) | Shape::Record(_)) => {
                    ins.dst = loc(dst); ins.left = loc(left); ins.right = loc(right);
                    ins.imm = u64::from(*negate); ins.bits = shape(left).width(); ins.flags = 1;
                    if ins.bits == 1 { "Equal" } else { "LibraryEqualWords" }.into()
                }
                Op::Case(dst, src, tag) if matches!(shape(src), Shape::OptionalWord(_))
                    && slots.where_is(src)? == PlaceKind::Frame => {
                    ins.dst = loc(dst); ins.left = loc(src); ins.imm = optional_entity_tag(tag);
                    if let Some(&word) = direct.get(src) { ins.left = word; ins.flags = 1; }
                    direct.remove(dst);
                    "LibraryOptionalEntityCase".into()
                }
                Op::Case(dst, src, tag) if matches!(shape(src), Shape::Sum(..))
                    && slots.where_is(src)? == PlaceKind::Frame => {
                    let Shape::Sum(cases, _) = shape(src) else { unreachable!() };
                    ins.dst = loc(dst); ins.left = loc(src);
                    ins.imm = cases.iter().position(|(name, _)| name == tag).unwrap() as u64;
                    if let Some(&word) = direct.get(src) { ins.left = word; ins.flags = 1; }
                    direct.remove(dst);
                    "LibraryOptionalEntityCase".into()
                }
                Op::AdvanceQuery(cursor, row, end) => {
                    let Ty::QueryCursor(terms, pairs) = &region.header.slots[cursor] else { unreachable!() };
                    let width = row.len() / if *pairs { 2 } else { 1 };
                    let accesses = terms.iter().map(|(_, access)| *access).filter(|access| *access != QueryAccess::Without);
                    let mut bindings = Vec::with_capacity(row.len());
                    for fields in row.chunks_exact(width) {
                        bindings.push(QueryBinding::Entity(fields[0].as_ref().map(|dst| loc(dst))));
                        for (dst, access) in fields[1..].iter().zip(accesses.clone()) {
                            bindings.push(if access == QueryAccess::Optional {
                                QueryBinding::Optional(dst.as_ref().map(|dst| {
                                    let Shape::OptionalWord(layout) = shape(dst) else { unreachable!() };
                                    (loc(dst), layout.clone())
                                }))
                            } else { QueryBinding::Place(dst.as_ref().map(|dst| loc(dst))) });
                        }
                    }
                    branches.push((self.pc(), end.parse::<Site>().unwrap(), None));
                    host = Some(Host::AdvanceQuery { cursor: loc(cursor), row: bindings, width });
                    #[cfg(feature = "region-v2")]
                    if !pairs && row[1..].iter().all(Option::is_none) {
                        self.image.region_queries = true;
                        ins.left = loc(cursor);
                        if let Some(dst) = &row[0] { ins.dst = loc(dst); ins.flags = 1; }
                        self.emit("LibraryRegionQuery", &body, ins, host)?;
                        continue;
                    }
                    "LibraryHost".into()
                }
                Op::Field(dst, src, field) => {
                    ins.dst = loc(dst); ins.left = loc(src);
                    if slots.where_is(src)? == PlaceKind::World {
                        host = Some(Host::Field { dst: ins.dst, src: ins.left, field: field.clone() });
                        "LibraryHost".into()
                    } else {
                        let field = field_word(slots, src, field, 0)?;
                        if let Some(&base) = direct.get(src) {
                            let word = base + field;
                            direct.insert(dst.clone(), word);
                            if !materialized.contains(dst) { continue; }
                            ins.imm = word.into(); ins.flags = 1;
                            "Int".into()
                        } else {
                            direct.remove(dst);
                            ins.imm = field.into(); "LibraryField".into()
                        }
                    }
                }
                Op::IntegerRepr(dst, src) if slots.where_is(src)? == PlaceKind::Frame => {
                    ins.dst = loc(dst);
                    ins.flags = 1;
                    if let Some(&word) = direct.get(src) {
                        direct.insert(dst.clone(), word);
                        if !materialized.contains(dst) { continue; }
                        ins.imm = word.into();
                        "Int".into()
                    } else {
                        direct.remove(dst);
                        ins.left = loc(src);
                        "Copy".into()
                    }
                }
                Op::Index(dst, src, index) => {
                    ins.dst = loc(dst); ins.left = loc(src); ins.right = loc(index);
                    if slots.where_is(src)? == PlaceKind::World {
                        let Some(Number::Integer { bits, signed, .. }) = Number::of(slots.layout(index)?) else {
                            unreachable!()
                        };
                        host = Some(Host::Index { dst: ins.dst, src: ins.left, index: ins.right, bits: bits.into(), signed });
                        "LibraryHost".into()
                    } else {
                        if slots.layout(index)? != &Layout::I32 { return Err(reject("帧内数组下标非 i32")); }
                        if !matches!(shape(src), Shape::Array) { return Err(reject("非平铺数组投影")); }
                        let base = direct.get(src).copied();
                        direct.remove(dst);
                        if let Some(base) = base { ins.left = base; "LibraryIndexStatic".into() }
                        else { "LibraryIndex".into() }
                    }
                }
                Op::ProbeIndex(dst, src, key) if registry_map(src) && slots.where_is(src)? == PlaceKind::World => {
                    if !matches!(shape(dst), Shape::OptionalWord(Layout::I32)) {
                        return Err(reject("注册表映射探测需要可选 i32 结果"));
                    }
                    host = Some(Host::ProbeRegistryWord { dst: loc(dst), src: loc(src), key: loc(key) });
                    "LibraryHost".into()
                }
                Op::Put(dst, key, src) if registry_map(dst) && slots.where_is(dst)? == PlaceKind::World => {
                    host = Some(Host::PutRegistryWord { dst: loc(dst), key: loc(key), src: loc(src) });
                    "LibraryHost".into()
                }
                Op::Read(dst, src) => {
                    ins.dst = loc(dst); ins.left = loc(src);
                    if slots.where_is(src)? == PlaceKind::World {
                        if matches!(shape(dst), Shape::Array) {
                            let ty = region.header.slots.get(dst).or_else(|| region.header.signature.params.iter()
                                .find(|(id, _)| id == dst).map(|(_, ty)| ty)).unwrap();
                            let Ty::Value(layout) = ty else { unreachable!() };
                            if !matches!(&program.config.layouts[layout], Layout::Array(item) if program.config.layouts[item] == Layout::I32) {
                                return Err(reject(format!("{name}:{site} 世界数组只支持逐元素访问 {dst}")));
                            }
                        }
                        if !matches!(shape(dst), Shape::Word(_) | Shape::OptionalWord(_) | Shape::Array) && !shape(dst).world_record()
                            && !matches!(shape(dst), Shape::Sum(..) if shape(dst).flat_world_value()) {
                            return Err(reject(format!("{name}:{site} 不支持该世界值整体读 {dst}")));
                        }
                        host = Some(Host::Read { dst: ins.dst, src: ins.left, shape: shape(dst).clone() });
                        "LibraryHost".into()
                    } else if matches!(shape(dst), Shape::OptionalWord(_)) {
                        if let Some(&word) = direct.get(src) { ins.left = word; ins.flags = 1; }
                        "LibraryReadOptionalEntity".into()
                    } else if shape(dst).width() == 0 {
                        "Mark".into()
                    } else if matches!(shape(dst), Shape::Record(_) | Shape::Sum(..)) {
                        ins.bits = shape(dst).width();
                        if let Some(&word) = direct.get(src) { ins.left = word; ins.flags = 1; }
                        "LibraryReadRecord".into()
                    } else {
                        if !matches!(shape(dst), Shape::FrozenText) { slots.layout(dst)?; }
                        if let Some(&word) = direct.get(src) { ins.left = word; ins.flags = 1; "Copy".into() }
                        else { "LibraryRead".into() }
                    }
                }
                Op::Write(dst, src) => {
                    ins.dst = loc(dst); ins.left = loc(src);
                    if slots.where_is(dst)? == PlaceKind::World {
                        host = if let Shape::Record(fields) = shape(src) && shape(src).world_record() {
                            Some(Host::WriteRecord { dst: ins.dst, src: ins.left, fields: fields.clone() })
                        } else if matches!(shape(src), Shape::Sum(cases, _) if cases.iter().all(|(_, child)| matches!(child, Shape::Word(_)) || matches!(child, Shape::Record(fields) if fields.is_empty()))) {
                            Some(Host::WriteTagged { dst: ins.dst, src: ins.left, shape: shape(src).clone() })
                        } else {
                            slots.layout(src)?;
                            Some(Host::Write { dst: ins.dst, src: ins.left })
                        };
                        "LibraryHost".into()
                    } else {
                        if let Shape::OptionalWord(_) | Shape::Sum(..) = shape(src) {
                            if !slots.local.contains_key(dst) || region.steps.iter().zip(region.steps.iter().map(|item| serde_json::to_value(&item.op).unwrap())).any(|(item, encoded)|
                                mentions(&encoded, dst) && !matches!(&item.op,
                                    Op::Local(place, _) | Op::Read(_, place) | Op::Write(place, _) if place == dst))
                            { return Err(reject("和型覆盖只接受不逃逸的局部根")); }
                            self.copy(site, direct[dst], loc(src), shape(src))?;
                            continue;
                        } else {
                            slots.layout(src)?;
                            if let Some(&word) = direct.get(dst) { ins.dst = word; ins.flags = 1; "Copy".into() }
                            else { "LibraryWrite".into() }
                        }
                    }
                }
                Op::Call(dst, _, args) | Op::Next(dst, args) => {
                    let (callee, next) = match &step.op {
                        Op::Call(_, callee, _) => (callee, false),
                        _ => (region.header.lower.as_ref().unwrap(), true),
                    };
                    let mut word = None;
                    let mut places = Vec::new();
                    let params = &program.regions[callee].header.signature.params;
                    for (id, ty) in params {
                        let source = if let Some(src) = args.get(id) { loc(src) }
                            else if next { slots.original[id] } else { unreachable!() };
                        let target = all[callee].offsets[id].0;
                        if matches!(ty, Ty::Inout(_) | Ty::ReadOnly(_)) {
                            if let Some(src) = args.get(id) && slots.where_is(src)? != PlaceKind::World {
                                return Err(reject("调用窗口不接受帧内位置实参"));
                            }
                            places.push((self.image.stride + target, source, matches!(ty, Ty::Inout(_))));
                        }
                        else if params.len() == 1 && matches!(all[callee].offsets[id].1, Shape::Word(_)) { word = Some((source, target)); }
                        else { self.copy(site, self.image.stride + target, source, &all[callee].offsets[id].1)?; }
                    }
                    if !places.is_empty() {
                        self.emit("LibraryHost", site, Instruction::default(), Some(Host::PlaceWindow(places)))?;
                    }
                    self.transfers.push((self.pc() as usize, (callee.clone(), owned || program.regions[callee].header.owner.is_some())));
                    ins.dst = loc(dst); ins.left = self.image.stride;
                    if let Some((source, target)) = word {
                        ins.right = source; ins.bits = target; ins.flags = u32::from(owned);
                        if region.steps.get(index + 1).is_some_and(|step| matches!(&step.op, Op::Return(src) if src == dst)) {
                            "LibraryTailWord".into()
                        } else { "LibraryCallWord".into() }
                    } else {
                        ins.flags = 6 + u32::from(owned);
                        "Call".into()
                    }
                }
                Op::Branch(test, yes, no) => {
                    ins.left = loc(test);
                    branches.push((self.pc(), yes.parse::<Site>().unwrap(), Some(no.parse::<Site>().unwrap())));
                    "Branch".into()
                }
                Op::Jump(target) | Op::Back(target) => {
                    branches.push((self.pc(), target.parse::<Site>().unwrap(), None));
                    ins.flags = u32::from(owned);
                    if matches!(step.op, Op::Back(..)) { "Back" } else { "Jump" }.into()
                }
                Op::Builtin(dst, builtin, args, charged) => {
                    if *charged {
                        body.ordinal += 1;
                        self.emit("Back", &body, Instruction { imm: u64::from(self.pc()) + 1,
                            flags: u32::from(owned), ..Default::default() }, None)?;
                        body.ordinal += 1;
                    }
                    if args.iter().any(|id| slots.place_slots.contains(id)) { return Err(reject("宿主内建有位置实参")); }
                    let layout = slots.layout(dst)?;
                    if let Some(name) = numeric_builtin(*builtin, layout) {
                        if name == "LibraryAbs_f32" { host = Some(Host::Float(FloatOp::AbsF32)); }
                        ins.dst = loc(dst);
                        ins.left = loc(&args[0]);
                        if let Some(right) = args.get(1) { ins.right = loc(right); }
                        if let Some(high) = args.get(2) { ins.bits = loc(high); }
                        name
                    } else {
                        host = Some(Host::Builtin { op: step.op.clone(), dst: loc(dst), result: layout.clone(),
                            args: args.iter().map(|id| Ok((loc(id), slots.layout(id)?.clone()))).collect::<Result<_, LinkError>>()? });
                        "LibraryHost".into()
                    }
                }
                Op::Return(src) => {
                    ins.left = loc(src);
                    if shape(src).width() > 1 || matches!(shape(src), Shape::Sum(..))
                        || matches!(shape(src), Shape::Record(fields) if !fields.is_empty()) {
                        ins.bits = shape(src).width();
                        "LibraryReturnWords".into()
                    } else {
                        ins.flags = 1;
                        "Return".into()
                    }
                }
                Op::Charge(_) => { ins.flags = 1; ins.imm = u64::from(self.pc()) + 1; "Back".into() }
                Op::ChargeNext => { body.ordinal += 1; ins.flags = 1; ins.imm = u64::from(self.pc()) + 1; "Back".into() }
                Op::Yield => "Yield".into(),
                Op::Todo => "Todo".into(),
                Op::Mark => "Mark".into(),
                op => return Err(reject(format!("{name}:{site} 未支持操作 {op:?}"))),
            };
            #[cfg(feature = "region-v2")]
            let handler = if handler == "LibraryHost" {
                let access = match &step.op {
                    Op::Resource(dst, _) if resource_region.get(dst).is_some_and(|(_, field)| field.is_none()) =>
                        Some((dst, "LibraryRegionBind")),
                    Op::Field(dst, _, _) => Some((dst, "LibraryRegionProject")),
                    Op::Read(dst, src) => Some((src, if shape(dst).width() == 0 { "LibraryRegionReadUnit" } else { "LibraryRegionRead" })),
                    Op::Write(dst, _) => Some((dst, "LibraryRegionWrite")),
                    _ => None,
                };
                let component = match &step.op {
                    Op::Component(dst, ..) | Op::EntityComponent(dst, ..) => slots.component_places.get(dst).map(|place| {
                        ins.dst = place.words;
                        match &step.op {
                            Op::Component(_, born, _) => { ins.bits = *born as u32; ins.sign = (*born >> 32) as u32; }
                            Op::EntityComponent(_, entity, _, _) => { ins.left = loc(entity); ins.flags = 1; }
                            _ => unreachable!(),
                        }
                        (place, "LibraryRegionComponentBind")
                    }),
                    Op::Field(dst, src, _) => slots.component_places.get(dst).map(|place| {
                        ins.dst = place.words;
                        ins.right = slots.component_places[src].words;
                        (place, "LibraryRegionComponentProject")
                    }),
                    Op::Read(_, src) => slots.component_places.get(src).map(|place| {
                        ins.right = place.words;
                        (place, "LibraryRegionComponentRead")
                    }),
                    Op::Write(dst, _) => slots.component_places.get(dst).map(|place| {
                        ins.right = place.words;
                        (place, "LibraryRegionComponentWrite")
                    }),
                    _ => None,
                };
                let array = match &step.op {
                    Op::Resource(dst, _) => slots.array_places.get(dst).map(|place| (place, "LibraryRegionArrayBind")),
                    Op::Field(dst, ..) => slots.array_places.get(dst).map(|place| (place, "LibraryRegionArrayProject")),
                    Op::Index(dst, ..) => slots.array_places.get(dst).map(|place| {
                        let Some(Host::Index { bits, signed, .. }) = &host else { unreachable!() };
                        ins.bits = *bits; ins.sign = u32::from(*signed); ins.dst = place.words;
                        (place, "LibraryRegionArrayIndex")
                    }),
                    Op::Write(dst, _) => slots.array_places.get(dst).map(|place| {
                        ins.dst = place.words; ins.sign = place.sign;
                        (place, "LibraryRegionArrayWrite")
                    }),
                    _ => None,
                };
                if let Some((place, operation)) = array {
                    let index = self.image.region_arrays.iter().position(|shape| shape == &place.shape).unwrap_or_else(|| {
                        self.image.region_arrays.push(place.shape.clone()); self.image.region_arrays.len() - 1
                    });
                    ins.imm = index as u64;
                    operation.into()
                } else if let Some((place, operation)) = component {
                    let field = (place.component.clone(), Some(place.field.clone()), true, 1);
                    ins.imm = self.region_field(field);
                    operation.into()
                } else if let Some((place, operation)) = access && let Some((resource, field)) = resource_region.get(place) {
                    ins.imm = self.region_field((resource.clone(), field.clone(), false, shape(place).width() as usize));
                    operation.into()
                } else { handler }
            } else { handler };
            self.emit(&handler, &body, ins, host)?;
        }
        for (pc, yes, no) in &branches {
            let entry = &mut self.image.code[*pc as usize];
            entry.imm = targets[yes].into();
            if let Some(no) = no { entry.right = targets[no]; }
        }
        for (pc, yes, no) in branches {
            let target = targets[&yes];
            let code = &self.image.code;
            let fused = Some(code[pc as usize].opcode) == opcode("Back")
                && matches!(code.get(target as usize..target as usize + 2), Some([less, branch])
                    if Some(less.opcode) == opcode("Less") && Some(branch.opcode) == opcode("Branch") && less.dst == branch.left);
            if !fused { continue; }
            let less = target as usize;
            let body = code[less + 1].imm as usize;
            if no.is_none() && body == less + 2 && body < pc as usize
                && code[less + 1].right as usize > pc as usize
                && let Some(handler) = loop_opcode(&code[body..pc as usize], &code[less], slots)
            {
                self.image.code[body].opcode = handler;
            } else {
                self.image.code[pc as usize].opcode = opcode("LibraryBackLess").unwrap();
            }
        }
        let mut pc = start;
        while pc + 1 < self.image.code.len() {
            let code = &mut self.image.code;
            if let Some((sequence, opcode)) = SEQUENCES.iter().find(|(sequence, _)| {
                code.get(pc..pc + sequence.len()).is_some_and(|instructions|
                    instructions.iter().zip(*sequence).all(|(ins, opcode)| ins.opcode == *opcode))
            }) {
                code[pc].opcode = *opcode;
                pc += sequence.len();
            } else { pc += 1; }
        }
        Ok(())
    }

    #[cfg(feature = "region-v2")]
    fn region_field(&mut self, field: (String, Option<String>, bool, usize)) -> u64 {
        let index = self.image.region_fields.iter().position(|other| *other == field).unwrap_or_else(|| {
            let index = self.image.region_fields.len();
            self.image.region_fields.push(field);
            index
        });
        index as u64
    }

    fn emit(&mut self, name: &str, site: &Site, mut ins: Instruction, host: Option<Host>) -> Result<(), LinkError> {
        ins.opcode = opcode(name).ok_or_else(|| reject(format!("缺生成段 {name}")))?;
        ins.site = self.image.sites.len().try_into().unwrap();
        self.image.sites.push(site.clone());
        if matches!(name, "Call" | "LibraryCallWord" | "LibraryTailWord") {
            let mut charge = site.clone(); charge.ordinal += 1;
            self.image.sites.push(charge.clone()); charge.ordinal += 1;
            self.image.sites.push(charge);
        }
        self.image.code.push(ins);
        self.image.hosts.push(host);
        Ok(())
    }

    fn copy(&mut self, site: &Site, dst: u32, src: u32, shape: &Shape) -> Result<(), LinkError> {
        if matches!(shape, Shape::Array) {
            return self.emit("LibraryCopyArray", site, Instruction { dst, left: src, ..Default::default() }, None);
        }
        for index in 0..shape.width() {
            self.emit("Copy", site, Instruction { dst: dst + index, left: src + index, flags: 1, ..Default::default() }, None)?;
        }
        if shape.width() == 0 { self.emit("Mark", site, Instruction::default(), None)?; }
        Ok(())
    }
}

fn word_leaf(leaf: &[Instruction], parameter: u32) -> bool {
    let [mul_lit, mul, add_lit, add, rem_lit, rem, ret] = leaf else { unreachable!() };
    leaf.iter().zip(WORD_LEAF).all(|(ins, op)| ins.opcode == op)
        && [mul_lit, add_lit, rem_lit, ret].iter().all(|ins| ins.flags == 1)
        && [mul, add, rem].iter().all(|ins| ins.dst == parameter && ins.left == parameter)
        && ret.left == parameter
        && [mul_lit, add_lit, rem_lit].iter().zip([mul, add, rem]).all(|(literal, op)| {
            literal.dst != parameter && literal.dst == op.right
        })
}

fn loop_opcode(body: &[Instruction], less: &Instruction, layout: &Slots) -> Option<u32> {
    LOOPS.iter().find_map(|(handler, pattern, count, array)| {
        if pattern.len() != body.len() + 1 { return None; }
        let mut slots = vec![None; *count];
        for (ins, (op, indices)) in body.iter().chain([less]).zip(*pattern) {
            if ins.opcode != *op || ((Some(*op) == opcode("Copy") || Some(*op) == opcode("Int")) && ins.flags != 1) {
                return None;
            }
            for (offset, &index) in [ins.dst, ins.left, ins.right].into_iter().zip(*indices) {
                match slots[index] {
                    Some(previous) if previous == offset => (),
                    None if !slots.contains(&Some(offset)) => slots[index] = Some(offset),
                    _ => return None,
                }
            }
        }
        if let Some(array) = array {
            let base = slots[*array].unwrap();
            let range = base..base + Shape::Array.width();
            if !layout.local.iter().any(|(id, &word)| word == base && matches!(layout.offsets[id].1, Shape::Array))
                || slots.iter().enumerate().any(|(index, slot)| index != *array && range.contains(&slot.unwrap()))
            {
                return None;
            }
        }
        Some(*handler)
    })
}

fn numeric_builtin(builtin: faux_exec::ir::Builtin, layout: &Layout) -> Option<String> {
    use faux_exec::ir::Builtin::*;
    let number = Number::of(layout)?;
    let (tag, policy) = numeric(layout).ok()?;
    match (builtin, number) {
        (Floor | SinTurns | CosTurns, Number::Fix)
        | (Abs | Min | Max | Clamp, Number::Fix | Number::Integer { .. } | Number::F32 | Number::F64) => {
            let suffix = if builtin == Abs && matches!(number, Number::Integer { signed: true, .. }) {
                format!("_{policy}")
            } else { String::new() };
            Some(format!("Library{builtin:?}_{tag}{suffix}"))
        }
        _ => None,
    }
}

fn numeric(layout: &Layout) -> Result<(String, &'static str), LinkError> {
    match Number::of(layout) {
        Some(Number::Integer { bits, signed, overflow }) => Ok((format!("{}{bits}", if signed { 'i' } else { 'u' }),
            match overflow { Overflow::Check => "Check", Overflow::Saturate => "Sat", Overflow::Wrap => "Wrap" })),
        Some(Number::Fix) => Ok(("fix".into(), "")),
        Some(Number::F32) => Ok(("f32".into(), "")),
        Some(Number::F64) => Ok(("f64".into(), "")),
        _ => Err(reject("不支持的数值布局")),
    }
}
