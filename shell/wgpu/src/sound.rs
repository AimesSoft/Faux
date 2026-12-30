//! 实时合成的声音。
//!
//! `synth` 及其下的 `tone`、`space` 是纯计算的合成核心，不依赖任何设备；`queue` 把控制线程的命令无锁地送进去；
//! `player` 供音频回调取样本；`device` 是桌面声卡输出；`record` 把同样的声音离线写成 WAV。

mod device;
mod player;
mod queue;
mod record;
mod request;
mod sample;
pub use sample::Sample;
pub(crate) use sample::Bank;
pub(crate) use request::{interp_commands, tier2_commands};
// 逐样本、逐通道的循环按下标写，好让多个等长数组并排向量化。
#[allow(clippy::needless_range_loop)]
mod space;
mod synth;
#[allow(clippy::needless_range_loop)]
mod tone;


pub use player::{Player, Speaker};
pub use queue::Control;
pub use record::Recorder;
pub use request::{from_host_requests, from_requests};
pub use synth::{NOTES, Synth, channel};

/// 每次合成这么多个样本；包络、滤波等参数按块更新，块内线性过渡。
pub const BLOCK: usize = 32;
pub const RATE: u32 = 48_000;
pub const DRONES: usize = 16;

pub(crate) type Block = [f32; BLOCK];

/// `api/sound.fox` 里的一次调用。
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Note { pitch: f32, loud: f32, seconds: f32, voice: i32, pan: f32, delay: f32 },
    Drone { slot: i32, pitch: f32, loud: f32, voice: i32, bright: f32 },
    Room { size: f32, echo: f32, damp: f32 },
    Master(f32),
    Play { sample: std::sync::Arc<Sample>, slot: i32, loud: f32, rate: f32, pan: f32 },
    Stop(i32),
}

impl Command {
    /// 收进合法范围；含非有限数、未知音色或槽位的调用不发声。
    fn checked(self) -> Option<Self> {
        let finite = |xs: &[f32]| xs.iter().all(|x| x.is_finite());
        let known = |voice| (0..tone::VOICES as i32).contains(&voice);
        match self {
            Self::Note { pitch, loud, seconds, voice, pan, delay } => {
                (finite(&[pitch, loud, seconds, pan, delay]) && known(voice) && pitch > 0.0 && loud > 0.0).then(|| {
                    Self::Note {
                        pitch: pitch.clamp(20.0, 16_000.0),
                        loud: loud.min(1.0),
                        seconds: seconds.clamp(0.0, 600.0),
                        voice,
                        pan: pan.clamp(-1.0, 1.0),
                        delay: delay.clamp(0.0, 600.0),
                    }
                })
            }
            Self::Drone { slot, pitch, loud, voice, bright } => (finite(&[pitch, loud, bright])
                && known(voice)
                && pitch > 0.0
                && (0..DRONES as i32).contains(&slot))
            .then(|| Self::Drone {
                slot,
                pitch: pitch.clamp(20.0, 16_000.0),
                loud: loud.clamp(0.0, 1.0),
                voice,
                bright: bright.clamp(0.0, 1.0),
            }),
            Self::Room { size, echo, damp } => finite(&[size, echo, damp]).then(|| Self::Room {
                size: size.clamp(0.0, 1.0),
                echo: echo.clamp(0.0, 1.0),
                damp: damp.clamp(0.0, 1.0),
            }),
            Self::Play { sample, slot, loud, rate, pan } =>
                (finite(&[loud, rate, pan]) && loud > 0.0 && rate > 0.0 && (0..sample::VOICES as i32).contains(&slot))
                    .then(|| Self::Play { sample, slot, loud: loud.min(1.0), rate: rate.clamp(0.125, 8.0), pan: pan.clamp(-1.0, 1.0) }),
            Self::Stop(slot) => (0..sample::VOICES as i32).contains(&slot).then_some(Self::Stop(slot)),
            Self::Master(loud) => loud.is_finite().then(|| Self::Master(loud.clamp(0.0, 1.0))),
        }
    }
}

/// 0..1 的响度换成幅度：0.5 约 -9 dB，比直接当幅度更接近听感。
pub(crate) fn amplitude(loud: f32) -> f32 {
    loud * loud.sqrt()
}

#[cfg(test)]
mod tests;
