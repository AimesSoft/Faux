use super::*;
use std::{ptr, slice};
mod typed;
mod region_v2;

#[repr(C)]
pub struct Bytes {
    data: *mut u8,
    len: usize,
}
impl Bytes {
    fn json(value: &impl Serialize) -> Self {
        let bytes = serde_json::to_vec(value)
            .expect("结果不能编码")
            .into_boxed_slice();
        let len = bytes.len();
        Self {
            data: Box::into_raw(bytes) as *mut u8,
            len,
        }
    }
}
#[repr(C)]
pub struct NativeRoot {
    born: u64,
    install: u64,
    id: u32,
    kind: u32,
}
impl NativeRoot {
    fn root(self) -> Option<Root> {
        match self.kind {
            0 => Some(Root::Local(self.born, self.id)),
            1 => Some(Root::Resource(self.id)),
            2 => Some(Root::Component(self.born, self.id, self.install)),
            _ => None,
        }
    }
}
fn status(fault: Fault) -> u32 {
    match fault {
        Fault::InvalidLocation => 1,
        Fault::AlreadyInstalled => 2,
        Fault::ResumeMismatch => 3,
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_reopen(world: *mut Fast, query: *const Query, cursor: *mut Cursor) {
    unsafe { *cursor = (&mut *world).open(&*query) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_array(
    world: *mut Fast,
    root: NativeRoot,
    side_flag: u32,
    side: Id,
    out: *mut *mut u64,
    len: *mut usize,
) -> u32 {
    let Some(root) = root.root() else { return 1 };
    let world = unsafe { &mut *world };
    let side = (side_flag != 0).then_some(side);
    if !matches!(world.column_plan(root, side), Some(Plan::Array(element)) if matches!(element.plan, Plan::Word)) {
        return 1;
    }
    match world.direct(root, side) {
        Ok(mut value) => {
            let words = value.array_words_mut();
            unsafe {
                out.write(words.as_mut_ptr());
                len.write(words.len())
            };
            0
        }
        Err(err) => status(err),
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_key(
    world: *const Fast,
    root: NativeRoot,
    key: i32,
    out: *mut u64,
) -> u32 {
    let Some(root) = root.root() else { return 1 };
    let world = unsafe { &*world };
    if !matches!(world.column_plan(root, None), Some(Plan::Map(value, _)) if matches!(value.plan, Plan::Word)) {
        return 1;
    }
    let result = world
        .root_data(root, None)
        .and_then(|value| value.map_word(key));
    match result {
        Ok(word) => {
            unsafe { out.write(word) };
            0
        }
        Err(err) => status(err),
    }
}
unsafe fn decode<T: serde::de::DeserializeOwned>(
    bytes: *const u8,
    len: usize,
) -> std::result::Result<T, u32> {
    if len == 0 {
        return Err(4);
    }
    serde_json::from_slice(unsafe { slice::from_raw_parts(bytes, len) }).map_err(|_| 4)
}
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_new() -> *mut Fast {
    Box::into_raw(Box::default())
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_free(world: *mut Fast) {
    drop(unsafe { Box::from_raw(world) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_bytes_free(buffer: Bytes) {
    drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(buffer.data, buffer.len)) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_begin(world: *mut Fast) {
    unsafe { &mut *world }.begin()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_finish(world: *mut Fast, rollback: u32) {
    unsafe { &mut *world }.finish(rollback != 0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_words(
    world: *mut Fast,
    root: NativeRoot,
    has_side: u32,
    side: Id,
    out: *mut *mut u64,
) -> u32 {
    let Some(root) = root.root() else { return 1 };
    match unsafe { &mut *world }.direct(root, (has_side != 0).then_some(side)) {
        Ok(mut value) => {
            unsafe { out.write(value.words_mut()) };
            0
        }
        Err(err) => status(err),
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_open(world: *mut Fast, query: *const Query) -> *mut Cursor {
    Box::into_raw(Box::new(unsafe { &mut *world }.open(unsafe { &*query })))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_query(data: *const u8, len: usize, out: *mut *mut Query) -> u32 {
    match unsafe { decode(data, len) } {
        Ok(query) => {
            unsafe { out.write(Box::into_raw(Box::new(query))) };
            0
        }
        Err(err) => err,
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_query_free(query: *mut Query) {
    drop(unsafe { Box::from_raw(query) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_cursor_free(cursor: *mut Cursor) {
    drop(unsafe { Box::from_raw(cursor) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_next(
    world: *const Fast,
    cursor: *mut Cursor,
    born: *mut u64,
) -> u32 {
    if let Some(id) = unsafe { &*world }.next_born(unsafe { &mut *cursor }) {
        unsafe { born.write(id) };
        0
    } else {
        5
    }
}

#[derive(Deserialize)]
enum Command {
    Layout(Layout),
    Field(Kind, Id),
    Declare(Kind, Declaration),
    Resource(Id, Value),
    Local(u64, Id, Value),
    Leave(u64),
    Spawn,
    Destroy(u64),
    Install(u64, Id, Value),
    Component(u64, Id),
    Detach(u64, Id),
    Place(Root),
    Project(Place, Step),
    Read(Place),
    TryRead(Place),
    Edit(Place, Edit),
    Overlap(Place, Place),
    Open(Query),
    Row(Cursor),
    Enqueue(u64, Packet),
    Publish(u64),
    Take(Serial),
    Events(u64, Id),
    Resume(Serial, String, Vec<ResumeKey>),
    Random,
    Input,
    Counts,
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_snapshot(
    world: *const Fast,
    data: *const u8,
    len: usize,
    out: *mut *mut Packed,
) -> u32 {
    let place = match unsafe { decode(data, len) } {
        Ok(place) => place,
        Err(err) => return err,
    };
    match unsafe { &*world }.snapshot(&place) {
        Ok(value) => {
            unsafe { out.write(Box::into_raw(Box::new(value))) };
            0
        }
        Err(err) => status(err),
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_assign(
    world: *mut Fast,
    data: *const u8,
    len: usize,
    value: *const Packed,
) -> u32 {
    let place = match unsafe { decode(data, len) } {
        Ok(place) => place,
        Err(err) => return err,
    };
    match unsafe { &mut *world }.write_snapshot(&place, unsafe { &*value }) {
        Ok(()) => 0,
        Err(err) => status(err),
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_snapshot_free(value: *mut Packed) {
    drop(unsafe { Box::from_raw(value) })
}
trait Commands {
    fn apply(&mut self, command: Command) -> Result<Bytes>;
}
macro_rules! commands {
    ($world:ty) => {
        impl Commands for $world {
            fn apply(&mut self, command: Command) -> Result<Bytes> {
                let world = self;
                use Command::*;
                Ok(match command {
                    Layout(layout) => Bytes::json(&layout.compile()),
                    Field(kind, id) => Bytes::json(&world.field_access(kind, id)),
                    Declare(kind, decl) => {
                        world.declare(kind, &decl);
                        Bytes::json(&())
                    }
                    Spawn => Bytes::json(&world.spawn()),
                    Destroy(born) => Bytes::json(&world.destroy(born)?),
                    Local(act, id, val) => Bytes::json(&world.local(act, id, &val)),
                    Resource(id, val) => Bytes::json(&world.resource(id, &val)),
                    Leave(act) => {
                        world.leave(act);
                        Bytes::json(&())
                    }
                    Install(born, id, val) => Bytes::json(&world.install(born, id, &val)?),
                    Component(born, id) => Bytes::json(&world.component(born, id)?),
                    Detach(born, id) => Bytes::json(&world.detach(born, id)?),
                    Place(root) => Bytes::json(&world.place(root)?),
                    Project(place, step) => Bytes::json(&world.project(&place, step)?),
                    Read(place) => Bytes::json(&world.read(&place)?),
                    TryRead(place) => Bytes::json(&world.try_read(&place)),
                    Edit(place, edit) => Bytes::json(&world.edit(&place, &edit)?),
                    Overlap(left, right) => Bytes::json(&left.overlaps(&right)),
                    Open(query) => Bytes::json(&world.open(&query)),
                    Row(mut cursor) => {
                        let row = world.row(&mut cursor);
                        Bytes::json(&(row, cursor))
                    }
                    Enqueue(segment, packet) => Bytes::json(&world.enqueue(segment, packet)),
                    Publish(segment) => {
                        world.publish(segment);
                        Bytes::json(&())
                    }
                    Take(id) => Bytes::json(&world.take(id)),
                    Events(seg, id) => Bytes::json(&world.events(seg, id).collect::<Vec<_>>()),
                    Resume(id, session, schemas) => {
                        Bytes::json(&world.resume(id, &session, &schemas)?)
                    }
                    Random => Bytes::json(&world.random()),
                    Input => Bytes::json(&world.next_input()),
                    Counts => Bytes::json(&world.counts()),
                })
            }
        }
    };
}
commands!(Fast);
commands!(Oracle);
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_command(
    world: *mut Fast,
    data: *const u8,
    len: usize,
    out: *mut Bytes,
) -> u32 {
    unsafe { command(&mut *world, data, len, out) }
}
unsafe fn command(world: &mut impl Commands, data: *const u8, len: usize, out: *mut Bytes) -> u32 {
    let command: Command = match unsafe { decode(data, len) } {
        Ok(command) => command,
        Err(err) => return err,
    };
    match world.apply(command) {
        Ok(result) => {
            unsafe { out.write(result) };
            0
        }
        Err(err) => status(err),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn n3_v1_reference_new() -> *mut Oracle {
    Box::into_raw(Box::default())
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_reference_free(world: *mut Oracle) {
    drop(unsafe { Box::from_raw(world) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_reference_begin(world: *mut Oracle) {
    unsafe { &mut *world }.begin()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_reference_finish(world: *mut Oracle, rollback: u32) {
    unsafe { &mut *world }.finish(rollback != 0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn n3_v1_reference_command(
    world: *mut Oracle,
    data: *const u8,
    len: usize,
    out: *mut Bytes,
) -> u32 {
    unsafe { command(&mut *world, data, len, out) }
}
