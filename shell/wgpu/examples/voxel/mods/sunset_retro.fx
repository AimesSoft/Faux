// 表现域模组示例：不修改本体源码，将浮空岛变为黄昏暖色调、增加浮空灯标，并挂载原生 WGSL 后处理着色器。
module mod_sunset_retro : view; use std.game.*
use wgpu.gfx.*
use voxel.view.{sky_color, setup_light}
use voxel.world.*

patch sunset_sky on sky_color {
    around() -> Color {
        Color.mix(next(), Color.rgb(0.95, 0.42, 0.22), ratio: 0.78)
    }
}

patch low_sun on setup_light {
    around() {
        light(-0.72, 0.22, -0.58, intensity: 1.6, ambient: 0.48)
        atmosphere(f32(state.elapsed), 128.0, state.quality, 0.84, 0.52)
    }
}

system extra_beacons in render {
    draw_box(0.0, 5.4, -2.5, 0.45, 1.4, 0.45, Color.rgb(1.0, 0.62, 0.18))
    draw_box(3.4, 2.2, 2.2, 0.5, 0.5, 0.5, Color.rgb(1.0, 0.85, 0.35))
}

system sunset_post_fx in hud {
    set_post_shader(
        "sunset_vignette",
        "@group(0) @binding(0) var scene_tex: texture_2d<f32>; @group(0) @binding(1) var scene_sampler: sampler; struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, }; @vertex fn vs_main(@builtin(vertex_index) idx: u32) -> Out { var pos = array<vec2<f32>, 3>(vec2<f32>(-1.0, -3.0), vec2<f32>(3.0, 1.0), vec2<f32>(-1.0, 1.0)); var out: Out; let p = pos[idx]; out.pos = vec4<f32>(p, 0.0, 1.0); out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5); return out; } @fragment fn fs_main(in: Out) -> @location(0) vec4<f32> { let base = textureSample(scene_tex, scene_sampler, in.uv); let c = in.uv - vec2<f32>(0.5, 0.5); let vig = clamp(1.0 - dot(c, c) * 0.78, 0.62, 1.0); let warm = vec3<f32>(base.r * 1.08 + 0.025, base.g * 0.92 + 0.03, base.b * 0.83 + 0.09); let scan = 0.98 + 0.02 * sin(in.uv.y * 540.0); return vec4<f32>(clamp(warm * vig * scan, vec3<f32>(0.0), vec3<f32>(1.0)), base.a); }",
    )
}
