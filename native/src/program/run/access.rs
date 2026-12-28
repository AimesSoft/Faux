//! 位置按同步调用深度和指令编号复用。元素保存最初投影的见证，后续访问不按键重新查找。
use super::*;
use crate::program::hosted::{Lowering, Operands, access::{Action, KeyKind, Source}};

pub(super) const MISSING: u32 = 25;

#[derive(Default)]
pub(super) struct Locations {
    places: BTreeMap<(u64, usize), rt::Place>,
}

impl KeyKind {
    pub(in crate::program) fn decode(self, word: u64) -> rt::Key {
        match self {
            Self::Registry => rt::Key::registry(word as u32),
            Self::I32 => rt::Key::Int(word as i32),
            Self::I64 => rt::Key::signed(word as i64),
        }
    }
}

impl Locations {
    // 参数、结果指针由 access() 按已检查过的执行形布局传入，不能越过回调保存。
    pub(super) fn execute(&mut self, args: &Operands, lowering: &Lowering, world: &mut rt::Fast,
        codec: &impl Structure, texts: &mut TextPool<'_>) -> Result<(), u32>
    {
        let access = &lowering.accesses[args.index];
        let depth = args.value;
        let origin;
        let base = match &access.source {
            Source::World(kind, path) => {
                let root = match *kind {
                    rt::Kind::Resource(id) => rt::Root::Resource(id),
                    rt::Kind::Component(id) => rt::Root::Component(args.born, id, args.install),
                    rt::Kind::Local(_) => unreachable!(),
                };
                origin = locate(world, root, path, 0)?;
                &origin
            }
            Source::Bound(id) => self.places.get(&(depth, *id)).ok_or(1u32)?,
        };
        let mut write = |layout: &str, value: &rt::Value| {
            let out = unsafe { std::slice::from_raw_parts_mut(args.output, codec.words(layout)) };
            codec.flatten(layout, value, out, texts);
        };
        let location = match &access.action {
            Action::Lookup(kind, layout) => {
                let [some, none] = lowering.optional_tags.unwrap();
                let key = kind.decode(args.key);
                let result = match world.project(base, rt::Step::Key(key)) {
                    Ok(at) => rt::Value::Case(some, Box::new(world.read(&at).map_err(region_status)?)),
                    Err(rt::Fault::InvalidLocation) => rt::Value::Case(none, Box::new(rt::Value::Record(BTreeMap::new()))),
                    Err(error) => return Err(region_status(error)),
                };
                write(layout, &result);
                return Ok(());
            }
            Action::Put(kind, layout) => {
                let value = codec.unflatten(layout, args.input, texts);
                world.edit(base, &rt::Edit::Put(kind.decode(args.key), value)).map_err(region_status)?;
                return Ok(());
            }
            Action::Key(kind) => {
                world.project(base, rt::Step::Key(kind.decode(args.key))).map_err(|e| {
                    if e == rt::Fault::InvalidLocation && world.check_place(base).is_ok() { MISSING } else { region_status(e) }
                })?
            }
            Action::Probe(kind) => {
                let projected = world.project(base, rt::Step::Key(kind.decode(args.key)));
                unsafe { args.output.write(u64::from(projected.is_ok())) };
                let Ok(place) = projected else { return Ok(()) };
                place
            }
            Action::Field(id) => world.project(base, rt::Step::Field(*id)).map_err(region_status)?,
            Action::Read(layout) => {
                write(layout, &world.read(base).map_err(region_status)?);
                return Ok(());
            }
            Action::Write(layout) => {
                let value = codec.unflatten(layout, args.input, texts);
                world.edit(base, &rt::Edit::Write(value)).map_err(region_status)?;
                return Ok(());
            }
        };
        self.places.insert((depth, args.index), location);
        Ok(())
    }
}
