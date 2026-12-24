//! 八种音色。一个 `Tone` 是一个正在响的音，音符和持续音共用同一套音色。
//!
//! 每种音色先以固定的中等强度合成一块立体声，再统一乘上包络、响度和声像。
//! 固定长度的数组循环都写成编译器能向量化的样子。

use super::{BLOCK, Block, amplitude};
use std::f32::consts::{PI, TAU};

pub const VOICES: usize = 8;
const BELL: usize = 0;
const GLASS: usize = 1;
const BOX: usize = 2;
const FLUTE: usize = 3;
const PAD: usize = 4;
const PLUCK: usize = 5;
const VOWEL: usize = 6;

struct Traits {
    /// 起音秒数。
    attack: f32,
    /// 松开以后衰减 60 dB 的秒数。
    release: f32,
    /// 配平：各音色在同样的响度参数下听起来差不多响。
    trim: f32,
    /// 送进混响的比例。
    wet: f32,
}

const TRAITS: [Traits; VOICES] = [
    Traits { attack: 0.0025, release: 9.0, trim: 0.20, wet: 0.85 },
    Traits { attack: 0.32, release: 2.4, trim: 0.20, wet: 1.0 },
    Traits { attack: 0.002, release: 6.0, trim: 0.27, wet: 0.8 },
    Traits { attack: 0.07, release: 0.45, trim: 0.23, wet: 0.85 },
    Traits { attack: 0.45, release: 2.2, trim: 0.23, wet: 0.8 },
    Traits { attack: 0.004, release: 1.4, trim: 0.18, wet: 0.65 },
    Traits { attack: 0.14, release: 0.9, trim: 0.23, wet: 0.95 },
    Traits { attack: 0.7, release: 2.6, trim: 0.21, wet: 0.4 },
];

/// 衰减 60 dB 对应的自然对数。
const LN60: f32 = 6.907_755;

#[derive(Clone, Copy)]
pub(super) struct Rand(u32);

impl Rand {
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995 | 1)
    }

    /// -1..1。
    #[inline]
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f32 * (1.0 / 2_147_483_648.0)
    }
}

/// 缓慢而平滑的随机起伏，范围 -1..1。
#[derive(Clone, Copy)]
struct Drift {
    from: f32,
    to: f32,
    t: f32,
    step: f32,
}

impl Drift {
    /// `hz` 是每秒换几次方向。
    fn new(rand: &mut Rand, hz: f32, rate: f32) -> Self {
        Self { from: rand.next(), to: rand.next(), t: 0.5 + 0.5 * rand.next(), step: hz * BLOCK as f32 / rate }
    }

    fn next(&mut self, rand: &mut Rand) -> f32 {
        self.t += self.step;
        if self.t >= 1.0 {
            self.t -= self.t.floor();
            self.from = self.to;
            self.to = rand.next();
        }
        self.from + (self.to - self.from) * smooth(self.t)
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn cents(c: f32) -> f32 {
    (c / 1200.0).exp2()
}

/// 等功率声像。
fn pan_gains(pan: f32) -> [f32; 2] {
    let angle = (pan + 1.0) * PI / 4.0;
    [angle.cos(), angle.sin()]
}

const LANES: usize = 16;
type Bank16 = [f32; LANES];

/// 十六个正弦分音，用复数旋转递推，没有查表噪声。
#[derive(Clone, Copy)]
struct Sines {
    re: Bank16,
    im: Bank16,
    gain: Bank16,
    pan: [Bank16; 2],
}

impl Sines {
    fn new(rand: &mut Rand, width: f32) -> Self {
        let mut pan = [[0.0; LANES]; 2];
        for i in 0..LANES {
            [pan[0][i], pan[1][i]] = pan_gains(rand.next() * width);
        }
        Self { re: [1.0; LANES], im: [0.0; LANES], gain: [0.0; LANES], pan }
    }

    /// `hz` 是各分音的频率，`gain` 是块末要到达的幅度。
    fn add(&mut self, out: &mut [Block; 2], hz: &Bank16, gain: &Bank16, rate: f32) {
        let mut turn = [[0.0; LANES]; 2];
        let mut slope = [0.0; LANES];
        for i in 0..LANES {
            // 贴近奈奎斯特频率的分音淡掉，不折叠回来。
            let room = ((rate * 0.46 - hz[i]) / (rate * 0.06)).clamp(0.0, 1.0);
            slope[i] = (gain[i] * room - self.gain[i]) / BLOCK as f32;
            let (sin, cos) = (hz[i].min(rate * 0.49) * TAU / rate).sin_cos();
            turn[0][i] = cos;
            turn[1][i] = sin;
        }
        // 每八个分音一组，状态取成局部变量，内层循环整个留在向量寄存器里。
        for at in (0..LANES).step_by(8) {
            let lanes = |x: &Bank16| -> Bank8 { x[at..at + 8].try_into().unwrap() };
            let (mut re, mut im, mut level) = (lanes(&self.re), lanes(&self.im), lanes(&self.gain));
            let (cos, sin, slope) = (lanes(&turn[0]), lanes(&turn[1]), lanes(&slope));
            let (pan_l, pan_r) = (lanes(&self.pan[0]), lanes(&self.pan[1]));
            let [left, right] = &mut *out;
            for (l, r) in left.iter_mut().zip(right) {
                let mut a = [0.0; 8];
                let mut b = [0.0; 8];
                for i in 0..8 {
                    level[i] += slope[i];
                    let v = im[i] * level[i];
                    a[i] = v * pan_l[i];
                    b[i] = v * pan_r[i];
                    let next = re[i] * cos[i] - im[i] * sin[i];
                    im[i] = re[i] * sin[i] + im[i] * cos[i];
                    re[i] = next;
                }
                *l += sum8(&a);
                *r += sum8(&b);
            }
            self.re[at..at + 8].copy_from_slice(&re);
            self.im[at..at + 8].copy_from_slice(&im);
            self.gain[at..at + 8].copy_from_slice(&level);
        }
        // 把舍入误差造成的长度漂移拉回单位圆。
        for i in 0..LANES {
            let fix = 1.5 - 0.5 * (self.re[i] * self.re[i] + self.im[i] * self.im[i]);
            self.re[i] *= fix;
            self.im[i] *= fix;
        }
    }

    fn quiet(&self) -> bool {
        self.gain.iter().all(|g| g.abs() < 3e-5)
    }
}

#[inline]
fn sum4(x: &[f32]) -> f32 {
    (x[0] + x[1]) + (x[2] + x[3])
}

#[inline]
fn sum8(x: &Bank8) -> f32 {
    let mut half = [0.0; 4];
    for i in 0..4 {
        half[i] = x[i] + x[i + 4];
    }
    sum4(&half)
}

type Bank8 = [f32; 8];

/// 八个锯齿波，跳变处用多项式修圆以压低混叠。
#[derive(Clone, Copy)]
struct Saws {
    phase: Bank8,
    pan: [Bank8; 2],
}

impl Saws {
    fn new(rand: &mut Rand, pans: Bank8, gains: Bank8) -> Self {
        let mut pan = [[0.0; 8]; 2];
        for i in 0..8 {
            let [l, r] = pan_gains(pans[i]);
            pan[0][i] = l * gains[i];
            pan[1][i] = r * gains[i];
        }
        Self { phase: [0.0; 8].map(|_: f32| 0.5 + 0.5 * rand.next()), pan }
    }

    fn add(&mut self, out: &mut [Block; 2], hz: &Bank8, rate: f32) {
        let step = hz.map(|hz| (hz / rate).min(0.4));
        let inverse = step.map(|s| 1.0 / s);
        let mut phase = self.phase;
        let [left, right] = out;
        for (l, r) in left.iter_mut().zip(right) {
            let mut a = [0.0; 8];
            let mut b = [0.0; 8];
            for i in 0..8 {
                let t = phase[i];
                let head = (1.0 - t * inverse[i]).max(0.0);
                let tail = (1.0 - (1.0 - t) * inverse[i]).max(0.0);
                let v = 2.0 * t - 1.0 + head * head - tail * tail;
                a[i] = v * self.pan[0][i];
                b[i] = v * self.pan[1][i];
                let next = t + step[i];
                phase[i] = if next >= 1.0 { next - 1.0 } else { next };
            }
            *l += sum8(&a);
            *r += sum8(&b);
        }
        self.phase = phase;
    }
}

/// 八个并联的带通，前四个处理左路，后四个处理右路。峰值增益为 1。
#[derive(Clone, Copy)]
struct Bands {
    low: Bank8,
    band: Bank8,
}

impl Bands {
    const NEW: Self = Self { low: [0.0; 8], band: [0.0; 8] };

    fn run(&mut self, input: &[Block; 2], hz: &Bank8, width: &Bank8, gain: &Bank8, rate: f32) -> [Block; 2] {
        let mut c = [[0.0; 8]; 4];
        for i in 0..8 {
            let g = (PI * hz[i].min(rate * 0.45) / rate).tan();
            let k = width[i] / hz[i];
            let a1 = 1.0 / (1.0 + g * (g + k));
            c[0][i] = a1;
            c[1][i] = g * a1;
            c[2][i] = g * g * a1;
            c[3][i] = k * gain[i];
        }
        let (mut low, mut band) = (self.low, self.band);
        let mut out = [[0.0; BLOCK]; 2];
        for s in 0..BLOCK {
            let (l, r) = (input[0][s], input[1][s]);
            let x = [l, l, l, l, r, r, r, r];
            let mut y = [0.0; 8];
            for i in 0..8 {
                let v3 = x[i] - low[i];
                let v1 = c[0][i] * band[i] + c[1][i] * v3;
                let v2 = low[i] + c[1][i] * band[i] + c[2][i] * v3;
                band[i] = 2.0 * v1 - band[i];
                low[i] = 2.0 * v2 - low[i];
                y[i] = v1 * c[3][i];
            }
            out[0][s] = sum4(&y[..4]);
            out[1][s] = sum4(&y[4..]);
        }
        (self.low, self.band) = (low, band);
        out
    }
}

fn twice(x: [f32; 4]) -> Bank8 {
    [x[0], x[1], x[2], x[3], x[0], x[1], x[2], x[3]]
}

/// 立体声二阶低通。
#[derive(Clone, Copy, Default)]
pub(super) struct Lowpass {
    low: [f32; 2],
    band: [f32; 2],
}

impl Lowpass {
    pub fn run(&mut self, io: &mut [Block; 2], hz: f32, damping: f32, rate: f32) {
        let g = (PI * hz.min(rate * 0.45) / rate).tan();
        let a1 = 1.0 / (1.0 + g * (g + damping));
        let (a2, a3) = (g * a1, g * g * a1);
        for (side, block) in io.iter_mut().enumerate() {
            let (mut low, mut band) = (self.low[side], self.band[side]);
            for x in block {
                let v3 = *x - low;
                let v1 = a1 * band + a2 * v3;
                let v2 = low + a2 * band + a3 * v3;
                band = 2.0 * v1 - band;
                low = 2.0 * v2 - low;
                *x = v2;
            }
            (self.low[side], self.band[side]) = (low, band);
        }
    }
}

/// 敲击时那一下短促的噪声。
#[derive(Clone, Copy)]
struct Tick {
    level: f32,
    keep: f32,
    soft: f32,
    state: [f32; 2],
}

impl Tick {
    fn new(level: f32, seconds: f32, hz: f32, rate: f32) -> Self {
        Self {
            level,
            keep: (-LN60 / (seconds * rate)).exp(),
            soft: 1.0 - (-TAU * hz / rate).exp(),
            state: [0.0; 2],
        }
    }

    fn add(&mut self, out: &mut [Block; 2], rand: &mut Rand) {
        if self.level < 1e-5 {
            return;
        }
        for s in 0..BLOCK {
            self.level *= self.keep;
            // 两级相减得到一个宽带通，去掉闷响和刺耳的顶端。
            self.state[0] += self.soft * (rand.next() * self.level - self.state[0]);
            self.state[1] += self.soft * 0.3 * (self.state[0] - self.state[1]);
            let v = self.state[0] - self.state[1];
            out[0][s] += v;
            out[1][s] += v;
        }
    }
}

/// 敲击类音色的一个分音：频率比、固定频差、幅度、440 Hz 处衰减 60 dB 的秒数。
type Partial = (f32, f32, f32, f32);

// 分音成对出现、相差零点几赫兹，衰减时会缓慢地拍动，像真的金属那样不完全对称。
const BELL_PARTIALS: [Partial; LANES] = [
    (0.5, -0.11, 0.17, 8.5),
    (0.5, 0.12, 0.15, 7.5),
    (1.0, -0.22, 0.52, 5.6),
    (1.0, 0.21, 0.40, 4.8),
    (1.183, 0.0, 0.08, 3.4),
    (1.183, 0.7, 0.04, 3.0),
    (1.506, 0.0, 0.12, 2.6),
    (2.0, -0.38, 0.38, 3.4),
    (2.0, 0.41, 0.28, 2.9),
    (2.514, 0.0, 0.08, 1.7),
    (2.662, 0.0, 0.07, 1.5),
    (3.011, -0.5, 0.21, 2.0),
    (3.011, 0.6, 0.12, 1.7),
    (4.166, 0.0, 0.20, 1.4),
    (5.433, 0.0, 0.14, 0.95),
    (6.796, 0.0, 0.09, 0.6),
];

// 一端固定的簧片：第二、第三振动模态在 6.27 和 17.55 倍，很快消失，留下近乎纯的基音。
const BOX_PARTIALS: [Partial; LANES] = [
    (1.0, -0.15, 0.62, 3.2),
    (1.0, 0.35, 0.34, 2.5),
    (2.003, 0.0, 0.13, 1.5),
    (3.01, 0.0, 0.06, 0.9),
    (4.02, 0.0, 0.025, 0.6),
    (6.27, 0.0, 0.22, 0.38),
    (6.27, 3.0, 0.12, 0.30),
    (17.55, 0.0, 0.05, 0.09),
    (0.0, 210.0, 0.05, 0.10),
    (0.0, 395.0, 0.035, 0.08),
    (0.0, 730.0, 0.02, 0.05),
    (1.0, 0.0, 0.0, 1.0),
    (1.0, 0.0, 0.0, 1.0),
    (1.0, 0.0, 0.0, 1.0),
    (1.0, 0.0, 0.0, 1.0),
    (1.0, 0.0, 0.0, 1.0),
];

#[derive(Clone, Copy)]
struct Struck {
    sines: Sines,
    tick: Tick,
    /// 各分音此刻的幅度，按 `keep` 逐块衰减；持续音不衰减，缓慢地此起彼伏。
    level: Bank16,
    keep: Bank16,
    phase: f32,
}

#[derive(Clone, Copy)]
struct Glass {
    sines: Sines,
    bands: Bands,
    wobble: [Drift; 4],
}

#[derive(Clone, Copy)]
struct Flute {
    sines: Sines,
    bands: Bands,
    flutter: Drift,
    wander: Drift,
    vibrato: f32,
    speed: f32,
}

#[derive(Clone, Copy)]
struct Pad {
    saws: Saws,
    filter: Lowpass,
    wander: [Drift; 3],
    sway: f32,
}

#[derive(Clone, Copy)]
struct Vowel {
    saws: Saws,
    tilt: [[f32; 2]; 2],
    bands: Bands,
    wander: [Drift; 2],
    vibrato: f32,
}

#[derive(Clone, Copy)]
struct Wind {
    bands: Bands,
    gusts: [Drift; 6],
    pink: [[f32; 2]; 2],
}

/// 两根几乎同音的弦，各占 `Tone::line` 的一半。
#[derive(Clone, Copy)]
struct Strings {
    at: usize,
    pass: [[f32; 2]; 2],
    loss: [f32; 2],
    fill: [f32; 2],
    body: Bands,
    tick: Tick,
    swell: Drift,
}

// 各音色的状态就地存放，换音不分配内存，因此容许最大的一种撑大整个枚举。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy)]
enum Body {
    Struck(Struck),
    Glass(Glass),
    Flute(Flute),
    Pad(Pad),
    Strings(Strings),
    Vowel(Vowel),
    Wind(Wind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Life {
    Free,
    Held,
    Released,
    /// 被挤掉，几毫秒内淡完。
    Dying,
}

pub(super) struct Tone {
    pub life: Life,
    pub drone: bool,
    pub voice: usize,
    /// 最近的峰值，用来挑最轻的。
    pub peak: f32,
    rate: f32,
    /// 已响了几块，还要按住几块。
    age: u32,
    hold: u32,
    pitch: [f32; 2],
    loud: [f32; 2],
    bright: [f32; 2],
    pan: f32,
    rise: f32,
    rise_step: f32,
    fall: f32,
    fall_keep: f32,
    gain: f32,
    rand: Rand,
    body: Body,
    line: Box<[f32]>,
}

/// 一次发声的参数。
#[derive(Clone, Copy)]
pub(super) struct Start {
    pub pitch: f32,
    pub loud: f32,
    pub voice: i32,
    pub pan: f32,
    pub bright: f32,
    /// 按住多少秒；持续音没有。
    pub seconds: Option<f32>,
    pub seed: u32,
}

/// 干声与送往混响的声音。
pub(super) struct Bus {
    pub dry: [Block; 2],
    pub wet: [Block; 2],
}

impl Tone {
    pub fn new(rate: f32) -> Self {
        // 两根弦，各容得下最低音的一个周期。
        let half = ((rate / 20.0) as usize + 8).next_power_of_two();
        let mut rand = Rand::new(1);
        Self {
            life: Life::Free,
            drone: false,
            voice: 0,
            peak: 0.0,
            rate,
            age: 0,
            hold: 0,
            pitch: [440.0; 2],
            loud: [0.0; 2],
            bright: [0.5; 2],
            pan: 0.0,
            rise: 0.0,
            rise_step: 1.0,
            fall: 1.0,
            fall_keep: 1.0,
            gain: 0.0,
            body: Body::Wind(Wind {
                bands: Bands::NEW,
                gusts: [Drift::new(&mut rand, 1.0, rate); 6],
                pink: [[0.0; 2]; 2],
            }),
            rand,
            line: vec![0.0; half * 2].into(),
        }
    }

    fn blocks(&self, seconds: f32) -> f32 {
        seconds * self.rate / BLOCK as f32
    }

    /// 每块乘上它，`seconds` 秒后衰减 60 dB。
    fn keep(&self, seconds: f32) -> f32 {
        (-LN60 / self.blocks(seconds)).exp()
    }

    pub fn start(&mut self, s: Start) {
        let voice = s.voice as usize;
        let traits = &TRAITS[voice];
        self.life = Life::Held;
        self.drone = s.seconds.is_none();
        self.voice = voice;
        self.age = 0;
        self.hold = s.seconds.map_or(u32::MAX, |t| self.blocks(t).ceil().max(1.0) as u32);
        self.pitch = [s.pitch; 2];
        self.loud = [if self.drone { 0.0 } else { amplitude(s.loud) }, amplitude(s.loud)];
        self.bright = [s.bright; 2];
        self.pan = s.pan;
        // 短音没有时间慢慢起，起音缩到按住时长以内。
        let attack = match s.seconds {
            Some(t) => traits.attack.min((t * 0.6).max(0.03)),
            None => 0.02,
        };
        self.rise = 0.0;
        self.rise_step = (1.0 / self.blocks(attack)).min(1.0);
        self.fall = 1.0;
        self.fall_keep = 1.0;
        self.gain = 0.0;
        self.peak = self.loud[1] * traits.trim;
        self.rand = Rand::new(s.seed);
        self.body = self.build(s);
    }

    fn build(&mut self, s: Start) -> Body {
        let rate = self.rate;
        let drone = self.drone;
        let mut rand = self.rand;
        let r = &mut rand;
        let body = match s.voice as usize {
            v @ (BELL | BOX) => {
                let (partials, tick) = if v == BELL {
                    (&BELL_PARTIALS, Tick::new(0.5, 0.022, (s.pitch * 6.0).min(7000.0), rate))
                } else {
                    (&BOX_PARTIALS, Tick::new(0.6, 0.009, 6500.0, rate))
                };
                let slow = (440.0 / s.pitch).powf(0.45).clamp(0.3, 2.4);
                let mut level = [0.0; LANES];
                let mut keep = [1.0; LANES];
                for (i, &(ratio, shift, amp, seconds)) in partials.iter().enumerate() {
                    // 敲得轻，高分音按次序更弱。
                    let height = (ratio + shift / s.pitch).max(1.0).ln();
                    let dull = (1.0 - s.bright) * 1.3 * height;
                    level[i] = amp * (-dull).exp();
                    let own = if ratio == 0.0 { 1.0 } else { slow };
                    if !drone {
                        keep[i] = self.keep(seconds * own);
                    }
                }
                Body::Struck(Struck {
                    sines: Sines::new(r, 0.45),
                    tick: if drone { Tick { level: 0.0, ..tick } } else { Tick { level: tick.level * s.bright, ..tick } },
                    level,
                    keep,
                    phase: r.next() * PI,
                })
            }
            GLASS => Body::Glass(Glass {
                sines: Sines::new(r, 0.7),
                bands: Bands::NEW,
                wobble: [2.1, 1.3, 0.7, 3.4].map(|hz| Drift::new(r, hz, rate)),
            }),
            FLUTE => Body::Flute(Flute {
                sines: Sines::new(r, 0.15),
                bands: Bands::NEW,
                flutter: Drift::new(r, 17.0, rate),
                wander: Drift::new(r, 2.2, rate),
                vibrato: 0.0,
                speed: 4.9 + 0.35 * r.next(),
            }),
            PAD => Body::Pad(Pad {
                saws: Saws::new(
                    r,
                    [-0.95, 0.95, -0.6, 0.6, -0.25, 0.25, 0.4, -0.4],
                    [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.12, 0.12],
                ),
                filter: Lowpass::default(),
                wander: [0.6, 0.45, 0.23].map(|hz| Drift::new(r, hz, rate)),
                sway: r.next() * PI,
            }),
            PLUCK => {
                let tick = Tick::new(if drone { 0.0 } else { 0.25 * s.bright }, 0.012, 3200.0, rate);
                let mut strings = Strings {
                    at: 0,
                    pass: [[0.0; 2]; 2],
                    loss: [0.0; 2],
                    fill: [0.0; 2],
                    body: Bands::NEW,
                    tick,
                    swell: Drift::new(r, 0.5, rate),
                };
                self.string_up(&mut strings, s, r);
                Body::Strings(strings)
            }
            VOWEL => Body::Vowel(Vowel {
                saws: Saws::new(
                    r,
                    [-0.8, 0.8, -0.35, 0.35, 0.0, 0.0, -0.6, 0.6],
                    [0.5, 0.5, 0.55, 0.55, 0.3, 0.3, 0.35, 0.35],
                ),
                tilt: [[0.0; 2]; 2],
                bands: Bands::NEW,
                wander: [5.0, 0.7].map(|hz| Drift::new(r, hz, rate)),
                vibrato: r.next() * PI,
            }),
            _ => Body::Wind(Wind {
                bands: Bands::NEW,
                gusts: [0.31, 0.27, 0.9, 0.7, 0.19, 1.7].map(|hz| Drift::new(r, hz, rate)),
                pink: [[0.0; 2]; 2],
            }),
        };
        self.rand = rand;
        body
    }

    /// 把弦拉到拨弦前的形状：谐波按拨弦位置分布，触感越亮高次谐波越多。
    fn string_up(&mut self, strings: &mut Strings, s: Start, r: &mut Rand) {
        self.line.fill(0.0);
        if self.drone {
            return;
        }
        let half = self.line.len() / 2;
        let slope = 1.6 - 0.8 * s.bright;
        let count = ((self.rate * 0.4 / s.pitch) as usize).clamp(1, 28);
        let step = TAU * s.pitch / self.rate;
        let len = (self.rate / s.pitch).ceil() as usize + 2;
        for k in 1..=count {
            let n = k as f32;
            let amp = (n * PI * 0.19).sin() / n.powf(slope) * 1.6;
            let (mut im, mut re) = (r.next() * PI).sin_cos();
            let (sin, cos) = (n * step).sin_cos();
            for i in 0..len {
                self.line[half - len + i] += im * amp;
                self.line[2 * half - len + i] += im * amp;
                (re, im) = (re * cos - im * sin, re * sin + im * cos);
            }
        }
        // 滤波器的状态也从这段波形接上，否则接缝处的跳变会在弦里一圈圈地转，听着发刺。
        for n in 0..2 {
            let (whole, part) = string_delay(self.rate, s.pitch, n, s.bright, false);
            let line = &self.line[n * half..][..half];
            let near = line[half - whole - 1];
            let before = mix(near, line[half - whole - 2], part + 0.4);
            strings.pass[n] = [near, before];
            strings.loss[n] = before;
        }
    }

    pub fn release(&mut self) {
        if self.life == Life::Held {
            self.life = Life::Released;
            let t = TRAITS[self.voice].release;
            self.fall_keep = self.keep(if self.drone { t.max(1.2) } else { t });
        }
    }

    #[cfg(test)]
    pub fn pitch(&self) -> f32 {
        self.pitch[0]
    }

    /// 让位：约十毫秒内淡完。
    pub fn steal(&mut self) {
        self.life = Life::Dying;
        self.fall_keep = self.keep(0.012);
    }

    /// 刚起音的音还没长到该有的响度，按目标响度比较，免得一起头就被挤掉。
    pub fn weight(&self) -> f32 {
        if self.rise < 1.0 && self.life == Life::Held {
            self.peak.max(self.loud[1] * TRAITS[self.voice].trim)
        } else {
            self.peak
        }
    }

    pub fn aim(&mut self, pitch: f32, loud: f32, bright: f32) {
        self.pitch[1] = pitch;
        self.loud[1] = amplitude(loud);
        self.bright[1] = bright;
        if self.life == Life::Released {
            self.life = Life::Held;
            self.fall_keep = 1.0;
            // 从现在的音量接着长回去。
            self.loud[0] *= self.fall;
            self.fall = 1.0;
        }
    }

    pub fn render(&mut self, bus: &mut Bus) {
        if self.age >= self.hold {
            self.release();
        }
        let glide = |seconds: f32| 1.0 - (-(BLOCK as f32) / (self.rate * seconds)).exp();
        if self.drone {
            let k = glide(0.07);
            self.pitch[0] *= (self.pitch[1] / self.pitch[0]).powf(k);
            self.loud[0] += (self.loud[1] - self.loud[0]) * glide(0.16);
            self.bright[0] += (self.bright[1] - self.bright[0]) * glide(0.12);
        }
        self.rise = (self.rise + self.rise_step).min(1.0);
        self.fall *= self.fall_keep;

        let mut out = [[0.0; BLOCK]; 2];
        let pitch = self.pitch[0];
        let bright = self.bright[0];
        let mut done = false;
        let seconds = self.age as f32 * BLOCK as f32 / self.rate;
        let (rate, drone, rand) = (self.rate, self.drone, &mut self.rand);
        match &mut self.body {
            Body::Struck(b) => {
                let partials = if self.voice == BELL { &BELL_PARTIALS } else { &BOX_PARTIALS };
                let mut hz = [0.0; LANES];
                let mut gain = [0.0; LANES];
                b.phase += TAU * 0.13 * BLOCK as f32 / rate;
                for i in 0..LANES {
                    hz[i] = partials[i].0 * pitch + partials[i].1;
                    b.level[i] *= b.keep[i];
                    gain[i] = b.level[i];
                    if drone {
                        // 每个分音按自己的快慢明灭；亮度实时控制高分音。
                        let slow = 0.6 + 0.4 * (b.phase * (1.0 + 0.23 * i as f32) + i as f32).sin();
                        let above = partials[i].0.max(1.0).ln();
                        gain[i] = partials[i].2 * slow * (-(1.0 - bright) * 1.8 * above).exp();
                    }
                }
                b.sines.add(&mut out, &hz, &gain, rate);
                b.tick.add(&mut out, rand);
                done = !drone && b.sines.quiet();
            }
            Body::Glass(b) => {
                let w = b.wobble.each_mut().map(|d| d.next(rand));
                let bend = cents(1.5 * w[2]);
                // 三个几乎重合的基音慢慢拍动，是手指绕着杯沿走的样子。
                let ratios = [1.0, 1.0, 1.0, 2.0, 2.0, 3.0, 4.0, 2.32, 4.25, 0.5];
                let shift = [0.0, 0.62, -0.47, 0.0, 0.9, 0.0, 0.0, 0.0, 0.0, 0.0];
                let up = 0.35 + 1.3 * bright;
                let amps = [
                    0.52 * (1.0 + 0.16 * w[0]),
                    0.30 * (1.0 + 0.3 * w[1]),
                    0.26 * (1.0 - 0.3 * w[1]),
                    0.075 * up * (1.0 + 0.4 * w[2]),
                    0.045 * up,
                    0.035 * up * (1.0 + 0.5 * w[0]),
                    0.012 * up * up,
                    0.022 * up * (1.0 - 0.6 * w[2]),
                    0.010 * up * up,
                    0.02,
                ];
                let mut hz = [pitch; LANES];
                let mut gain = [0.0; LANES];
                for i in 0..ratios.len() {
                    hz[i] = (pitch * ratios[i] + shift[i]) * bend;
                    gain[i] = amps[i];
                }
                b.sines.add(&mut out, &hz, &gain, rate);
                // 摩擦声：贴着音高的窄带噪声，加一点高处的沙沙声。
                let noise = noise(rand);
                let rub = 1.0 + 0.6 * w[3];
                let bands = twice([pitch, pitch * 2.32, 4300.0, 7600.0]);
                let width = twice([pitch * 0.05, pitch * 0.12, 2500.0, 4000.0]);
                let gains = twice([1.3 * rub, 0.12 * rub, 0.010 * rub * up, 0.006 * rub * up]);
                add(&mut out, &b.bands.run(&noise, &bands, &width, &gains, rate));
            }
            Body::Flute(b) => {
                b.vibrato += TAU * b.speed * BLOCK as f32 / rate;
                let wave = b.vibrato.sin();
                let deep = if drone { 0.7 } else { smooth((seconds - 0.25) / 0.7) };
                let flutter = b.flutter.next(rand);
                let wander = b.wander.next(rand);
                let start = if drone { 0.0 } else { (-seconds / 0.035).exp() };
                let bend = cents(11.0 * deep * wave + 4.0 * wander - 28.0 * start);
                let breath = 0.45 + 0.75 * bright + 0.10 * deep * wave + 0.06 * flutter + 0.05 * wander;
                let amps = [1.0, 0.46, 0.33, 0.12, 0.09, 0.045, 0.028, 0.016];
                let mut hz = [pitch; LANES];
                let mut gain = [0.0; LANES];
                for i in 0..amps.len() {
                    hz[i] = pitch * (i + 1) as f32 * bend;
                    // 气越足，泛音长得越快。
                    gain[i] = 0.72 * amps[i] * breath.powi(i as i32 + 1).min(1.6);
                }
                gain[1] += 0.35 * start;
                b.sines.add(&mut out, &hz, &gain, rate);
                let noise = noise(rand);
                let puff = (0.8 + 0.5 * flutter) * (1.0 + 3.0 * start);
                let bands = twice([pitch * bend, pitch * 2.0, (pitch * 4.5).min(6000.0), 8200.0]);
                let width = twice([pitch * 0.22, pitch * 0.5, pitch * 3.0, 6500.0]);
                let gains = twice([0.62 * puff, 0.13 * puff, 0.060 * puff, 0.036 * puff]);
                add(&mut out, &b.bands.run(&noise, &bands, &width, &gains, rate));
            }
            Body::Pad(b) => {
                let w = b.wander.each_mut().map(|d| d.next(rand));
                b.sway += TAU * 0.31 * BLOCK as f32 / rate;
                let mut hz = [0.0; 8];
                let detune = [-8.5, 7.5, -4.6, 5.2, 1.7, -1.2, 1203.0, 1197.5];
                for i in 0..8 {
                    let sway = (b.sway * (1.0 + 0.17 * i as f32) + i as f32 * 0.9).sin();
                    hz[i] = pitch * cents(detune[i] + 2.6 * sway + 1.5 * w[i % 3]);
                }
                b.saws.add(&mut out, &hz, rate);
                let swell = 0.55 + 0.45 * smooth(seconds / 1.4);
                let open = 180.0 + pitch * (1.6 + 6.5 * bright) + 3400.0 * bright * bright;
                let cut = (open * swell * (1.0 + 0.16 * w[2])).min(9000.0);
                b.filter.run(&mut out, cut, 1.25, rate);
                scale(&mut out, 0.76);
            }
            Body::Strings(b) => {
                let decay = (3.4 * (220.0 / pitch).powf(0.55)).clamp(0.5, 6.0);
                let noise = noise(rand);
                let swell = 0.75 + 0.45 * b.swell.next(rand);
                let half = self.line.len() / 2;
                for (n, out) in out.iter_mut().enumerate() {
                    let loss = string_loss(bright);
                    let period = rate / pitch;
                    let feed = if drone { decay.min(2.2) } else { decay * [1.0, 0.8][n] };
                    let g = (-LN60 * period / (rate * feed)).exp();
                    let (whole, part) = string_delay(rate, pitch, n, bright, drone);
                    // 固定音高用全通做小数延迟，不损失高频；滑动的音高用线性插值，没有暂态。
                    let turn = if drone { 0.0 } else { (0.6 - part) / (1.4 + part) };
                    let drive = if drone { 2.6 * (1.0 - g * g).sqrt() * swell } else { 0.0 };
                    let soft = 0.03 + 0.25 * bright * bright;
                    let line = &mut self.line[n * half..][..half];
                    let mask = half - 1;
                    for s in 0..BLOCK {
                        let at = b.at + s;
                        let back = at.wrapping_sub(whole);
                        let near = line[back & mask];
                        let y = if drone {
                            near + (line[back.wrapping_sub(1) & mask] - near) * part
                        } else {
                            let y = turn * (near - b.pass[n][1]) + b.pass[n][0];
                            b.pass[n] = [near, y];
                            y
                        };
                        let damped = g * (y + loss * (b.loss[n] - y));
                        b.loss[n] = y;
                        b.fill[n] += soft * (noise[n][s] - b.fill[n]);
                        line[at & mask] = damped + drive * b.fill[n] + 1e-18;
                        out[s] = y;
                    }
                }
                b.at = b.at.wrapping_add(BLOCK) & (half - 1);
                // 两根弦左右略分开，再加上箱体的几处共鸣。
                for s in 0..BLOCK {
                    let (l, r) = (out[0][s], out[1][s]);
                    out[0][s] = 0.72 * l + 0.28 * r;
                    out[1][s] = 0.28 * l + 0.72 * r;
                }
                b.tick.add(&mut out, rand);
                let room = b.body.run(
                    &out,
                    &[112.0, 218.0, 431.0, 905.0, 118.0, 207.0, 452.0, 870.0],
                    &[40.0, 70.0, 150.0, 420.0, 42.0, 66.0, 160.0, 400.0],
                    &twice([0.7, 0.7, 0.45, 0.25]),
                    rate,
                );
                add(&mut out, &room);
                // 高音衰减得快，听着更轻，补回一些。
                scale(&mut out, 0.8 * (pitch / 440.0).powf(0.45).min(2.0));
            }
            Body::Vowel(b) => {
                let jitter = b.wander[0].next(rand);
                let wander = b.wander[1].next(rand);
                b.vibrato += TAU * BLOCK as f32 / rate;
                let deep = if drone { 0.8 } else { smooth((seconds - 0.2) / 0.8) };
                let mut hz = [0.0; 8];
                let detune = [-7.0, 6.0, 3.5, -4.0, 0.0, 9.0, -11.0, 1.5];
                for i in 0..8 {
                    // 每位歌手的颤音快慢、相位都不同，合起来才像一群人。
                    let speed = 4.7 + 0.13 * i as f32;
                    let wave = (b.vibrato * speed + 1.9 * i as f32).sin();
                    let own = if i % 2 == 0 { jitter } else { -jitter };
                    hz[i] = pitch * cents(detune[i] + 14.0 * deep * wave + 3.0 * own + 4.0 * wander);
                }
                b.saws.add(&mut out, &hz, rate);
                // 声门脉冲比锯齿波更快地向高频衰减，气声另外混进去。
                let soft = 1.0 - (-TAU * (500.0 + 2200.0 * bright) / rate).exp();
                let noise = noise(rand);
                let air = 0.10 + 0.06 * bright;
                let mut chest = [[0.0; BLOCK]; 2];
                for side in 0..2 {
                    let [t, low] = &mut b.tilt[side];
                    for s in 0..BLOCK {
                        *t += soft * (out[side][s] - *t);
                        out[side][s] = *t + air * noise[side][s];
                        *low += (pitch * TAU / rate).min(0.5) * (*t - *low);
                        chest[side][s] = *low;
                    }
                }
                // 共振峰随音区从男声走到女声；暗的时候收成“呜”，亮的时候张成“啊”。
                let high = smooth((pitch / 130.0).log2() / 2.0);
                let open = smooth(bright * 1.8);
                let shape = |oo: [f32; 2], ah: [f32; 2]| {
                    mix(mix(oo[0], oo[1], high), mix(ah[0], ah[1], high), open)
                };
                // 唱到比第一共振峰还高时，歌手会把它抬到基音上。
                let first = shape([320.0, 380.0], [640.0, 820.0]).max(pitch * 1.02);
                let second = shape([680.0, 760.0], [1060.0, 1230.0]).max(first * 1.25);
                let hz = [first, second, shape([2300.0, 2700.0], [2500.0, 2900.0]), shape([2900.0, 3500.0], [3000.0, 3750.0])];
                let mut wide = twice([110.0 + first * 0.06, 130.0 + second * 0.05, 210.0, 260.0]);
                let mut both = twice(hz);
                for i in 4..8 {
                    both[i] *= 1.035;
                    wide[i] *= 1.08;
                }
                let gains = twice([1.0, shape([0.18, 0.15], [0.62, 0.55]), shape([0.05, 0.04], [0.30, 0.22]), shape([0.03, 0.02], [0.24, 0.17])]);
                out = b.bands.run(&out, &both, &wide, &gains, rate);
                // 基音越靠近第一共振峰就越响，离得远时相应抬高，让各音区一样响。
                let even = mix(1.0, 1.9, smooth((first / pitch).log2() * 1.5));
                for side in 0..2 {
                    for s in 0..BLOCK {
                        out[side][s] = even * (1.25 * out[side][s] + 0.38 * chest[side][s]);
                    }
                }
            }
            Body::Wind(b) => {
                let g = b.gusts.each_mut().map(|d| d.next(rand));
                let gust = smooth(0.5 + 0.5 * g[0]);
                let swell = 0.45 + 0.75 * gust + 0.10 * g[5];
                // 浪头：阵风大到一定程度才有高处的碎沫声。
                let foam = gust * gust * gust;
                let mut noise = noise(rand);
                for side in 0..2 {
                    let [slow, mid] = &mut b.pink[side];
                    for x in &mut noise[side] {
                        // 两级搁架近似粉红噪声，比白噪声柔和。
                        *slow += 0.02 * (*x - *slow);
                        *mid += 0.2 * (*x - *mid);
                        *x = 0.35 * *x + 0.9 * *mid + 3.2 * *slow;
                    }
                }
                let at = |lift: f32| pitch * (0.42 * lift).exp2();
                let hz = [
                    at(g[1]),
                    at(1.3 * g[2] + 0.4 * g[0]) * 1.5,
                    pitch * 0.33,
                    (pitch * 5.0).clamp(1800.0, 9000.0),
                    at(0.7 * g[1] + 0.6 * g[4]),
                    at(1.3 * g[3] + 0.4 * g[0]) * 1.44,
                    pitch * 0.31,
                    (pitch * 5.6).clamp(1900.0, 9500.0),
                ];
                let mut width = [0.0; 8];
                for i in 0..8 {
                    width[i] = hz[i] * [0.85, 0.10, 1.2, 1.1][i % 4];
                }
                let side = 0.18 * g[4];
                let whistle = 0.45 * (0.4 + 0.6 * gust);
                let hiss = (0.05 + 0.55 * foam) * (0.15 + 0.9 * bright);
                let l = 1.0 + side;
                let r = 1.0 - side;
                let gains = [
                    swell * l, whistle * l, 0.5 * swell, hiss * l,
                    swell * r, whistle * r, 0.5 * swell, hiss * r,
                ];
                out = b.bands.run(&noise, &hz, &width, &gains, rate);
                scale(&mut out, 1.9);
            }
        }

        let traits = &TRAITS[self.voice];
        // 同样的幅度，低音听着轻、高音听着刺，略作倾斜。
        let even = (440.0 / pitch).powf(0.22).clamp(0.6, 1.5);
        let done = done
            || self.life != Life::Held && self.fall < 5e-4
            || !drone && self.age > 64 && self.peak < 2e-6;
        // 最后一块落到零，结尾不留台阶。
        let live = if done { 0.0 } else { self.loud[0] };
        let target = live * smooth(self.rise) * self.fall * traits.trim * even;
        let slope = (target - self.gain) / BLOCK as f32;
        let [gl, gr] = pan_gains(self.pan).map(|g| g * std::f32::consts::SQRT_2);
        // 声像越偏，音色自身的左右宽度收得越窄。
        let narrow = 0.5 * self.pan.abs();
        let mut level = [0.0; BLOCK];
        for (s, level) in level.iter_mut().enumerate() {
            *level = self.gain + slope * (s + 1) as f32;
        }
        let mut peak = 0.0f32;
        for (side, pan) in [gl, gr].into_iter().enumerate() {
            let (own, other) = (&out[side], &out[1 - side]);
            let mut block = [0.0; BLOCK];
            for s in 0..BLOCK {
                block[s] = (own[s] + (other[s] - own[s]) * narrow) * level[s] * pan;
            }
            for s in 0..BLOCK {
                bus.dry[side][s] += block[s];
                bus.wet[side][s] += block[s] * traits.wet;
            }
            let mut most = [0.0f32; 4];
            for four in block.chunks_exact(4) {
                for (most, x) in most.iter_mut().zip(four) {
                    *most = if x.abs() > *most { x.abs() } else { *most };
                }
            }
            peak = most.into_iter().fold(peak, f32::max);
        }
        self.gain = target;
        self.peak = peak.max(self.peak * 0.98);
        self.age += 1;
        if done {
            self.life = Life::Free;
        }
    }
}

/// 弦的一圈里低通占的那一点延迟，也决定高次谐波消失得多快。
fn string_loss(bright: f32) -> f32 {
    (0.42 - 0.30 * bright).clamp(0.08, 0.45)
}

/// 第 `n` 根弦的延迟线长度，分成整数和小数。两根弦差一音分半，先一起落下，再慢慢散开。
fn string_delay(rate: f32, pitch: f32, n: usize, bright: f32, drone: bool) -> (usize, f32) {
    let period = rate / (pitch * cents([-0.7, 0.8][n]));
    // 固定音高的小数部分由全通滤波器承担，留 0.4 个样本的余量让它稳定。
    let reach = period - string_loss(bright) - if drone { 0.0 } else { 0.4 };
    (reach as usize, reach.fract())
}

fn noise(rand: &mut Rand) -> [Block; 2] {
    let mut out = [[0.0; BLOCK]; 2];
    for side in &mut out {
        for x in side {
            *x = rand.next();
        }
    }
    out
}

fn add(out: &mut [Block; 2], more: &[Block; 2]) {
    for (out, more) in out.iter_mut().zip(more) {
        for (x, y) in out.iter_mut().zip(more) {
            *x += y;
        }
    }
}

fn scale(out: &mut [Block; 2], k: f32) {
    for side in out {
        for x in side {
            *x *= k;
        }
    }
}
