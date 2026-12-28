//! 位置按同步调用深度和指令编号复用。表项保留第一次投影的见证，访问时不按键重绑。
use super::*;
use crate::program::hosted::{Lowering, Operands, access::{Action, KeyKind, Source}};

pub(super) const MISSING: u32 = 25;

#[derive(Default)]
pub(super) struct Locations {
    places: BTreeMap<(u64, usize), (bool, rt::Place)>,
    // 帧内的表复用运行时的表实现。根和见证单独编号，退出区域时整批释放。
    locals: Option<Box<rt::Fast>>,
    roots: BTreeMap<(usize, u64, usize), rt::Place>,
    values: BTreeMap<(u64, usize), rt::Value>,
}

impl KeyKind {
    fn decode(&self, word: u64, codec: &impl Structure, texts: &TextPool<'_>) -> rt::Key {
        match self {
            Self::Registry => rt::Key::registry(word as u32),
            Self::I32 => rt::Key::Int(word as i32),
            Self::I64 => rt::Key::signed(word as i64),
            Self::Value(layout) => codec.key(layout, &codec.unflatten(layout, word as *const u64, texts)),
        }
    }
}

impl Locations {
    // 参数、结果指针由 access() 按已检查过的执行形布局传入，不能越过回调保存。
    pub(super) fn execute(&mut self, args: &Operands, lowering: &Lowering, world: &mut rt::Fast,
        codec: &impl Structure, texts: &mut TextPool<'_>, borrowed: &[(usize, rt::Place)]) -> Result<(), u32>
    {
        let access = &lowering.accesses[args.index];
        let depth = args.value;
        let slot = (depth, args.index);
        let value = |id: Option<usize>| id.map(|i| self.values[&(depth, i)].clone())
            .unwrap_or_else(|| rt::Value::Map(BTreeMap::new()));
        let bound = |source: &Source| -> Result<(bool, &rt::Place), u32> {
            match source {
                Source::Parameter(index) => {
                    let (_, place) = borrowed.iter().find(|(i, _)| i == index).ok_or(1u32)?;
                    Ok((false, place))
                }
                Source::Bound(id) => {
                    let (local, place) = self.places.get(&(depth, *id)).ok_or(1u32)?;
                    Ok((*local, place))
                }
                _ => unreachable!("位置尚未绑定"),
            }
        };
        let origin;
        let (local, base) = match &access.source {
            Source::World(kind, path) => {
                let root = match *kind {
                    rt::Kind::Resource(id) => rt::Root::Resource(id),
                    rt::Kind::Component(id) => rt::Root::Component(args.born, id, args.install),
                    rt::Kind::Local(_) => unreachable!(),
                };
                origin = locate(world, root, path, 0)?;
                (false, &origin)
            }
            Source::Parameter(_) | Source::Bound(_) => bound(&access.source)?,
            Source::Local => {
                let Action::Local(layout, src) = &access.action else { unreachable!() };
                let locals = self.locals.get_or_insert_with(Default::default);
                let root = (args.entry, depth, args.index);
                let data = value(*src);
                let place = if let Some(place) = self.roots.get(&root) {
                    locals.edit(place, &rt::Edit::Write(data)).map_err(region_status)?;
                    place.clone()
                } else {
                    let id = self.roots.len() as u32;
                    locals.declare(rt::Kind::Resource(id), &rt::Declaration { base: codec.shape(layout), extensions: vec![] });
                    let place = locals.resource(id, &data);
                    self.roots.insert(root, place.clone());
                    place
                };
                self.places.insert(slot, (true, place));
                return Ok(());
            }
        };
        if let Action::Disjoint(other) = &access.action {
            // 比较完整路径和见证。失效位置只有在实际读写时才报错。
            let (other_local, other) = bound(other)?;
            if local == other_local && base.overlaps(other) { return Err(21); } // N6_OVERLAPPING
            return Ok(());
        }
        let world = if local { self.locals.as_deref_mut().unwrap() } else { world };
        let key = |kind: &KeyKind| kind.decode(args.key, codec, texts);
        let write = |layout: &str, value: &rt::Value, texts: &mut TextPool<'_>| {
            let out = unsafe { std::slice::from_raw_parts_mut(args.output, codec.words(layout)) };
            codec.flatten(layout, value, out, texts);
        };
        let location = match &access.action {
            Action::Local(..) | Action::Disjoint(_) => unreachable!(),
            Action::Snapshot => {
                self.values.insert(slot, world.read(base).map_err(region_status)?);
                return Ok(());
            }
            Action::Replace(src) => {
                world.edit(base, &rt::Edit::Write(value(*src))).map_err(region_status)?;
                return Ok(());
            }
            Action::Length => {
                let n = world.collection_len(base).map_err(region_status)?;
                unsafe { args.output.write(n as u64) };
                return Ok(());
            }
            Action::Push(layout) => {
                world.array_push(base, codec.unflatten(layout, args.input, texts)).map_err(region_status)?;
                return Ok(());
            }
            Action::Index => {
                let len = world.collection_len(base).map_err(region_status)?;
                if args.key >= len as u64 { return Err(20); } // N6_OUT_OF_BOUNDS，包括负下标
                world.project(base, rt::Step::Index(args.key as i32)).map_err(region_status)?
            }
            Action::Advance => {
                let len = world.collection_len(base).map_err(region_status)?;
                let more = args.key < len as u64;
                unsafe { args.output.write(u64::from(more)) };
                if !more { return Ok(()) }
                world.project(base, rt::Step::Index(args.key as i32)).map_err(region_status)?
            }
            Action::Keys(layout) => {
                let items = world.map_keys(base).map_err(region_status)?;
                write(layout, &codec.sorted_keys(layout, items), texts);
                return Ok(());
            }
            Action::Discard(kind) => {
                world.edit(base, &rt::Edit::Remove(key(kind))).map_err(region_status)?;
                return Ok(());
            }
            Action::Lookup(kind, layout) | Action::Remove(kind, layout) => {
                let [some, none] = lowering.optional_tags.unwrap();
                let found = if matches!(access.action, Action::Remove(..)) {
                    world.edit(base, &rt::Edit::Remove(key(kind))).map_err(region_status)?
                } else {
                    match world.project(base, rt::Step::Key(key(kind))) {
                        Ok(at) => Some(world.read(&at).map_err(region_status)?),
                        Err(rt::Fault::InvalidLocation) => None,
                        Err(error) => return Err(region_status(error)),
                    }
                };
                let result = match found {
                    Some(item) => rt::Value::Case(some, Box::new(item)),
                    None => rt::Value::Case(none, Box::new(rt::Value::Record(BTreeMap::new()))),
                };
                write(layout, &result, texts);
                return Ok(());
            }
            Action::Put(kind, layout) => {
                let item = codec.unflatten(layout, args.input, texts);
                world.edit(base, &rt::Edit::Put(key(kind), item)).map_err(region_status)?;
                return Ok(());
            }
            Action::PutMap(kind, src) => {
                world.edit(base, &rt::Edit::Put(key(kind), value(*src))).map_err(region_status)?;
                return Ok(());
            }
            Action::Key(kind) => {
                world.project(base, rt::Step::Key(key(kind))).map_err(|e| {
                    if e == rt::Fault::InvalidLocation && world.check_place(base).is_ok() { MISSING } else { region_status(e) }
                })?
            }
            // 遍历冻结键序，缺键留失效位置；直到访问该行时才报错。
            Action::Iterate(kind) => world.key_place(base, key(kind)).map_err(region_status)?,
            Action::Probe(kind) => {
                let projected = world.project(base, rt::Step::Key(key(kind)));
                unsafe { args.output.write(u64::from(projected.is_ok())) };
                let Ok(place) = projected else { return Ok(()) };
                place
            }
            Action::Field(id) => world.project(base, rt::Step::Field(*id)).map_err(region_status)?,
            Action::Read(layout) => {
                write(layout, &world.read(base).map_err(region_status)?, texts);
                return Ok(());
            }
            Action::Write(layout) => {
                let item = codec.unflatten(layout, args.input, texts);
                world.edit(base, &rt::Edit::Write(item)).map_err(region_status)?;
                return Ok(());
            }
        };
        self.places.insert(slot, (local, location));
        Ok(())
    }
}
