//! 把每帧的声音命令交给合成器，并向 Swift 导出取样本的 C 函数。
use faux_wgpu::sound::{Command, Player, Speaker};
use std::{
    cell::RefCell,
    slice,
    sync::{Arc, OnceLock},
};

static PLAYER: OnceLock<Arc<Player>> = OnceLock::new();

thread_local! {
    static SPEAKER: RefCell<Speaker> = RefCell::default();
}

/// 仅从主线程调用。返回程序是否用过声音，宿主据此决定要不要启动音频。
pub fn frame(commands: &[Command]) -> bool {
    if let Some(player) = SPEAKER.with_borrow_mut(|speaker| speaker.frame(commands)) {
        let _ = PLAYER.set(player);
    }
    PLAYER.get().is_some()
}

/// 在音频线程上调用，填满左右两段 48 kHz 样本；不分配，不等待。
///
/// # Safety
/// 两个指针须各指向 `frames` 个可写的 `f32`，且互不重叠。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn faux_sound_render(left: *mut f32, right: *mut f32, frames: u32) {
    let [left, right] = [left, right].map(|p| unsafe { slice::from_raw_parts_mut(p, frames as usize) });
    match PLAYER.get() {
        Some(player) => player.render_planar(left, right),
        None => {
            left.fill(0.0);
            right.fill(0.0);
        }
    }
}

/// 关上时在几十毫秒内淡到静音，打开时淡入。
#[unsafe(no_mangle)]
pub extern "C" fn faux_sound_open(open: bool) {
    if let Some(player) = PLAYER.get() {
        player.set_open(open);
    }
}
