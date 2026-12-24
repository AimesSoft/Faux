//! 音频回调与控制线程共用的把手。

use super::{Command, Control, RATE, Synth, channel};
use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 交给音频回调的一端。回调之间不会并行；万一撞上换设备，抢不到的一方输出静音，不等待。
pub struct Player {
    synth: UnsafeCell<Synth>,
    busy: AtomicBool,
    open: AtomicBool,
}

// 安全性：`synth` 只在成功把 `busy` 从 false 换成 true 之后才访问。
unsafe impl Sync for Player {}
unsafe impl Send for Player {}

impl Player {
    fn with(&self, run: impl FnOnce(&mut Synth)) -> bool {
        if self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return false;
        }
        run(unsafe { &mut *self.synth.get() });
        self.busy.store(false, Ordering::Release);
        true
    }

    /// 填一段交错样本。单声道取两路平均，多于两路时其余声道静音。
    pub fn render(&self, out: &mut [f32], channels: usize) {
        let open = self.open.load(Ordering::Relaxed);
        let done = self.with(|synth| {
            synth.set_open(open);
            for frame in out.chunks_exact_mut(channels.max(1)) {
                let [l, r] = synth.sample();
                match frame {
                    [mono] => *mono = 0.5 * (l + r),
                    [left, right, rest @ ..] => {
                        (*left, *right) = (l, r);
                        rest.fill(0.0);
                    }
                    [] => {}
                }
            }
        });
        if !done {
            out.fill(0.0);
        }
    }

    /// 填一段左右分开的样本。
    pub fn render_planar(&self, left: &mut [f32], right: &mut [f32]) {
        let open = self.open.load(Ordering::Relaxed);
        let done = self.with(|synth| {
            synth.set_open(open);
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                [*l, *r] = synth.sample();
            }
        });
        if !done {
            left.fill(0.0);
            right.fill(0.0);
        }
    }

    /// 关上时几十毫秒内淡到静音，打开时同样淡入。停设备以前先关上，就不会切出咔嗒声。
    pub fn set_open(&self, open: bool) {
        self.open.store(open, Ordering::Relaxed);
    }

    /// 换到另一种采样率。会分配内存，只能在设备停着时从控制线程调用。
    pub fn set_rate(&self, rate: f32) {
        while !self.with(|synth| synth.set_rate(rate)) {
            std::thread::yield_now();
        }
    }
}

/// 控制线程的一端。头一条声音命令到来以前什么都不建立，用不到声音的程序不碰音频设备。
#[derive(Default)]
pub struct Speaker {
    control: Option<Control>,
    player: Option<Arc<Player>>,
}

impl Speaker {
    /// 交出一帧；刚好由此启动时返回要接到设备上的 `Player`。
    pub fn frame(&mut self, commands: &[Command]) -> Option<Arc<Player>> {
        let first = self.control.is_none() && !commands.is_empty();
        if first {
            let (control, synth) = channel(RATE as f32);
            self.control = Some(control);
            self.player = Some(Arc::new(Player {
                synth: UnsafeCell::new(synth),
                busy: AtomicBool::new(false),
                open: AtomicBool::new(true),
            }));
        }
        if let Some(control) = &mut self.control {
            control.frame(commands);
        }
        self.player.clone().filter(|_| first)
    }

    /// 给桌面窗口用：交出一帧，需要时在后台打开默认声卡。
    pub fn play(&mut self, commands: &[Command]) {
        if let Some(player) = self.frame(commands) {
            super::device::start(player);
        }
    }

    /// 退出以前淡出，让最后一段声音不被硬生生切断。
    pub fn close(&self) {
        if let Some(player) = &self.player {
            player.set_open(false);
            std::thread::sleep(std::time::Duration::from_millis(90));
        }
    }
}
