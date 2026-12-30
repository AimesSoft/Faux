// 画风示例的模拟域：只有一只走动的钟。
module look.world : sim
use std.game.*
use wgpu.input.*

struct ClockState { seconds: fix }
var clock: ClockState = default

phase input

system advance in input {
    for event in inputs::<InputEvent>() {
        match event {
            InputEvent.Tick(dt) => { clock.seconds += dt }
            _ => {}
        }
    }
}
