//! 空间与总线：回声、混响、发闷的低通和限幅。

use super::tone::{Bus, Lowpass};
use super::{BLOCK, Block};
use std::f32::consts::TAU;

const LINES: usize = 16;
/// 48 kHz 下各条延迟线的长度，取互质的数，回声不会叠成一个音高。
const LENGTHS: [f32; LINES] = [
    1117.0, 1259.0, 1381.0, 1499.0, 1613.0, 1733.0, 1867.0, 1993.0, 2129.0, 2251.0, 2381.0, 2521.0, 2659.0, 2797.0,
    2953.0, 3089.0,
];
const DIFFUSERS: [[f32; 4]; 2] = [[229.0, 173.0, 613.0, 449.0], [241.0, 163.0, 587.0, 467.0]];

struct Delay {
    line: Box<[f32]>,
    at: usize,
}

impl Delay {
    fn new(most: f32) -> Self {
        Self { line: vec![0.0; (most as usize + BLOCK).next_power_of_two()].into(), at: 0 }
    }

    /// `back` 个样本以前写入的值，在写入本样本之前读取。
    #[inline]
    fn read(&self, back: usize) -> f32 {
        self.line[self.at.wrapping_sub(back) & (self.line.len() - 1)]
    }

    #[inline]
    fn write(&mut self, x: f32) {
        let mask = self.line.len() - 1;
        self.line[self.at & mask] = x;
        self.at = self.at.wrapping_add(1);
    }
}

/// 十六条延迟线的反馈网络，用哈达玛矩阵互相混合，延迟长度轻微游移以消除金属声。
struct Reverb {
    /// 各线交错存放，一次混合只碰相邻的内存。
    lines: Box<[[f32; LINES]]>,
    at: usize,
    low: [f32; LINES],
    phase: f32,
    before: [Delay; 2],
    diffuse: [[Delay; 4]; 2],
    cut: [f32; 2],
}

impl Reverb {
    fn new(rate: f32) -> Self {
        let scale = rate / 48_000.0;
        let longest = ((LENGTHS[LINES - 1] + 24.0) * scale) as usize + BLOCK;
        Self {
            lines: vec![[0.0; LINES]; longest.next_power_of_two()].into(),
            at: 0,
            low: [0.0; LINES],
            phase: 0.0,
            before: [Delay::new(0.03 * rate), Delay::new(0.03 * rate)],
            diffuse: DIFFUSERS.map(|side| side.map(|n| Delay::new(n * scale))),
            cut: [0.0; 2],
        }
    }

    fn run(&mut self, input: &[Block; 2], size: f32, damp: f32, rate: f32) -> [Block; 2] {
        let scale = rate / 48_000.0;
        let seconds = 0.4 * (3.2 * size).exp();
        let high = seconds * (0.5 - 0.42 * damp);
        let mut keep = [0.0; LINES];
        let mut soft = [0.0; LINES];
        let mut whole = [0usize; LINES];
        let mut part = [0.0; LINES];
        let mut slope = [0.0; LINES];
        let mut power = 0.0;
        let step = TAU * BLOCK as f32 / rate;
        for i in 0..LINES {
            let fall = |t: f32| (-6.907_755 * LENGTHS[i] / (48_000.0 * t)).exp();
            keep[i] = fall(seconds);
            let ratio = fall(high) / keep[i];
            soft[i] = (1.0 - ratio) / (1.0 + ratio);
            power += keep[i] * keep[i] / LINES as f32;
            let speed = 0.31 + 0.053 * i as f32;
            let sway = |phase: f32| (LENGTHS[i] + 7.0 * (phase * speed + i as f32 * 2.4).sin()) * scale;
            let (from, to) = (sway(self.phase), sway(self.phase + step));
            // 块内延迟线性移动；从偏大的一端取整，保证小数部分始终非负。
            whole[i] = from.min(to).floor() as usize;
            part[i] = from - whole[i] as f32;
            slope[i] = (to - from) / BLOCK as f32;
        }
        self.phase += step;
        // 尾巴越长累积的能量越多，按稳态能量补偿，免得长音糊成一片。
        let feed = (1.0 - power).sqrt() * 0.5;
        let pre = [(0.017 * rate) as usize, (0.0193 * rate) as usize];
        let low_cut = 1.0 - (-TAU * 110.0 / rate).exp();
        let mask = self.lines.len() - 1;
        let mut out = [[0.0; BLOCK]; 2];
        for s in 0..BLOCK {
            let mut x = [0.0; 2];
            for side in 0..2 {
                let raw = self.before[side].read(pre[side]);
                self.before[side].write(input[side][s] + 1e-18);
                self.cut[side] += low_cut * (raw - self.cut[side]);
                let mut v = (raw - self.cut[side]) * feed;
                for (stage, delay) in self.diffuse[side].iter_mut().enumerate() {
                    let k = if stage < 2 { 0.72 } else { 0.6 };
                    let old = delay.read((DIFFUSERS[side][stage] * scale) as usize);
                    let new = v - k * old;
                    delay.write(new);
                    v = old + k * new;
                }
                x[side] = v;
            }
            let mut v = [0.0; LINES];
            for i in 0..LINES {
                let back = self.at.wrapping_sub(whole[i]);
                let a = self.lines[back & mask][i];
                let b = self.lines[back.wrapping_sub(1) & mask][i];
                v[i] = a + (b - a) * part[i];
            }
            for i in 0..LINES {
                part[i] += slope[i];
                self.low[i] = v[i] + soft[i] * (self.low[i] - v[i]);
                v[i] = self.low[i] * keep[i];
            }
            let (mut l, mut r) = (0.0, 0.0);
            for pair in v.chunks_exact(4) {
                l += pair[0] - pair[2];
                r += pair[1] - pair[3];
            }
            out[0][s] = l;
            out[1][s] = r;
            mix16(&mut v);
            for i in 0..LINES {
                v[i] += if i & 4 == 0 { x[i & 1] } else { -x[i & 1] };
            }
            self.lines[self.at & mask] = v;
            self.at = self.at.wrapping_add(1);
        }
        out
    }
}

/// 快速哈达玛变换，除以 4 后是正交的，不增减能量。
#[inline]
fn mix16(v: &mut [f32; LINES]) {
    for _ in 0..4 {
        let mut w = [0.0; LINES];
        for i in 0..LINES / 2 {
            w[i] = v[2 * i] + v[2 * i + 1];
            w[i + LINES / 2] = v[2 * i] - v[2 * i + 1];
        }
        *v = w;
    }
    for x in v {
        *x *= 0.25;
    }
}

/// 左右交替的回声，每次反射都暗一点、薄一点。
struct Echo {
    lines: [Delay; 2],
    low: [f32; 2],
    thin: [f32; 2],
}

const ECHO_SECONDS: [f32; 2] = [0.375, 0.4375];

impl Echo {
    fn new(rate: f32) -> Self {
        Self { lines: ECHO_SECONDS.map(|t| Delay::new(t * rate)), low: [0.0; 2], thin: [0.0; 2] }
    }

    fn run(&mut self, input: &[Block; 2], amount: [f32; 2], rate: f32) -> [Block; 2] {
        let back = ECHO_SECONDS.map(|t| (t * rate) as usize);
        let soft = 1.0 - (-TAU * 3200.0 / rate).exp();
        let thin = 1.0 - (-TAU * 180.0 / rate).exp();
        let slope = (amount[1] - amount[0]) / BLOCK as f32;
        let mut amount = amount[0];
        let mut out = [[0.0; BLOCK]; 2];
        for s in 0..BLOCK {
            amount += slope;
            let mut wet = [0.0; 2];
            for side in 0..2 {
                self.low[side] += soft * (self.lines[side].read(back[side]) - self.low[side]);
                self.thin[side] += thin * (self.low[side] - self.thin[side]);
                wet[side] = self.low[side] - self.thin[side];
                out[side][s] = wet[side];
            }
            let loop_gain = 0.25 + 0.4 * amount;
            for side in 0..2 {
                // 送入量随回声量归零，关掉回声后线里剩下的自己散尽。
                self.lines[side].write(input[side][s] * amount * 0.7 + wet[1 - side] * loop_gain + 1e-18);
            }
        }
        out
    }
}

/// 提前几块看到峰值，增益在峰值到来以前平滑落下；输出不会超过 `CEILING`。
struct Limiter {
    ahead: [[Block; 2]; AHEAD],
    /// `need[i]` 是 `ahead[i]` 这一块要求的增益。
    need: [f32; AHEAD],
    gain: f32,
}

const AHEAD: usize = 5;
pub(super) const CEILING: f32 = 0.89;
const KNEE: f32 = 0.5;
/// 混音总增益：十来个中等响度的音叠在一起，大约落在限幅拐点以下。
const GAIN: f32 = 1.4;

impl Limiter {
    fn run(&mut self, io: &mut [Block; 2], rate: f32) {
        let peak = io.iter().flatten().fold(0.0f32, |a, x| a.max(x.abs()));
        let need = if peak <= KNEE {
            1.0
        } else {
            // 超过拐点后逐渐压缩，无论多响都只能趋近上限。
            let over = (peak - KNEE) / (CEILING - KNEE);
            (KNEE + (CEILING - KNEE) * over / (1.0 + over)) / peak
        };
        let now = std::mem::replace(&mut self.ahead[0], *io);
        self.ahead.rotate_left(1);
        let first = self.need[0];
        self.need[0] = need;
        self.need.rotate_left(1);
        // 现在输出的一块要求 `first`；它末尾的增益还要为后面几块预先下降。
        let mut target = first;
        for (i, need) in self.need.iter().enumerate() {
            let early = i as f32 / AHEAD as f32;
            target = target.min(1.0 - (1.0 - need) * (1.0 - early));
        }
        let rise = 1.0 - (-(BLOCK as f32) / (rate * 0.25)).exp();
        let end = target.min(self.gain + (1.0 - self.gain) * rise);
        let slope = (end - self.gain) / BLOCK as f32;
        for (side, block) in io.iter_mut().enumerate() {
            let mut gain = self.gain;
            for (x, now) in block.iter_mut().zip(now[side]) {
                gain += slope;
                *x = now * gain;
            }
        }
        self.gain = end;
    }
}

/// 要平滑到达的目标值。
struct Slide {
    now: f32,
    to: f32,
}

impl Slide {
    fn next(&mut self, seconds: f32, rate: f32) -> [f32; 2] {
        let from = self.now;
        self.now += (self.to - from) * (1.0 - (-(BLOCK as f32) / (rate * seconds)).exp());
        if (self.to - self.now).abs() < 1e-5 {
            self.now = self.to;
        }
        [from, self.now]
    }
}

pub(super) struct Space {
    rate: f32,
    size: Slide,
    echo: Slide,
    damp: Slide,
    master: Slide,
    open: Slide,
    reverb: Reverb,
    echoes: Echo,
    muffle: [Lowpass; 2],
    slow: [f32; 2],
    limiter: Limiter,
    /// 连续多少块几乎没有声音；够久了就不再计算混响。
    idle: u32,
}

impl Space {
    pub fn new(rate: f32) -> Self {
        let slide = |x| Slide { now: x, to: x };
        Self {
            rate,
            size: slide(0.4),
            echo: slide(0.0),
            damp: slide(0.0),
            master: slide(1.0),
            open: slide(1.0),
            reverb: Reverb::new(rate),
            echoes: Echo::new(rate),
            muffle: [Lowpass::default(); 2],
            slow: [0.0; 2],
            limiter: Limiter { ahead: [[[0.0; BLOCK]; 2]; AHEAD], need: [1.0; AHEAD], gain: 1.0 },
            idle: u32::MAX,
        }
    }

    pub fn room(&mut self, size: f32, echo: f32, damp: f32) {
        (self.size.to, self.echo.to, self.damp.to) = (size, echo, damp);
        self.settle();
    }

    pub fn master(&mut self, gain: f32) {
        self.master.to = gain;
        self.settle();
    }

    /// 还没出过声时直接就位，开头的音不会听到参数从默认值滑过来。
    fn settle(&mut self) {
        if self.idle == u32::MAX {
            for slide in [&mut self.size, &mut self.echo, &mut self.damp, &mut self.master] {
                slide.now = slide.to;
            }
        }
    }

    pub fn open(&mut self, open: bool) {
        self.open.to = f32::from(open);
    }

    /// `sounding` 是这一块有没有音在响。返回可以直接播放的立体声。
    pub fn run(&mut self, bus: &mut Bus, sounding: bool) -> [Block; 2] {
        let rate = self.rate;
        let size = self.size.next(0.4, rate);
        let echo = self.echo.next(0.2, rate);
        let damp = self.damp.next(0.12, rate);
        let master = self.master.next(0.12, rate);
        let open = self.open.next(0.012, rate);
        if sounding {
            self.idle = 0;
        } else if self.idle as f32 * BLOCK as f32 > rate {
            return [[0.0; BLOCK]; 2];
        }

        let echoes = self.echoes.run(&bus.wet, echo, rate);
        for side in 0..2 {
            for s in 0..BLOCK {
                bus.wet[side][s] += 0.6 * echoes[side][s];
            }
        }
        let tail = self.reverb.run(&bus.wet, size[1], damp[1], rate);
        let wet = size.map(|s| 1.5 * s.sqrt() * (0.35 + 0.65 * s));
        let mut out = [[0.0; BLOCK]; 2];
        for side in 0..2 {
            for s in 0..BLOCK {
                let t = (s + 1) as f32 / BLOCK as f32;
                let wet = wet[0] + (wet[1] - wet[0]) * t;
                out[side][s] = GAIN * (bus.dry[side][s] + echoes[side][s] + wet * tail[side][s]);
            }
        }

        // 发闷：两级低通从两万赫兹一直收到几百赫兹。完全不闷时原样通过。
        let mut dull = out;
        let cut = 20_000.0 * (0.018f32).powf(damp[1].powf(0.7));
        for filter in &mut self.muffle {
            filter.run(&mut dull, cut, 1.35, rate);
        }
        let rumble = 1.0 - (-TAU * 9.0 / rate).exp();
        let mut loudest = 0.0f32;
        for side in 0..2 {
            for s in 0..BLOCK {
                let t = (s + 1) as f32 / BLOCK as f32;
                let ramp = |x: [f32; 2]| x[0] + (x[1] - x[0]) * t;
                let blend = (ramp(damp) * 12.0).min(1.0);
                let x = out[side][s] + (dull[side][s] - out[side][s]) * blend;
                self.slow[side] += rumble * (x - self.slow[side]);
                let x = x - self.slow[side];
                loudest = loudest.max(x.abs());
                out[side][s] = x * ramp(master) * ramp(open);
            }
        }
        if !loudest.is_finite() {
            // 理论上到不了这里；万一出现非数，清空重来，不把它送进扬声器。
            self.clear();
            return [[0.0; BLOCK]; 2];
        }
        self.idle = if loudest < 3e-6 { self.idle.saturating_add(1) } else { 0 };
        self.limiter.run(&mut out, rate);
        out
    }

    fn clear(&mut self) {
        self.reverb.lines.fill([0.0; LINES]);
        self.reverb.low = [0.0; LINES];
        self.reverb.cut = [0.0; 2];
        let echoes = self.echoes.lines.iter_mut();
        for delay in self.reverb.before.iter_mut().chain(self.reverb.diffuse.iter_mut().flatten()).chain(echoes) {
            delay.line.fill(0.0);
        }
        (self.echoes.low, self.echoes.thin) = ([0.0; 2], [0.0; 2]);
        self.muffle = [Lowpass::default(); 2];
        self.slow = [0.0; 2];
    }
}
