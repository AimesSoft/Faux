use faux_exec::{abi::Layout, ir::{Op, Program, Site}, model::Fault, number::Number};
use faux_runtime::{ARRAY_PAGE_ROWS, DenseIds, Fast, Place, Step};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::c_void;

mod lower;
#[cfg(feature = "region-v2")]
mod region;
#[cfg(feature = "region-v2")]
pub use region::ResourceRegion;
include!(concat!(env!("OUT_DIR"), "/opcodes.rs"));

#[repr(C)]
#[derive(Clone, Default)]
struct Instruction {
    opcode: u32, dst: u32, left: u32, right: u32, site: u32,
    bits: u32, sign: u32, flags: u32, imm: u64, handler: usize,
}

#[repr(C)]
#[derive(Clone, Default)]
struct Link { offset: u32, resume: u32, dst: u32 }

#[repr(C)]
#[derive(Default)]
struct Context {
    code: *const Instruction, slots: *const c_void, pc: u32, site: u32,
    budget: u64, fuel: u64, links: *mut Link, depth: u32, offset: u32,
    result: u64, rows: *const c_void, places: *const c_void, windows: *const c_void,
    pages: *const c_void, region: *const c_void,
}

unsafe extern "C" {
    fn faux_portable_enter(context: &mut Context, frame: *mut u64) -> u32;
    fn faux_portable_prepare(code: *mut Instruction, count: u32);
    fn faux_portable_read_element(words: *const u64, stamps: *const u64, count: u64,
        row: u64, epoch: u64, expected_epoch: u64, expected_stamp: u64, word: &mut u64) -> u32;
    fn faux_portable_write_element(words: *mut u64, row: u64, word: u64);
}

const ARRAY_CAPACITY: u32 = 64;

#[derive(Clone)]
enum Shape {
    Word(Layout),
    FrozenText,
    OptionalWord(Layout),
    Record(Vec<(String, Shape)>),
    Sum(Vec<(String, Shape)>, u32),
    Array,
    PlaceOnly,
}

impl Shape {
    fn width(&self) -> u32 {
        match self {
            Self::Word(_) | Self::FrozenText => 1,
            Self::OptionalWord(_) => 2,
            Self::Record(fields) => fields.iter().map(|(_, field)| field.width()).sum(),
            Self::Sum(_, payload) => 1 + payload,
            Self::Array => 1 + ARRAY_CAPACITY,
            Self::PlaceOnly => unreachable!(),
        }
    }

    fn contains_frozen_text(&self) -> bool {
        match self {
            Self::FrozenText => true,
            Self::Record(fields) | Self::Sum(fields, _) => fields.iter().any(|(_, shape)| shape.contains_frozen_text()),
            _ => false,
        }
    }

    fn world_record(&self) -> bool {
        matches!(self, Self::Record(fields) if fields.iter().all(|(_, shape)| matches!(shape, Self::Word(_))))
    }

    fn flat_world_value(&self) -> bool {
        match self {
            Self::Word(_) => true,
            Self::OptionalWord(_) => true,
            Self::Record(fields) | Self::Sum(fields, _) => fields.iter().all(|(_, field)| field.flat_world_value()),
            _ => false,
        }
    }
}

#[derive(Clone)]
enum Host {
    PlaceWindow(Vec<(u32, u32, bool)>),
    Resource { dst: u32, id: String, check_unit: bool },
    Component { dst: u32, born: EntitySource, id: String },
    Destroy(u32),
    ProbeComponentPlace { dst: u32, born: u32, id: String },
    ProbeComponentValue { dst: u32, born: u32, id: String, shape: Shape },
    WriteTagged { dst: u32, src: u32, shape: Shape },
    Emit { src: u32, layout: String, fields: Vec<(String, Shape)> },
    Field { dst: u32, src: u32, field: String },
    Index { dst: u32, src: u32, index: u32, bits: u32, signed: bool },
    ProbeRegistryWord { dst: u32, src: u32, key: u32 },
    PutRegistryWord { dst: u32, key: u32, src: u32 },
    Read { dst: u32, src: u32, shape: Shape },
    Write { dst: u32, src: u32 },
    WriteRecord { dst: u32, src: u32, fields: Vec<(String, Shape)> },
    OpenQuery { dst: u32, required: Vec<String>, optional: Vec<String>, without: Vec<String>, pairs: bool },
    AdvanceEntity { dst: u32, cursor: u32 },
    AdvanceQuery { cursor: u32, row: Vec<QueryBinding>, width: usize },
    Builtin { op: Op, args: Vec<(u32, Layout)>, dst: u32, result: Layout },
    Float(FloatOp),
}

#[derive(Clone)]
enum QueryBinding {
    Entity(Option<u32>),
    Place(Option<u32>),
    Optional(Option<(u32, Layout)>),
}

#[derive(Clone, Copy)]
enum EntitySource { Literal(u64), Slot(u32) }

#[derive(Clone, Copy)]
enum FloatOp {
    Binary(Number, faux_exec::number::NumericOp),
    Convert(Number, Number),
    AbsF32,
}

/// 不能放入有界镜像的已校验函数不进入生成核心。
#[derive(Debug, PartialEq, Eq)]
pub struct LinkError(pub String);

pub struct Image {
    code: Vec<Instruction>, sites: Vec<Site>, hosts: Vec<Option<Host>>,
    entries: [u32; 2], params: Vec<(u32, Shape)>, result: Option<Layout>,
    place_params: Vec<bool>, result_words: Option<Shape>,
    stride: u32, depth: u32, registry: DenseIds, variants: DenseIds, frozen: Vec<u64>, texts: Vec<String>,
    #[cfg(feature = "region-v2")]
    region_fields: Vec<(String, Option<String>, bool, usize)>,
    #[cfg(feature = "region-v2")]
    region_arrays: Vec<region::ArrayShape>,
    #[cfg(feature = "region-v2")]
    region_queries: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter { pub budget: u64, pub fuel: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coordinates { pub frame: u64, pub segment: u64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultAt { pub kind: Fault, pub coordinates: Coordinates, pub site: Site }

/// 只用于诊断，同一语义操作可对应多个机器入口。不能把 PC 序列化。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point { pub site: Site, pc: u32 }

#[derive(Debug)]
pub enum Exit<T = Value, H = Point> {
    Returned(T),
    Host { code: u32, at: H },
    Yielded { at: Point, next: Point },
    Fault(FaultAt),
}

#[derive(Debug, PartialEq, Eq)]
pub enum HostError {
    Arguments,
    State,
    Binding(String),
    ArrayCapacity,
    ValueLayout,
}

/// 由宿主解析符号；所有位置都保留 runtime 见证，不传页地址。
#[derive(Default)]
pub struct Bindings {
    pub resources: BTreeMap<String, Place>,
    pub fields: BTreeMap<String, faux_runtime::Id>,
    pub components: BTreeMap<String, faux_runtime::Id>,
    pub events: BTreeMap<String, faux_runtime::Id>,
}

pub struct Request<'a> { pub op: &'a Op, pub args: Vec<Value>, pub at: Point }

pub enum Argument<'a> { Value(&'a Value), Place(&'a Place) }

/// 同步宿主出口的镜像内位置，不是可序列化的恢复点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostPc(u32);

/// 借用已校验的单字实参；按参数次序访问，不要求帧中的参数字连续。
pub struct WordRequest<'a> {
    pub op: &'a Op,
    pub result: &'a Layout,
    args: &'a [(u32, Layout)],
    frame: &'a [u64],
}

impl WordRequest<'_> {
    pub fn args(&self) -> impl ExactSizeIterator<Item = (&Layout, u64)> + '_ {
        self.args.iter().map(|(offset, layout)| (layout, self.frame[*offset as usize]))
    }
}

fn raw_builtin(args: &[(u32, Layout)], result: &Layout) -> bool {
    let raw = |layout: &Layout| Number::of(layout).is_some() || matches!(layout, Layout::Bool | Layout::Entity);
    raw(result) && args.iter().all(|(_, layout)| raw(layout))
}

enum State { Ready, Host, Yielded, Finished }

fn read_world_word(world: &Fast, place: &Place) -> faux_runtime::Result<u64> {
    let Some(((Step::Index(index), witness), parent)) = place.path.split_last() else {
        return world.load_place_word(place);
    };
    let index = usize::try_from(*index).map_err(|_| faux_runtime::Fault::InvalidLocation)?;
    let parent = Place { root: place.root, path: parent.to_vec() };
    world.with_array_page(&parent, index / ARRAY_PAGE_ROWS, |page| {
        assert_eq!(page.width, 1, "绑定的数组元素不是单字布局");
        let mut word = 0;
        let live = unsafe { faux_portable_read_element(page.words.as_ptr(), page.witnesses.as_ptr(),
            page.witnesses.len() as u64, (index - page.first) as u64, page.epoch, witness.0, witness.1, &mut word) };
        if live == 0 { Err(faux_runtime::Fault::InvalidLocation) } else { Ok(word) }
    })?
}

fn write_world_word(world: &mut Fast, place: &Place, word: u64) -> faux_runtime::Result<()> {
    if matches!(place.path.last(), Some((Step::Index(_), _))) {
        world.with_array_element_page_mut(place, |page, row| {
            assert_eq!(page.width, 1, "绑定的数组元素不是单字布局");
            unsafe { faux_portable_write_element(page.words.as_mut_ptr(), row as u64, word) };
        })
    } else {
        world.store_place_word(place, word)
    }
}

fn project_into_slot(world: &Fast, places: &mut [Option<Place>], dst: usize, src: usize, step: Step)
    -> faux_runtime::Result<()>
{
    let mut target = if dst == src { None } else { places[dst].take() };
    let source = places[src].as_ref().unwrap();
    let result = match &mut target {
        Some(target) => world.project_into(source, step, target),
        None => world.project(source, step).map(|place| target = Some(place)),
    };
    if dst != src || result.is_ok() { places[dst] = target; }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux_runtime::{Declaration, Edit, Kind, Layout, Value};

    #[test]
    fn array_tail_page_uses_real_witness_and_rollback() {
        let mut world = Fast::default();
        world.declare(Kind::Resource(0), &Declaration { base: Layout::Array(Box::new(Layout::Word)), extensions: vec![] });
        let parent = world.resource(0, &Value::Array((0..69).map(Value::Word).collect()));
        let last = world.project(&parent, Step::Index(68)).unwrap();
        world.begin();
        write_world_word(&mut world, &last, 90).unwrap();
        assert_eq!(read_world_word(&world, &last), Ok(90));
        world.finish(true);
        assert_eq!(read_world_word(&world, &last), Ok(68));

        world.begin();
        world.edit(&parent, &Edit::Erase(68)).unwrap();
        world.edit(&parent, &Edit::Insert(68, Value::Word(77))).unwrap();
        let fault = Err(faux_runtime::Fault::InvalidLocation);
        assert_eq!(read_world_word(&world, &last), fault);
        assert_eq!(write_world_word(&mut world, &last, 91), Err(faux_runtime::Fault::InvalidLocation));
        let installed = world.project(&parent, Step::Index(68)).unwrap();
        assert_eq!(read_world_word(&world, &installed), Ok(77));
        world.finish(false);
    }
}

pub struct Activation<'image> {
    image: &'image Image, frame: Vec<u64>, places: Vec<Option<Place>>,
    cursors: BTreeMap<usize, QueryCursor>,
    links: Vec<Link>, offset: u32, depth: u32, pc: u32, state: State,
    #[cfg(feature = "region-v2")]
    region_identity: Option<std::rc::Rc<()>>,
}

enum QueryCursor {
    Single(faux_runtime::Cursor),
    Pair(PairCursor),
}

struct PairCursor {
    left: faux_runtime::Cursor,
    current: Option<(u64, faux_runtime::Cursor, faux_runtime::Cursor)>,
}

impl PairCursor {
    fn next(&mut self, world: &Fast) -> Option<(faux_runtime::Row, faux_runtime::Row)> {
        loop {
            if let Some((born, before, right)) = &mut self.current {
                let mut replay = before.clone();
                if let Some(left) = world.row(&mut replay).filter(|row| row.born == *born)
                    && let Some(right) = world.row(right) {
                    return Some((left, right));
                }
            }
            let before = self.left.clone();
            self.current = world.next_born(&mut self.left).map(|born| (born, before, self.left.clone()));
            self.current.as_ref()?;
        }
    }
}

fn bind_query_row(offset: u32, frame: &mut [u64], places: &mut [Option<Place>],
    row: &[QueryBinding], values: faux_runtime::Row) -> Result<(), HostError>
{
    let mut required = values.required.into_iter();
    let mut optional = values.optional.into_iter();
    for binding in row {
        match *binding {
            QueryBinding::Entity(Some(dst)) => frame[(offset + dst) as usize] = values.born,
            QueryBinding::Entity(None) => (),
            QueryBinding::Place(dst) => {
                let place = required.next().unwrap();
                if let Some(dst) = dst { places[(offset + dst) as usize] = Some(place); }
            }
            QueryBinding::Optional(ref binding) => {
                let payload = optional.next().unwrap();
                let Some((dst, layout)) = binding else { continue; };
                let dst = (offset + dst) as usize;
                let payload = match payload {
                    None => None,
                    Some(faux_runtime::Value::Word(word)) => Some(if *layout == Layout::I32 { word as i32 as i64 as u64 } else { word }),
                    Some(_) => return Err(HostError::ValueLayout),
                };
                frame[dst] = u64::from(payload.is_some());
                frame[dst + 1] = payload.unwrap_or(0);
            }
        }
    }
    Ok(())
}

impl Image {
    /// 复验程序，然后链接根区域及可内联的闭合调用图。
    pub fn link(program: &Program, region: &str) -> Result<Self, LinkError> {
        Self::link_root(program, region, false)
    }

    /// 位置实参由宿主按签名传入；不借出世界地址。
    pub fn link_with_places(program: &Program, region: &str) -> Result<Self, LinkError> {
        Self::link_root(program, region, true)
    }

    fn link_root(program: &Program, region: &str, places: bool) -> Result<Self, LinkError> {
        program.check().map_err(LinkError)?;
        let mut image = lower::link(program, region, places)?;
        let count = image.code.len().try_into().map_err(|_| LinkError("镜像太大".into()))?;
        unsafe { faux_portable_prepare(image.code.as_mut_ptr(), count) };
        Ok(image)
    }

    pub fn activation(&self) -> Activation<'_> {
        let size = self.stride as usize * self.depth as usize;
        Activation { image: self, frame: vec![0; size], places: vec![None; size],
            cursors: BTreeMap::new(),
            links: vec![Link::default(); self.depth as usize], offset: 0, depth: 0,
            pc: 0, state: State::Finished,
            #[cfg(feature = "region-v2")]
            region_identity: None,
        }
    }

    /// 按签名顺序返回每个实参在字窗口中的起点和字数。
    pub fn parameter_words(&self) -> impl ExactSizeIterator<Item = (usize, usize)> + '_ {
        self.params.iter().enumerate().map(|(index, (offset, shape))|
            (*offset as usize, if self.place_params.get(index) == Some(&true) { 0 } else { shape.width() as usize }))
    }

    /// 字窗口的长度，包含实参间的空格；空记录没有载荷。
    pub fn argument_word_len(&self) -> usize {
        self.parameter_words().last().map_or(0, |(offset, width)| offset + width)
    }

    /// 空记录为 None。Text 的索引私有，不能用原始字出口。
    pub fn return_layout(&self) -> Option<&Layout> { self.result.as_ref() }

    /// 供装载器核对注册表字使用的编号域；不在热调用边界重新解析。
    pub fn registry_ids(&self) -> &DenseIds { &self.registry }
}

fn encode(layout: &Layout, value: &Value, registry: &DenseIds) -> Option<u64> {
    if layout == &Layout::Bool { return value.as_bool().map(u64::from); }
    if layout == &Layout::Entity { return value.as_u64(); }
    if let Layout::RegistryId(entries) = layout {
        let identity = value.as_str()?;
        return entries.iter().any(|entry| entry == identity).then(|| registry.resolve(identity).unwrap().into());
    }
    let number = Number::of(layout)?;
    if !number.fits(value) { return None; }
    value.as_i64().map(|word| word as u64).or_else(|| value.as_u64())
}

fn decode(layout: &Layout, word: u64, registry: &DenseIds) -> Value {
    if layout == &Layout::Bool { return json!(word != 0); }
    if layout == &Layout::Entity { return json!(word); }
    if matches!(layout, Layout::RegistryId(_)) { return json!(registry.identity(word.try_into().unwrap()).unwrap()); }
    match Number::of(layout).unwrap() {
        Number::Integer { bits, signed: true, .. } => {
            let shift = 64 - bits;
            json!(((word << shift) as i64) >> shift)
        }
        Number::Fix => json!(word as i64),
        _ => json!(word),
    }
}

fn encode_value(shape: &Shape, value: &Value, frame: &mut [u64], registry: &DenseIds, mut texts: Option<&mut Vec<String>>) -> Option<()> {
    match shape {
        Shape::Word(layout) => { frame[0] = encode(layout, value, registry)?; }
        Shape::FrozenText => {
            let texts = texts.as_mut()?;
            let text = value.as_str()?;
            frame[0] = texts.iter().position(|old| old == text).unwrap_or_else(|| {
                let index = texts.len();
                texts.push(text.into());
                index
            }) as u64;
        }
        Shape::OptionalWord(layout) => {
            let fields = value.as_object()?;
            if fields.len() != 1 { return None; }
            if let Some(payload) = fields.get("some") {
                frame[1] = encode(layout, payload, registry)?;
                frame[0] = 1;
            } else {
                if !fields.get("none")?.as_object()?.is_empty() { return None; }
                frame[..2].fill(0);
            }
        }
        Shape::Record(fields) => {
            let record = value.as_object()?;
            if record.len() != fields.len() { return None; }
            let mut offset = 0;
            for (name, shape) in fields {
                encode_value(shape, record.get(name)?, &mut frame[offset..], registry, texts.as_deref_mut())?;
                offset += shape.width() as usize;
            }
        }
        Shape::Sum(cases, _) => {
            let fields = value.as_object()?;
            if fields.len() != 1 { return None; }
            let (index, payload, value) = cases.iter().enumerate().find_map(|(index, (name, payload))|
                fields.get(name).map(|value| (index, payload, value)))?;
            frame[..shape.width() as usize].fill(0);
            frame[0] = index as u64;
            encode_value(payload, value, &mut frame[1..], registry, texts)?;
        }
        Shape::Array | Shape::PlaceOnly => unreachable!(),
    }
    Some(())
}

fn decode_value(shape: &Shape, words: &[u64], image: &Image) -> Value {
    match shape {
        Shape::Word(layout) => decode(layout, words[0], &image.registry),
        Shape::FrozenText => json!(image.texts[words[0] as usize]),
        Shape::OptionalWord(layout) => if words[0] == 0 { json!({"none":{}}) }
            else { json!({"some":decode(layout, words[1], &image.registry)}) },
        Shape::Record(fields) => {
            let mut offset = 0;
            Value::Object(fields.iter().map(|(name, field)| {
                let value = decode_value(field, &words[offset..], image);
                offset += field.width() as usize;
                (name.clone(), value)
            }).collect())
        }
        Shape::Sum(cases, _) => {
            let (tag, payload) = &cases[words[0] as usize];
            json!({tag: decode_value(payload, &words[1..], image)})
        }
        Shape::Array | Shape::PlaceOnly => unreachable!(),
    }
}

fn encode_world_flat(shape: &Shape, value: &faux_runtime::Value, words: &mut [u64], bindings: &Bindings, variants: &DenseIds) -> Result<(), HostError> {
    use faux_runtime::Value as RuntimeValue;
    match (shape, value) {
        (Shape::Word(_), RuntimeValue::Word(word)) => words[0] = *word,
        (Shape::Record(fields), RuntimeValue::Unit) if fields.is_empty() => (),
        (Shape::Record(fields), RuntimeValue::Record(record)) => {
            let mut offset = 0;
            for (name, field) in fields {
                let id = bindings.fields.get(name).ok_or_else(|| HostError::Binding(name.clone()))?;
                encode_world_flat(field, record.get(id).ok_or(HostError::ValueLayout)?, &mut words[offset..], bindings, variants)?;
                offset += field.width() as usize;
            }
        }
        (Shape::Sum(cases, _), RuntimeValue::Case(id, payload)) => {
            let tag = variants.identity(*id).ok_or(HostError::ValueLayout)?;
            let (index, (_, child)) = cases.iter().enumerate().find(|(_, (name, _))| name == tag).ok_or(HostError::ValueLayout)?;
            words[1..shape.width() as usize].fill(0);
            words[0] = index as u64;
            encode_world_flat(child, payload, &mut words[1..], bindings, variants)?;
        }
        (Shape::OptionalWord(layout), RuntimeValue::Case(id, payload)) => {
            let tag = variants.identity(*id).ok_or(HostError::ValueLayout)?;
            if tag == "some" {
                words[0] = 1;
                encode_world_flat(&Shape::Word(layout.clone()), payload, &mut words[1..], bindings, variants)?;
            } else if tag == "none" { words[..2].fill(0); }
            else { return Err(HostError::ValueLayout); }
        }
        _ => return Err(HostError::ValueLayout),
    }
    Ok(())
}

fn decode_world_tagged(shape: &Shape, words: &[u64], variants: &DenseIds) -> faux_runtime::Value {
    use faux_runtime::Value as RuntimeValue;
    match shape {
        Shape::Word(layout) => RuntimeValue::Word(match Number::of(layout) {
            Some(Number::Integer { bits, signed: true, .. }) => ((words[0] << (64 - bits)) as i64 >> (64 - bits)) as u64,
            _ => words[0],
        }),
        Shape::Record(fields) if fields.is_empty() => RuntimeValue::Record(BTreeMap::new()),
        Shape::Sum(cases, _) => {
            let (tag, payload) = &cases[words[0] as usize];
            RuntimeValue::Case(variants.resolve(tag).unwrap(), Box::new(decode_world_tagged(payload, &words[1..], variants)))
        }
        _ => unreachable!(),
    }
}

impl Activation<'_> {
    /// 初始化根实参。账本归属继承自调用者；根自身的层归属由镜像处理。
    pub fn start(&mut self, args: &[Value], metered: bool) -> Result<(), HostError> {
        if !matches!(self.state, State::Finished) { return Err(HostError::State); }
        if !self.image.place_params.is_empty() || args.len() != self.image.params.len() { return Err(HostError::Arguments); }
        for ((offset, shape), value) in self.image.params.iter().zip(args) {
            encode_value(shape, value, &mut self.frame[*offset as usize..], &self.image.registry, None).ok_or(HostError::Arguments)?;
        }
        self.begin(metered);
        Ok(())
    }

    /// # Safety
    /// 位置必须来自本次执行所用的世界，符合签名布局及调用方已校验的访问/互斥约定。
    /// 此处不刷新见证；过期位置仍在首次访问它的原操作位点报错。
    pub unsafe fn start_with_places(&mut self, args: &[Argument<'_>], metered: bool) -> Result<(), HostError> {
        if !matches!(self.state, State::Finished) { return Err(HostError::State); }
        if args.len() != self.image.params.len() { return Err(HostError::Arguments); }
        for (index, ((offset, shape), arg)) in self.image.params.iter().zip(args).enumerate() {
            let offset = *offset as usize;
            match (self.image.place_params.get(index) == Some(&true), arg) {
                (true, Argument::Place(place)) => self.places[offset] = Some((*place).clone()),
                (false, Argument::Value(value)) => {
                    encode_value(shape, value, &mut self.frame[offset..], &self.image.registry, None).ok_or(HostError::Arguments)?;
                }
                _ => return Err(HostError::Arguments),
            }
        }
        self.begin(metered);
        Ok(())
    }

    /// 从已校验的参数字窗口启动；不借出激活或世界的地址。
    ///
    /// # Safety
    /// 调用方必须按此镜像的布局、同一会话的编号域及窄整数表示初始化每个参数。
    /// 窗口布局由 `Image::parameter_words` 给出；不接受位置或镜像内文本索引。
    pub unsafe fn start_words(&mut self, args: &[u64], metered: bool) -> Result<(), HostError> {
        if !matches!(self.state, State::Finished) { return Err(HostError::State); }
        if !self.image.place_params.is_empty() || args.len() != self.image.argument_word_len() { return Err(HostError::Arguments); }
        self.frame[..args.len()].copy_from_slice(args);
        self.begin(metered);
        Ok(())
    }

    fn begin(&mut self, metered: bool) {
        #[cfg(feature = "region-v2")]
        { self.region_identity = None; }
        self.offset = 0;
        if !self.cursors.is_empty() { self.cursors.clear(); }
        self.depth = 0;
        self.pc = self.image.entries[usize::from(metered)];
        self.state = State::Ready;
    }

    fn point(&self, pc: u32) -> Point {
        Point { pc, site: self.image.sites[self.image.code[pc as usize].site as usize].clone() }
    }

    pub fn run(&mut self, meter: &mut Meter, coordinates: Coordinates) -> Result<Exit, HostError> {
        self.run_value(meter, coordinates, Self::point)
    }

    pub fn run_compact(&mut self, meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<Value, HostPc>, HostError> {
        self.run_value(meter, coordinates, |_, pc| HostPc(pc))
    }

    fn run_value<H>(&mut self, meter: &mut Meter, coordinates: Coordinates,
        host_point: impl Fn(&Self, u32) -> H) -> Result<Exit<Value, H>, HostError>
    {
        Ok(match self.run_raw(meter, coordinates, host_point)? {
            Exit::Returned(word) => Exit::Returned(if let Some(shape) = &self.image.result_words {
                decode_value(shape, &self.frame[word as usize..], self.image)
            } else { match self.image.return_layout() {
                None => json!({}),
                Some(Layout::Text) => json!(self.image.texts[word as usize]),
                Some(layout) => decode(layout, word, &self.image.registry),
            }}),
            Exit::Host { code, at } => Exit::Host { code, at },
            Exit::Yielded { at, next } => Exit::Yielded { at, next },
            Exit::Fault(fault) => Exit::Fault(fault),
        })
    }

    /// 返回机器字，空记录返回 0；镜像私有的 Text 索引不外露。
    pub fn run_words(&mut self, meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<u64>, HostError> {
        if self.image.result_words.is_some() || self.image.return_layout() == Some(&Layout::Text) { return Err(HostError::ValueLayout); }
        self.run_raw(meter, coordinates, Self::point)
    }

    /// 同步宿主出口不复制位点。让出和故障仍交付完整位点。
    pub fn run_words_compact(&mut self, meter: &mut Meter, coordinates: Coordinates) -> Result<Exit<u64, HostPc>, HostError> {
        if self.image.result_words.is_some() || self.image.return_layout() == Some(&Layout::Text) { return Err(HostError::ValueLayout); }
        self.run_raw(meter, coordinates, |_, pc| HostPc(pc))
    }

    fn run_raw<H>(&mut self, meter: &mut Meter, coordinates: Coordinates,
        host_point: impl Fn(&Self, u32) -> H) -> Result<Exit<u64, H>, HostError>
    {
        if !matches!(self.state, State::Ready) { return Err(HostError::State); }
        #[cfg(feature = "region-v2")]
        if self.region_identity.is_some() { return Err(HostError::State); }
        loop {
            if let Some(exit) = self.enter(meter, coordinates, &host_point) { return Ok(exit); }
        }
    }

    fn enter<H>(&mut self, meter: &mut Meter, coordinates: Coordinates,
        host_point: impl Fn(&Self, u32) -> H) -> Option<Exit<u64, H>>
    {
        let mut context = self.context(meter);
        let status = unsafe { faux_portable_enter(&mut context, self.frame.as_mut_ptr()) };
        self.finish_enter(context, status, meter, coordinates, host_point)
    }

    fn context(&mut self, meter: &Meter) -> Context {
        Context { code: self.image.code.as_ptr(), pc: self.pc,
            budget: meter.budget, fuel: meter.fuel, links: self.links.as_mut_ptr(),
            offset: self.offset, depth: self.depth, rows: self.image.frozen.as_ptr().cast(), ..Default::default() }
    }

    fn finish_enter<H>(&mut self, context: Context, status: u32, meter: &mut Meter,
        coordinates: Coordinates, host_point: impl Fn(&Self, u32) -> H) -> Option<Exit<u64, H>>
    {
        *meter = Meter { budget: context.budget, fuel: context.fuel };
        self.pc = context.pc;
        self.offset = context.offset;
        self.depth = context.depth;
        self.state = State::Finished;
        Some(match status {
            8 => Exit::Returned(if self.image.result.is_some() { context.result } else { 0 }),
            3 => { self.state = State::Host; Exit::Host { code: status, at: host_point(self, self.pc) } }
            11 => { self.state = State::Yielded; Exit::Yielded { at: self.point(self.pc), next: self.point(self.pc + 1) } }
            21 => {
                if let Err(fault) = self.float_bits() { return Some(Exit::Fault(self.fault(fault, coordinates))); }
                return None;
            }
            status => Exit::Fault(FaultAt { kind: match status {
                1 => Fault::Overflow, 2 => Fault::DivideZero, 4 => Fault::Abandoned,
                5 => Fault::FuelExhausted, 6 => Fault::InvalidLocation,
                10 => Fault::Todo, 20 => Fault::OutOfBounds,
                _ => unreachable!("镜像产生未链接的出口：{status}"),
            }, coordinates, site: self.image.sites[context.site as usize].clone() }),
        })
    }

    #[cold]
    fn float_bits(&mut self) -> Result<(), Fault> {
        let pc = self.pc as usize;
        let Some(Host::Float(operation)) = self.image.hosts[pc] else { unreachable!() };
        let ins = &self.image.code[pc];
        let dst = self.absolute(ins.dst);
        let left = json!(self.frame[self.absolute(ins.left)]);
        let value = match operation {
            FloatOp::Binary(number, op) => number.binary(op, &left, &json!(self.frame[self.absolute(ins.right)])),
            FloatOp::Convert(source, target) => source.convert(&left, target),
            FloatOp::AbsF32 => Number::F32.abs(&left),
        }?;
        self.frame[dst] = value.as_u64().unwrap();
        self.advance();
        Ok(())
    }

    pub fn resume_yield(&mut self) -> Result<(), HostError> {
        if !matches!(self.state, State::Yielded) { return Err(HostError::State); }
        self.pc += 1;
        self.state = State::Ready;
        Ok(())
    }

    pub fn discard(&mut self) { self.state = State::Finished; }

    fn host(&self) -> Result<&Host, HostError> {
        if !matches!(self.state, State::Host) { return Err(HostError::State); }
        self.image.hosts[self.pc as usize].as_ref().ok_or(HostError::State)
    }

    pub fn request(&self) -> Result<Request<'_>, HostError> {
        let Host::Builtin { op, args, .. } = self.host()? else { return Err(HostError::State); };
        let args = args.iter().map(|(offset, layout)| decode(layout, self.frame[self.absolute(*offset)], &self.image.registry)).collect();
        Ok(Request { op, args, at: self.point(self.pc) })
    }

    /// 非内建出口返回 `State`；非定宽字内建返回 `ValueLayout`，仍可走 `request`。
    pub fn request_words(&self) -> Result<WordRequest<'_>, HostError> {
        let Host::Builtin { op, args, result, .. } = self.host()? else { return Err(HostError::State); };
        if !raw_builtin(args, result) { return Err(HostError::ValueLayout); }
        Ok(WordRequest { op, args, result, frame: &self.frame[self.offset as usize..] })
    }

    /// 完成当前内建，成功时只写结果字；故障仍属于原调用点。
    ///
    /// # Safety
    /// 成功值必须满足 `WordRequest::result` 的布局：有符号窄整数符号扩展，
    /// 无符号窄整数零扩展，布尔为 0 或 1，浮点使用原始位。
    pub unsafe fn complete_words(&mut self, result: Result<u64, Fault>, coordinates: Coordinates)
        -> Result<Option<FaultAt>, HostError>
    {
        let Host::Builtin { dst, args, result: layout, .. } = self.host()? else { return Err(HostError::State); };
        if !raw_builtin(args, layout) { return Err(HostError::ValueLayout); }
        match result {
            Ok(word) => {
                let index = self.absolute(*dst);
                self.frame[index] = word;
                self.advance();
                Ok(None)
            }
            Err(kind) => Ok(Some(self.fault(kind, coordinates))),
        }
    }

    pub fn complete(&mut self, result: Result<Value, Fault>, coordinates: Coordinates)
        -> Result<Option<FaultAt>, HostError>
    {
        let Host::Builtin { dst, result: layout, .. } = self.host()? else { return Err(HostError::State); };
        match result {
            Ok(result) => {
                let index = self.absolute(*dst);
                self.frame[index] = encode(layout, &result, &self.image.registry).ok_or(HostError::ValueLayout)?;
                self.advance();
                Ok(None)
            }
            Err(kind) => Ok(Some(self.fault(kind, coordinates))),
        }
    }

    fn advance(&mut self) { self.pc += 1; self.state = State::Ready; }
    fn absolute(&self, word: u32) -> usize { (self.offset + word) as usize }
    fn fault(&mut self, kind: Fault, coordinates: Coordinates) -> FaultAt {
        self.state = State::Finished;
        FaultAt { kind, coordinates, site: self.point(self.pc).site }
    }

    /// 对世界出口实施一次运行时操作。不保存借出的地址，不拥有事务。
    /// `Ok(Err(...))` 是语言故障；外层错误表示绑定或专业化不适用，应回滚。
    pub fn service_world(&mut self, world: &mut Fast, bindings: &Bindings, coordinates: Coordinates)
        -> Result<Result<(), FaultAt>, HostError>
    {
        if !matches!(self.state, State::Host) { return Err(HostError::State); }
        let host = self.image.hosts[self.pc as usize].as_ref().unwrap();
        let offset = self.offset;
        let place = |src| self.places[(offset + src) as usize].as_ref().unwrap();
        let result = match host {
            Host::PlaceWindow(window) => {
                for (index, &(_, src, exclusive)) in window.iter().enumerate() {
                    if exclusive && window[..index].iter().any(|&(_, other, exclusive)| exclusive && place(src).overlaps(place(other))) {
                        return Ok(Err(self.fault(Fault::OverlappingInout, coordinates)));
                    }
                }
                for &(dst, src, _) in window {
                    self.places[(offset + dst) as usize] = self.places[(offset + src) as usize].clone();
                }
                Ok(())
            }
            Host::Resource { dst, id, check_unit } => {
                let location = bindings.resources.get(id).ok_or_else(|| HostError::Binding(id.clone()))?;
                let index = self.absolute(*dst);
                self.places[index] = Some(location.clone());
                if *check_unit {
                    self.pc += 1;
                    world.check_place(location)
                } else { Ok(()) }
            }
            Host::Component { dst, born, id } => {
                let id = *bindings.components.get(id).ok_or_else(|| HostError::Binding(id.clone()))?;
                let born = match *born { EntitySource::Literal(born) => born, EntitySource::Slot(src) => self.frame[self.absolute(src)] };
                let index = self.absolute(*dst);
                world.component(born, id).and_then(|root| world.place(root)).map(|place| self.places[index] = Some(place))
            }
            Host::Destroy(src) => match world.destroy(self.frame[self.absolute(*src)]) {
                Ok(()) | Err(faux_runtime::Fault::InvalidLocation) => Ok(()),
                Err(fault) => Err(fault),
            },
            Host::ProbeComponentPlace { dst, born, id } => {
                let id = *bindings.components.get(id).ok_or_else(|| HostError::Binding(id.clone()))?;
                let index = self.absolute(*dst);
                match world.component(self.frame[self.absolute(*born)], id) {
                    Ok(root) => world.place(root).map(|place| self.places[index] = Some(place)),
                    Err(faux_runtime::Fault::InvalidLocation) => {
                        self.pc = self.image.code[self.pc as usize].imm as u32;
                        self.state = State::Ready;
                        return Ok(Ok(()));
                    }
                    Err(fault) => Err(fault),
                }
            }
            Host::ProbeComponentValue { dst, born, id, shape } => {
                let id = *bindings.components.get(id).ok_or_else(|| HostError::Binding(id.clone()))?;
                let index = self.absolute(*dst);
                let born = self.frame[self.absolute(*born)];
                let words = &mut self.frame[index..index + shape.width() as usize];
                let tags = &self.image.variants;
                let (none, some, payload) = match shape {
                    Shape::OptionalWord(layout) => (0, 1, Shape::Word(layout.clone())),
                    Shape::Sum(cases, _) => {
                        let none = cases.iter().position(|(name, _)| name == "none").unwrap();
                        let some = cases.iter().position(|(name, _)| name == "some").unwrap();
                        (none as u64, some as u64, cases[some].1.clone())
                    }
                    _ => unreachable!(),
                };
                match world.component(born, id) {
                    Ok(root) => match world.place(root).and_then(|place| world.read(&place)) {
                        Ok(value) => {
                            words.fill(0);
                            words[0] = some;
                            encode_world_flat(&payload, &value, &mut words[1..], bindings, tags)?;
                            Ok(())
                        }
                        Err(fault) => Err(fault),
                    },
                    Err(faux_runtime::Fault::InvalidLocation) => {
                        words.fill(0);
                        words[0] = none;
                        Ok(())
                    }
                    Err(fault) => Err(fault),
                }
            }
            Host::Emit { src, layout, fields } => {
                let id = *bindings.events.get(layout).ok_or_else(|| HostError::Binding(layout.clone()))?;
                let base = self.absolute(*src);
                let mut record = BTreeMap::new();
                for (index, (field, shape)) in fields.iter().enumerate() {
                    let field = *bindings.fields.get(field).ok_or_else(|| HostError::Binding(field.clone()))?;
                    let Shape::Word(layout) = shape else { unreachable!() };
                    let word = self.frame[base + index];
                    let word = if matches!(layout, Layout::RegistryId(_)) { word } else {
                        let registry = &self.image.registry;
                        encode(layout, &decode(layout, word, registry), registry).unwrap()
                    };
                    record.insert(field, faux_runtime::Value::Word(word));
                }
                world.enqueue(coordinates.segment, faux_runtime::Packet::Event(id, faux_runtime::Value::Record(record)));
                Ok(())
            }
            Host::Field { dst, src, field } => {
                let id = *bindings.fields.get(field).ok_or_else(|| HostError::Binding(field.clone()))?;
                let (dst, src) = (self.absolute(*dst), self.absolute(*src));
                project_into_slot(world, &mut self.places, dst, src, Step::Field(id))
            }
            Host::Index { dst, src, index, bits, signed } => {
                let word = self.frame[self.absolute(*index)];
                let shift = 64 - bits;
                let subscript = if *signed {
                    i32::try_from(((word << shift) as i64) >> shift).ok()
                } else {
                    i32::try_from((word << shift) >> shift).ok()
                };
                let Some(subscript) = subscript else {
                    return Ok(Err(self.fault(Fault::OutOfBounds, coordinates)));
                };
                let (dst, src) = (self.absolute(*dst), self.absolute(*src));
                match project_into_slot(world, &mut self.places, dst, src, Step::Index(subscript)) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        if world.collection_len(self.places[src].as_ref().unwrap()).is_ok_and(|length| subscript < 0 || subscript >= length) {
                            return Ok(Err(self.fault(Fault::OutOfBounds, coordinates)));
                        }
                        Err(error)
                    }
                }
            }
            Host::ProbeRegistryWord { dst, src, key } => {
                let key = faux_runtime::Key::registry(self.frame[self.absolute(*key)] as u32);
                let value = match world.project(place(*src), Step::Key(key)).and_then(|position| world.load_place_word(&position)) {
                    Ok(word) => Some(word as i32 as i64 as u64),
                    Err(faux_runtime::Fault::InvalidLocation) => None,
                    Err(fault) => unreachable!("映射探测返回无法映射的故障：{fault:?}"),
                };
                let dst = self.absolute(*dst);
                self.frame[dst] = u64::from(value.is_some());
                self.frame[dst + 1] = value.unwrap_or(0);
                Ok(())
            }
            Host::PutRegistryWord { dst, key, src } => {
                let key = faux_runtime::Key::registry(self.frame[self.absolute(*key)] as u32);
                let value = self.frame[self.absolute(*src)] as i32 as i64 as u64;
                world.edit(place(*dst), &faux_runtime::Edit::Put(key, faux_runtime::Value::Word(value))).map(|_| ())
            }
            Host::Read { dst, src, shape: Shape::Word(_) } => {
                let index = self.absolute(*dst);
                read_world_word(world, place(*src)).map(|out| self.frame[index] = out)
            }
            Host::Read { dst, src, shape: Shape::OptionalWord(layout) } => {
                use faux_runtime::Value as RuntimeValue;
                match world.read(place(*src)) {
                    Ok(RuntimeValue::Case(_, payload)) => {
                        let words = match *payload {
                            RuntimeValue::Unit => [0, 0],
                            RuntimeValue::Record(ref fields) if fields.is_empty() => [0, 0],
                            RuntimeValue::Word(word) if *layout == Layout::I32 => [1, word as i32 as i64 as u64],
                            RuntimeValue::Word(word) => [1, word],
                            _ => return Err(HostError::ValueLayout),
                        };
                        let index = self.absolute(*dst);
                        self.frame[index..index + 2].copy_from_slice(&words);
                        Ok(())
                    }
                    Ok(_) => return Err(HostError::ValueLayout),
                    Err(fault) => Err(fault),
                }
            }
            Host::Read { dst, src, shape: Shape::Record(fields) } => {
                let index = self.absolute(*dst);
                let source = place(*src);
                if fields.is_empty() {
                    world.check_place(source)
                } else {
                    let outcome = (|| {
                        for (word, (field, _)) in fields.iter().enumerate() {
                            let id = *bindings.fields.get(field).ok_or_else(|| HostError::Binding(field.clone()))?;
                            match world.read_field_word(source, id) {
                                Ok(value) => self.frame[index + word] = value,
                                Err(fault) => return Ok(Err(fault)),
                            }
                        }
                        Ok(Ok(()))
                    })();
                    outcome?
                }
            }
            Host::Read { dst, src, shape: Shape::Array } => {
                let index = self.absolute(*dst);
                let source = place(*src);
                match world.collection_len(source) {
                    Ok(length) if length > ARRAY_CAPACITY as i32 => return Err(HostError::ArrayCapacity),
                    Ok(0) => { self.frame[index] = 0; Ok(()) }
                    Ok(length) => match world.with_array_page(source, 0, |page| {
                        let length = length as usize;
                        if page.words.len() != length { return Err(HostError::ValueLayout); }
                        self.frame[index] = length as u64;
                        self.frame[index + 1..index + 1 + length].copy_from_slice(page.words);
                        Ok(())
                    }) { Ok(result) => { result?; Ok(()) }, Err(error) => Err(error) },
                    Err(error) => Err(error),
                }
            }
            Host::Read { dst, src, shape: shape @ Shape::Sum(..) } => {
                let index = self.absolute(*dst);
                match world.read(place(*src)) {
                    Ok(value) => {
                        encode_world_flat(shape, &value, &mut self.frame[index..], bindings, &self.image.variants)?;
                        Ok(())
                    }
                    Err(fault) => Err(fault),
                }
            }
            Host::Read { .. } => unreachable!(),
            Host::Write { dst, src } => write_world_word(world, place(*dst), self.frame[self.absolute(*src)]),
            Host::WriteTagged { dst, src, shape } => {
                let value = decode_world_tagged(shape, &self.frame[self.absolute(*src)..], &self.image.variants);
                world.edit(place(*dst), &faux_runtime::Edit::Write(value)).map(|_| ())
            }
            Host::WriteRecord { dst, src, fields } => {
                let base = self.absolute(*src);
                let mut record = BTreeMap::new();
                for (offset, (field, shape)) in fields.iter().enumerate() {
                    let field = *bindings.fields.get(field).ok_or_else(|| HostError::Binding(field.clone()))?;
                    let Shape::Word(layout) = shape else { unreachable!() };
                    let word = self.frame[base + offset];
                    let word = match Number::of(layout) {
                        Some(Number::Integer { bits, signed: true, .. }) => {
                            let shift = 64 - bits;
                            (((word << shift) as i64) >> shift) as u64
                        }
                        _ => word,
                    };
                    record.insert(field, faux_runtime::Value::Word(word));
                }
                world.edit(place(*dst), &faux_runtime::Edit::Write(faux_runtime::Value::Record(record))).map(|_| ())
            }
            Host::OpenQuery { dst, required, optional, without, pairs } => {
                let resolve = |keys: &[String]| keys.iter().map(|key|
                    bindings.components.get(key).copied().ok_or_else(|| HostError::Binding(key.clone())))
                    .collect::<Result<Vec<_>, _>>();
                let query = faux_runtime::Query { required: resolve(required)?, without: resolve(without)?, optional: resolve(optional)? };
                let cursor = world.open(&query);
                let cursor = if *pairs { QueryCursor::Pair(PairCursor { left: cursor, current: None }) }
                    else { QueryCursor::Single(cursor) };
                self.cursors.insert(self.absolute(*dst), cursor);
                Ok(())
            }
            Host::AdvanceEntity { dst, cursor } => {
                let (dst, cursor) = (self.absolute(*dst), self.absolute(*cursor));
                let QueryCursor::Single(cursor) = self.cursors.get_mut(&cursor).unwrap() else { unreachable!() };
                let born = world.next_born(cursor);
                self.frame[dst] = u64::from(born.is_some());
                self.frame[dst + 1] = born.unwrap_or(0);
                Ok(())
            }
            Host::AdvanceQuery { cursor, row, width } => {
                let cursor = self.absolute(*cursor);
                let values = match self.cursors.get_mut(&cursor).unwrap() {
                    QueryCursor::Single(cursor) => world.row(cursor).map(|row| (row, None)),
                    QueryCursor::Pair(cursor) => cursor.next(world).map(|(left, right)| (left, Some(right))),
                };
                let Some((left, right)) = values else {
                    self.pc = self.image.code[self.pc as usize].imm as u32;
                    self.state = State::Ready;
                    return Ok(Ok(()));
                };
                bind_query_row(offset, &mut self.frame, &mut self.places, &row[..*width], left)?;
                if let Some(right) = right {
                    bind_query_row(offset, &mut self.frame, &mut self.places, &row[*width..], right)?;
                }
                Ok(())
            }
            Host::Builtin { .. } | Host::Float(_) => return Err(HostError::State),
        };
        Ok(match result {
            Ok(()) => { self.advance(); Ok(()) }
            Err(faux_runtime::Fault::InvalidLocation) => Err(self.fault(Fault::InvalidLocation, coordinates)),
            Err(_) => unreachable!("世界位置操作返回无法映射的故障"),
        })
    }
}
