//! 合成器本体：收命令、分配声部、混音。运行在音频线程上，创建之后不分配内存，不加锁，不等待。

use super::queue::{Control, Inbox, Item, ring};
use super::space::Space;
use super::tone::{Bus, Life, Start, Tone};
use super::{BLOCK, Block, Command, DRONES, amplitude};

/// 同时发声的音符上限，持续音另算。
pub const NOTES: usize = 48;
/// 多出来的位置给正在让位和换音色的音淡出。
const POOL: usize = NOTES + 2 * DRONES;
const WAITING: usize = 512;

/// 造一对控制端与合成器。
pub fn channel(rate: f32) -> (Control, Synth) {
    let (control, inbox) = ring();
    (control, Synth { inbox, core: Core::new(rate) })
}

pub struct Synth {
    inbox: Inbox,
    core: Core,
}

struct Core {
    rate: f32,
    tones: Box<[Tone]>,
    samples: [Option<super::sample::Voice>; super::sample::VOICES],
    /// 还没到时间的音符，带剩余块数。
    waiting: Vec<(u32, Start)>,
    /// 每个持续音槽位对应的声部。
    drones: [Option<usize>; DRONES],
    /// 这一帧给过值的槽位。
    given: [bool; DRONES],
    /// 距离上一帧过了多少块。
    since: u32,
    space: Space,
    seed: u32,
    out: [Block; 2],
    at: usize,
}

impl Synth {
    /// 填一段左右交错的样本。
    pub fn render(&mut self, out: &mut [f32]) {
        for pair in out.chunks_exact_mut(2) {
            pair.copy_from_slice(&self.sample());
        }
    }

    #[inline]
    pub fn sample(&mut self) -> [f32; 2] {
        if self.core.at == BLOCK {
            while let Some(item) = self.inbox.next() {
                self.core.take(item);
            }
            self.core.block();
        }
        let at = self.core.at;
        self.core.at += 1;
        [self.core.out[0][at], self.core.out[1][at]]
    }

    pub(super) fn set_open(&mut self, open: bool) {
        self.core.space.open(open);
    }

    /// 换采样率，正在响的音全部停掉。会分配内存，不能在音频线程上调用。
    pub(super) fn set_rate(&mut self, rate: f32) {
        if rate != self.core.rate {
            self.core = Core::new(rate);
        }
    }

    #[cfg(test)]
    pub(super) fn sounding(&self) -> usize {
        self.pitches().len()
    }

    /// 正在响、没有被挤掉的各音的音高。
    #[cfg(test)]
    pub(super) fn pitches(&self) -> Vec<f32> {
        let tones = self.core.tones.iter().filter(|t| matches!(t.life, Life::Held | Life::Released));
        tones.map(Tone::pitch).collect()
    }
}

impl Core {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            samples: std::array::from_fn(|_| None),
            tones: (0..POOL).map(|_| Tone::new(rate)).collect(),
            waiting: Vec::with_capacity(WAITING),
            drones: [None; DRONES],
            given: [false; DRONES],
            since: 0,
            space: Space::new(rate),
            seed: 0,
            out: [[0.0; BLOCK]; 2],
            at: BLOCK,
        }
    }

    fn take(&mut self, item: Item) {
        match item {
            Item::Command(Command::Note { pitch, loud, seconds, voice, pan, delay }) => {
                if self.waiting.len() < WAITING {
                    let blocks = (delay * self.rate / BLOCK as f32).round() as u32;
                    self.seed = self.seed.wrapping_add(1);
                    // 奏得越响，音色越亮。
                    let bright = 0.35 + 0.55 * loud;
                    let start = Start { pitch, loud, voice, pan, bright, seconds: Some(seconds), seed: self.seed };
                    self.waiting.push((blocks, start));
                }
            }
            Item::Command(Command::Drone { slot, pitch, loud, voice, bright }) => {
                let slot = slot as usize;
                self.given[slot] = true;
                if let Some(at) = self.drones[slot] {
                    if self.tones[at].voice == voice as usize {
                        self.tones[at].aim(pitch, loud, bright);
                        return;
                    }
                    // 换了音色：旧的淡出，新的淡入。
                    self.tones[at].release();
                    self.drones[slot] = None;
                }
                if loud > 0.0
                    && let Some(at) = self.free()
                {
                    self.seed = self.seed.wrapping_add(1);
                    self.tones[at].start(Start { pitch, loud, voice, pan: 0.0, bright, seconds: None, seed: self.seed });
                    self.drones[slot] = Some(at);
                }
            }
            Item::Command(Command::Room { size, echo, damp }) => self.space.room(size, echo, damp),
            Item::Command(Command::Play { sample, slot, loud, rate, pan }) => {
                self.samples[slot as usize] = Some(super::sample::Voice::new(sample, self.rate, loud, rate, pan));
            }
            Item::Command(Command::Stop(slot)) => self.samples[slot as usize] = None,
            Item::Command(Command::Master(loud)) => self.space.master(amplitude(loud)),
            Item::Begin(_) => {}
            Item::End => {
                for slot in 0..DRONES {
                    if !std::mem::take(&mut self.given[slot]) {
                        self.drop_drone(slot);
                    }
                }
                self.since = 0;
            }
        }
    }

    fn drop_drone(&mut self, slot: usize) {
        if let Some(at) = self.drones[slot] {
            self.tones[at].release();
        }
    }

    fn free(&self) -> Option<usize> {
        self.tones.iter().position(|t| t.life == Life::Free)
    }

    /// 到时间的音符开始发声；声部用完时让最轻的让位。
    fn begin(&mut self) {
        let mut i = 0;
        while i < self.waiting.len() {
            let (left, start) = self.waiting[i];
            if left > 0 {
                self.waiting[i].0 -= 1;
                i += 1;
                continue;
            }
            // 位置全被淡出中的音占着时等下一块，至多几毫秒。
            let Some(at) = self.free() else {
                i += 1;
                continue;
            };
            let active = |t: &Tone| !t.drone && matches!(t.life, Life::Held | Life::Released);
            if self.tones.iter().filter(|t| active(t)).count() >= NOTES {
                let quietest = self.tones.iter_mut().filter(|t| active(t)).min_by(|a, b| a.weight().total_cmp(&b.weight()));
                if let Some(tone) = quietest {
                    tone.steal();
                }
            }
            self.tones[at].start(start);
            self.waiting.remove(i);
        }
    }

    fn block(&mut self) {
        // 控制线程停了一秒没有新帧（暂停、切走、出错），持续音淡出，不会一直挂着。
        self.since = self.since.saturating_add(1);
        if self.since as f32 * BLOCK as f32 > self.rate {
            for slot in 0..DRONES {
                self.drop_drone(slot);
            }
        }
        self.begin();
        let mut bus = Bus { dry: [[0.0; BLOCK]; 2], wet: [[0.0; BLOCK]; 2] };
        let mut sounding = false;
        for sample in &mut self.samples {
            if let Some(voice) = sample {
                sounding = true;
                if !voice.mix(&mut bus) { *sample = None; }
            }
        }
        for tone in self.tones.iter_mut().filter(|t| t.life != Life::Free) {
            tone.render(&mut bus);
            sounding = true;
        }
        // 淡完的声部立刻脱离槽位，之后可以给别的音用。
        for slot in &mut self.drones {
            slot.take_if(|at| self.tones[*at].life == Life::Free);
        }
        self.out = self.space.run(&mut bus, sounding);
        self.at = 0;
    }
}
