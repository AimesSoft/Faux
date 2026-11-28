use super::*;
use rustc_hash::FxHashMap;

/// 链接时创建。每项为一个固定布局槽的格数；不含变体或堆句柄。
#[derive(Clone)]
pub struct FrameSchema(Rc<[usize]>);
impl FrameSchema {
    pub fn new(widths: &[u32]) -> Option<Self> {
        let mut offsets = vec![0usize];
        for &width in widths {
            offsets.push(offsets.last()?.checked_add(width as usize)?);
        }
        Some(Self(offsets.into()))
    }
}

/// 可跨让出保存的逻辑位置。没有地址；每次重新初始化同一槽都会更换印章。
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramePlace {
    pub activation: u64,
    pub stamp: u64,
    pub slot: u32,
    pub offset: u32,
}
#[derive(Clone)]
struct Window {
    schema: FrameSchema,
    words: Vec<u64>,
    stamps: Vec<u64>,
}
/// 激活内的槽共用一次窗口分配；窗口关闭可乱序，格存储随后复用。
/// 帧首已存活的窗口在首次写或关闭前保存；本帧新建又关闭的窗口不进撤销表。
#[derive(Default)]
pub struct FrameWindows {
    clock: u64,
    checkpoint: Option<u64>,
    active: FxHashMap<u64, Window>,
    saved: FxHashMap<u64, Window>,
    free: Vec<(Vec<u64>, Vec<u64>)>,
}
impl FrameWindows {
    pub(super) fn begin(&mut self) {
        self.checkpoint = Some(self.clock);
    }
    pub(super) fn finish(&mut self, rollback: bool) {
        let before = self.checkpoint.take().unwrap();
        if rollback {
            self.active.retain(|id, _| *id <= before);
            self.active.extend(self.saved.drain());
            self.clock = before;
        } else {
            self.saved.clear();
        }
    }
    fn barrier(&mut self, id: u64) {
        if self.checkpoint.is_some_and(|start| id <= start) {
            self.saved
                .entry(id)
                .or_insert_with(|| self.active[&id].clone());
        }
    }
    pub fn open(&mut self, schema: &FrameSchema) -> u64 {
        let id = fresh(&mut self.clock);
        let (mut words, mut stamps) = self.free.pop().unwrap_or_default();
        words.resize(*schema.0.last().unwrap(), 0);
        stamps.clear();
        stamps.resize(schema.0.len() - 1, 0);
        self.active.insert(
            id,
            Window {
                schema: schema.clone(),
                words,
                stamps,
            },
        );
        id
    }
    pub fn init(&mut self, id: u64, slot: u32, value: &[u64]) -> Result<FramePlace> {
        let window = self.active.get(&id).ok_or(InvalidLocation)?;
        let offsets = window
            .schema
            .0
            .get(slot as usize..)
            .and_then(|tail| tail.get(..2))
            .ok_or(InvalidLocation)?;
        let range = offsets[0]..offsets[1];
        if range.len() != value.len() {
            return Err(InvalidLocation);
        }
        self.barrier(id);
        let stamp = fresh(&mut self.clock);
        let window = self.active.get_mut(&id).unwrap();
        window.words[range].copy_from_slice(value);
        window.stamps[slot as usize] = stamp;
        Ok(FramePlace {
            activation: id,
            slot,
            stamp,
            offset: 0,
        })
    }
    fn index(&self, place: FramePlace) -> Result<usize> {
        let window = self.active.get(&place.activation).ok_or(InvalidLocation)?;
        let slot = place.slot as usize;
        if place.stamp == 0 || window.stamps.get(slot) != Some(&place.stamp) {
            return Err(InvalidLocation);
        }
        let start = window.schema.0[slot];
        let offset = place.offset as usize;
        if offset >= window.schema.0[slot + 1] - start {
            return Err(InvalidLocation);
        }
        Ok(start + offset)
    }
    pub fn read(&self, place: FramePlace) -> Result<u64> {
        let index = self.index(place)?;
        Ok(self.active[&place.activation].words[index])
    }
    pub fn write(&mut self, place: FramePlace, word: u64) -> Result<()> {
        let index = self.index(place)?;
        self.barrier(place.activation);
        self.active.get_mut(&place.activation).unwrap().words[index] = word;
        Ok(())
    }
    pub fn close(&mut self, id: u64) -> Result<()> {
        if !self.active.contains_key(&id) {
            return Err(InvalidLocation);
        }
        self.barrier(id);
        let window = self.active.remove(&id).unwrap();
        self.free.push((window.words, window.stamps));
        Ok(())
    }
}
