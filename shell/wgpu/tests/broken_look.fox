// 写错的画风：外壳应报错并退回内置画风。
module broken_look : view
use std.game.*
use wgpu.gfx.*

system replace_look in hud {
    set_look("broken", "fn look_sky(ray: vec3<f32>) -> vec3<f32> { return 1; }")
}
