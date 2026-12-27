//! 单生产者、单消费者的环形队列。两端都不加锁、不分配、不等待。

use super::{Command, DRONES};
use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

const SLOTS: usize = 8192;
/// 一帧里最多收这么多个音符，其余丢弃。
const FRAME_NOTES: usize = 256;
/// 落后超过这么多帧的音符不再补奏：设备停过一阵后，不会把积压的音符一起砸出来。
const STALE: u32 = 90;

#[derive(Clone)]
pub(super) enum Item {
    /// 一帧开始，附帧号。
    Begin(u32),
    Command(Command),
    End,
}

struct Ring {
    slots: Box<[UnsafeCell<Item>]>,
    read: AtomicUsize,
    write: AtomicUsize,
    /// 控制线程走到的帧号，包括因队列已满而丢掉的帧。
    newest: AtomicU32,
}

// 安全性：`write` 只由生产端推进，`read` 只由消费端推进；一个槽位在任一时刻只属于其中一端。
unsafe impl Sync for Ring {}
unsafe impl Send for Ring {}

pub(super) fn ring() -> (Control, Inbox) {
    let ring = Arc::new(Ring {
        slots: (0..SLOTS).map(|_| UnsafeCell::new(Item::End)).collect(),
        read: AtomicUsize::new(0),
        write: AtomicUsize::new(0),
        newest: AtomicU32::new(0),
    });
    let control = Control { ring: Arc::clone(&ring), room: None, master: None, retained: vec![], batch: Vec::with_capacity(300) };
    (control, Inbox { ring, seen: 0 })
}

/// 控制线程一端：每帧交一次这一帧的全部声音命令。
pub struct Control {
    ring: Arc<Ring>,
    room: Option<Command>,
    master: Option<Command>,
    batch: Vec<Item>,
    // 最后一份样本引用在控制线程释放。缓存清空时仍可能有待播或在播命令。
    retained: Vec<Arc<super::Sample>>,
}

impl Control {
    /// 交出一帧，没有声音命令的帧也要交，持续音靠它知道该淡出了。队列放不下时整帧丢弃。
    pub fn frame(&mut self, commands: &[Command]) {
        let frame = self.ring.newest.load(Ordering::Relaxed).wrapping_add(1);
        self.batch.clear();
        self.retained.retain(|s| Arc::strong_count(s) > 1);
        self.batch.push(Item::Begin(frame));
        let mut drones: [Option<Command>; DRONES] = std::array::from_fn(|_| None);
        for command in commands.iter().cloned().filter_map(Command::checked) {
            match command {
                Command::Note { .. } if self.batch.len() <= FRAME_NOTES => self.batch.push(Item::Command(command)),
                Command::Note { .. } => {}
                Command::Play { ref sample, .. } if self.batch.len() <= FRAME_NOTES => {
                    if !self.retained.iter().any(|s| Arc::ptr_eq(s, sample)) { self.retained.push(sample.clone()); }
                    self.batch.push(Item::Command(command));
                }
                Command::Play { .. } => {}
                Command::Stop(_) if self.batch.len() <= FRAME_NOTES + super::sample::VOICES => self.batch.push(Item::Command(command)),
                Command::Stop(_) => {}
                Command::Drone { slot, .. } => drones[slot as usize] = Some(command),
                Command::Room { .. } => self.room = Some(command),
                Command::Master(_) => self.master = Some(command),
            }
        }
        // 空间和总音量每帧重发，丢过帧也会自己对上。
        let state = drones.into_iter().flatten().chain(self.room.clone()).chain(self.master.clone());
        self.batch.extend(state.map(Item::Command));
        self.batch.push(Item::End);

        let write = self.ring.write.load(Ordering::Relaxed);
        let used = write.wrapping_sub(self.ring.read.load(Ordering::Acquire));
        if SLOTS - used >= self.batch.len() {
            let count = self.batch.len();
            for (i, item) in self.batch.drain(..).enumerate() {
                // 安全性：上面确认过这些槽位已被消费端让出，发布 `write` 以前对方不会读。
                unsafe { *self.ring.slots[write.wrapping_add(i) % SLOTS].get() = item };
            }
            self.ring.write.store(write.wrapping_add(count), Ordering::Release);
        }
        self.ring.newest.store(frame, Ordering::Release);
    }
}

pub(super) struct Inbox {
    ring: Arc<Ring>,
    seen: u32,
}

impl Inbox {
    pub fn next(&mut self) -> Option<Item> {
        loop {
            let read = self.ring.read.load(Ordering::Relaxed);
            if read == self.ring.write.load(Ordering::Acquire) {
                return None;
            }
            // 安全性：`read` 与 `write` 之间的槽位已发布，且只有这一端读取。
            let item = unsafe { self.ring.slots[read % SLOTS].get().replace(Item::End) };
            self.ring.read.store(read.wrapping_add(1), Ordering::Release);
            match item {
                Item::Begin(n) => self.seen = n,
                Item::Command(Command::Note { .. } | Command::Play { .. })
                    if self.ring.newest.load(Ordering::Acquire).wrapping_sub(self.seen) > STALE =>
                {
                    continue;
                }
                Item::Command(_) | Item::End => {}
            }
            return Some(item);
        }
    }
}
