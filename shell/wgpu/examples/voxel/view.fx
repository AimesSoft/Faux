// 3D 体素浮空岛的表现域渲染逻辑：纯 wgpu.gfx 调用，开放给表现域模组打补丁。
module voxel.view : view
use voxel.world.*
use wgpu.gfx.*

/// 天空背景色（可供模组通过 patch 改写）。
fn sky_color() -> Color {
    Color.rgb(0.42, 0.72, 0.98)
}

/// 主方向光配置（可供模组通过 patch 改写）。
fn setup_light() {
    light(0.55, 0.85, 0.45, intensity: 1.05, ambient: 0.45)
}

fn block_color(kind: i32) -> Color {
    if kind == 1 { return Color.rgb(0.36, 0.76, 0.30) }
    if kind == 2 { return Color.rgb(0.56, 0.38, 0.24) }
    if kind == 3 { return Color.rgb(0.58, 0.61, 0.66) }
    if kind == 4 { return Color.rgb(0.48, 0.31, 0.17) }
    if kind == 5 { return Color.rgb(0.20, 0.56, 0.24) }
    if kind == 6 { return Color.rgba(0.18, 0.58, 0.88, 0.88) }
    if kind == 7 { return Color.rgb(1.0, 0.84, 0.32) }
    Color.rgb(0.85, 0.85, 0.85)
}

system render_world in render {
    clear(sky_color())
    camera(
        f32(world.cam.x),
        f32(world.cam.y),
        f32(world.cam.z),
        f32(world.cam.yaw),
        f32(world.cam.pitch),
        fov: 55.0,
    )
    setup_light()

    for (_, blk) in query(Block) {
        let h = if blk.kind == 6 { 0.82 } else { 1.0 }
        let cy = if blk.kind == 6 { f32(blk.y) - 0.09 } else { f32(blk.y) }
        draw_box(
            f32(blk.x),
            cy,
            f32(blk.z),
            0.98,
            h * 0.98,
            0.98,
            block_color(blk.kind),
        )
    }

    // 绕岛旋转的悬浮晶核
    draw_box(
        f32(world.state.crystal_x),
        f32(world.state.crystal_y),
        f32(world.state.crystal_z),
        0.55,
        0.55,
        0.55,
        Color.rgb(0.32, 0.92, 0.96),
    )
}

system render_hud in hud {
    // 中心十字准星（基于 960x600 默认逻辑参考）
    draw_rect_2d(472.0, 299.0, 16.0, 2.0, Color.rgba(1.0, 1.0, 1.0, 0.85))
    draw_rect_2d(479.0, 292.0, 2.0, 16.0, Color.rgba(1.0, 1.0, 1.0, 0.85))

    // 底部 5 格快捷栏
    draw_rect_2d(340.0, 534.0, 280.0, 48.0, Color.rgba(0.08, 0.10, 0.14, 0.72))
    for i in 0..5 {
        let sx = 350.0 + f32(i) * 54.0
        let active = i == world.state.selected_slot
        let border = if active {
            Color.rgba(1.0, 0.92, 0.55, 0.95)
        } else {
            Color.rgba(0.65, 0.70, 0.78, 0.45)
        }
        draw_rect_2d(sx, 540.0, 40.0, 36.0, border)
        draw_rect_2d(sx + 4.0, 544.0, 32.0, 28.0, block_color(i + 1))
    }
}
