//! 音频线程上的合成不分配内存：分配可能等锁，会让声音断掉。

use faux_wgpu::sound::{Command, channel};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    let _ = COUNT.try_with(|n| n.set(n.get() + 1));
}

// 安全性：全部转交系统分配器，只多记一次数。
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn rendering_never_allocates() {
    let (mut control, mut synth) = channel(48_000.0);
    let mut out = vec![0.0; 1600];
    let mut used = 0;
    for frame in 0..240 {
        let mut commands = vec![Command::Room { size: 0.8, echo: 0.6, damp: 0.3 }];
        for i in 0..6 {
            let pitch = 80.0 * (1 + (frame + i) % 13) as f32;
            commands.push(Command::Note { pitch, loud: 0.6, seconds: 2.0, voice: (frame + i) % 8, pan: 0.0, delay: 0.01 });
            commands.push(Command::Drone { slot: i, pitch, loud: 0.3, voice: (frame / 40 + i) % 8, bright: 0.5 });
        }
        control.frame(&commands);
        let before = COUNT.get();
        synth.render(&mut out);
        used += COUNT.get() - before;
    }
    assert_eq!(used, 0);
    assert!(out.iter().any(|x| x.abs() > 0.01));
}
