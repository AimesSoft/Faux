// 自定义画风示例：平滑曲面、镜面、成片的草、带骨骼的触手，以及只在倒影里出现的塔。
module look.view : view
use std.game.*
use std.math.*
use std.text.*
use look.world.*
use look.shapes.*
use wgpu.gfx.*

const ISLAND: i32 = 1
const WATER: i32 = 2
const STONE: i32 = 3
const TOWER: i32 = 4
const BLADE: i32 = 5
const GRASS: i32 = 6
const ARM: i32 = 7
const BONES: i32 = 6

/// 材质编号由画风自己约定：1 沙地、2 水、3 草、4 塔、5 触手。
fn meshes() {
    if not mesh_cached(ISLAND, 1) {
        // 画风设一次就一直有效，和网格一起在开局时交付。
        set_look("twilight", style())
        upload_lathe(ISLAND, [
            ring(9.0, -1.5, rgb(106, 90, 128)), ring(7.4, -0.2, rgb(180, 154, 144)), ring(6.0, 0.45, rgb(224, 200, 168)),
            ring(4.4, 0.95, rgb(216, 204, 156)), ring(2.6, 1.5, rgb(168, 188, 136)), ring(1.0, 1.8, rgb(156, 184, 132)), ring(0.0, 1.85, rgb(156, 184, 132)),
        ], 48, 1)
        upload_lathe(STONE, [
            ring(0.0, -1.0, rgb(128, 120, 160)), ring(0.7, -0.7, rgb(128, 120, 160)), ring(1.0, 0.0, rgb(152, 144, 184)),
            ring(0.72, 0.68, rgb(184, 176, 208)), ring(0.0, 0.95, rgb(200, 192, 220)),
        ], 24, 1)
        upload_lathe(TOWER, [
            ring(1.3, 0.0, rgb(255, 176, 96)), ring(0.9, 1.0, rgb(255, 144, 80)), ring(0.75, 4.6, rgb(255, 112, 96)),
            ring(1.25, 5.2, rgb(255, 160, 112)), ring(0.0, 7.4, rgb(255, 224, 160)),
        ], 24, 4)
        let water: [i32] = [
            0, 0 + 65536 * 2, 128 + 256 * 255 + 65536 * 128, rgb(64, 96, 128),
            65535, 0 + 65536 * 2, 128 + 256 * 255 + 65536 * 128, rgb(64, 96, 128),
            0, 65535 + 65536 * 2, 128 + 256 * 255 + 65536 * 128, rgb(64, 96, 128),
            65535, 65535 + 65536 * 2, 128 + 256 * 255 + 65536 * 128, rgb(64, 96, 128),
        ]
        upload_surface(WATER, 1, -128.0, 0.0, -128.0, 1.0, water, [0, 2, 1, 1, 2, 3])
        grass()
        let arm = lathe([
            ring(0.5, 0.0, rgb(80, 88, 192)), ring(0.46, 0.5, rgb(88, 104, 208)), ring(0.42, 1.0, rgb(96, 120, 216)), ring(0.37, 1.5, rgb(104, 136, 224)),
            ring(0.31, 2.0, rgb(112, 152, 232)), ring(0.25, 2.5, rgb(128, 168, 240)), ring(0.18, 3.0, rgb(152, 192, 248)), ring(0.1, 3.4, rgb(192, 224, 255)), ring(0.0, 3.6, rgb(255, 255, 255)),
        ], 20, 5, BONES)
        upload_skinned(ARM, 1, -32.0, -32.0, -32.0, 1.0, arm.vertices, arm.indices)
    }
}

/// 一片草叶，和岛上几百份常驻摆放。
fn grass() {
    var blade: [i32] = []
    push_vertex(&blade, -0.05, 0.0, 0.0, 0.0, 1.0, 0.2, rgb(76, 128, 96), 3, 0)
    push_vertex(&blade, 0.05, 0.0, 0.0, 0.0, 1.0, 0.2, rgb(76, 128, 96), 3, 0)
    push_vertex(&blade, 0.03, 0.45, 0.04, 0.0, 1.0, 0.2, rgb(140, 200, 128), 3, 60)
    push_vertex(&blade, 0.0, 0.8, 0.14, 0.0, 1.0, 0.2, rgb(224, 240, 160), 3, 127)
    upload_surface(BLADE, 1, -32.0, -32.0, -32.0, 1.0, blade, [0, 1, 2, 0, 2, 3])
    var places: [i32] = []
    for i in 0..700 {
        // 向日葵排列，半径 1.2 到 4.2。
        let turn = fract(fix(i) * 0.6180339)
        let radius = 1.2 + 3.0 * sqrt(fix(i) / 700.0)
        let height = 1.72 - (radius - 1.0) * 0.23
        places.push(i32(radius * cos_turns(turn) * 256.0))
        places.push(i32(height * 256.0))
        places.push(i32(radius * sin_turns(turn) * 256.0))
        places.push(i * 37 % 256 + 256 * (40 + i * 13 % 48))
    }
    upload_scatter(GRASS, 1, BLADE, places)
}

/// 触手的姿势：每块骨头都接着上一块再弯一点。
fn arm_pose(seconds: fix, phase: fix) -> [f32] {
    var pose: [f32] = []
    let step: fix = 0.72
    var x: fix = 0.0
    var y: fix = 0.0
    var bend: fix = 0.0
    for i in 0..BONES {
        let c = cos_turns(bend)
        let s = sin_turns(bend)
        let base = fix(i) * step
        // 绕关节 (0, base) 转，再搬到这一节现在的位置。
        for v in [c, s, 0.0, x - s * base, -s, c, 0.0, y - c * base, 0.0, 0.0, 1.0, 0.0] { pose.push(f32(v)) }
        x += s * step
        y += c * step
        bend += 0.05 * sin_turns(seconds * 0.35 + phase + fix(i) * 0.13)
    }
    move pose
}

/// 画风着色器，逐行写成文本再接起来。
fn style() -> Text {
    let lines = [
        "fn look_sky(ray: vec3<f32>) -> vec3<f32> {",
        "    let up = clamp(ray.y, 0., 1.);",
        "    var c = mix(vec3(0.62, 0.30, 0.42), vec3(0.03, 0.05, 0.20), pow(up, 0.45));",
        "    let cell = floor(ray * 90.);",
        "    c += step(0.9965, hash31(cell)) * smoothstep(0.1, 0.5, up) * 1.6;",
        "    let moon = max(dot(ray, normalize(vec3(-0.35, 0.33, -1.))), 0.);",
        "    return c + vec3(1., 0.86, 0.66) * (smoothstep(0.9965, 0.997, moon) * 1.8 + 0.35 * pow(moon, 60.));",
        "}",
        "",
        "fn look_move(p: vec3<f32>, material: f32, extra: f32) -> vec3<f32> {",
        "    if material == 3. {",
        "        let gust = sin(time() * 1.7 + p.x * 0.9 + p.z * 0.6) * 0.16 * extra * extra;",
        "        return p + vec3(gust, 0., gust * 0.6);",
        "    }",
        "    return p;",
        "}",
        "",
        "fn look_surface(s: Surface) -> vec4<f32> {",
        "    if s.material == 127. {",
        "        let glow = pow(max(0., 1. - length(s.uv)), 2.);",
        "        return vec4(s.color * glow * s.alpha, 0.);",
        "    }",
        "    if s.material == 64. {",
        "        let edge = s.uv.x * smoothstep(0., 0.25, s.uv.y) * smoothstep(1., 0.6, s.uv.y);",
        "        return vec4(s.color * edge * s.alpha * 2., edge * s.alpha * 0.4);",
        "    }",
        "    let base = s.color * s.color;",
        "    if s.material == 2. {",
        "        let q = s.world.xz * vec2(0.7, 1.3) + vec2(0., time() * 0.35);",
        "        let ripple = vec2(noise2(q), noise2(q + 17.3)) - 0.5;",
        "        let near = 1. / (1. + s.distance * 0.06);",
        "        let mirror = reflection(s.screen + ripple * vec2(0.03, 0.07) * near);",
        "        let facing = pow(1. - max(-s.view.y, 0.), 3.);",
        "        return vec4(mix(vec3(0.03, 0.05, 0.14), mirror.rgb, 0.45 + 0.5 * facing), 1.);",
        "    }",
        "    let sun = max(dot(s.normal, light_dir()), 0.) * s.shadow * light_power();",
        "    let rim = pow(1. - abs(dot(s.normal, s.view)), 3.);",
        "    var light = vec3(1.25, 0.86, 0.7) * sun + vec3(0.32, 0.30, 0.62) * (0.6 + 0.4 * s.normal.y);",
        "    if s.material == 4. { light = vec3(1.5); }",
        "    light += lamp_light(s.world, s.normal);",
        "    let c = base * light + rim * vec3(0.30, 0.22, 0.5) * param(0).x;",
        "    return vec4(mix(c, vec3(0.42, 0.2, 0.34), 1. - exp(-pow(s.distance / fog_distance(), 2.))), 1.);",
        "}",
        "",
        "fn look_grade(color: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {",
        "    let c = color / (1. + color * 0.35);",
        "    let edge = length(uv - 0.5);",
        "    return sqrt(max(c, vec3(0.))) * (1. - 0.35 * edge * edge);",
        "}",
    ]
    lines.join("\n")
}

system scene in render {
    let seconds = clock.seconds
    look_param(0, 1.0, 0.0)
    clear(Color.rgb(0.1, 0.1, 0.2))
    camera(1.5, 3.4, 14.5, 0.08, -0.16, fov: 52.0)
    camera_roll(0.0)
    light(-0.5, 0.62, 0.45, intensity: 1.0, ambient: 0.4)
    atmosphere(f32(seconds), 90.0, 2, 1.0, 0.45)
    point_light(4.6, 2.0, 3.4, 5.0, Color.rgb(2.6, 1.5, 0.6))
    mirror(0.0)
    meshes()

    // 水面本身不进倒影，塔只进倒影。
    layer(1)
    draw_mesh(WATER)
    layer(2)
    draw_surface(TOWER, 0.0, 1.7, 0.0, 0.0, 0.0, 0.0, 1.0, Color.rgb(1.0, 1.0, 1.0))
    layer(3)
    draw_mesh(ISLAND)
    draw_mesh(GRASS)
    draw_box(-4.6, 1.3, 2.6, 0.7, 0.7, 0.7, Color.rgb(0.75, 0.62, 0.9))

    outline(1.6, Color.rgb(0.03, 0.02, 0.09))
    for i in 0..5 {
        let turn = fix(i) * 0.17 + 0.05
        let size = 0.35 + 0.13 * fix(i % 3)
        draw_surface(STONE, f32(6.3 * cos_turns(turn)), 0.35, f32(6.3 * sin_turns(turn)), f32(i), 0.2, 0.0, f32(size), Color.rgb(1.0, 1.0, 1.0))
    }
    for i in 0..3 {
        let place = fix(i)
        draw_skinned(ARM, f32(-3.0 + place * 2.9), 0.9, f32(3.6 - place * 0.4), f32(place), 0.8, arm_pose(seconds, place * 0.3), Color.rgb(1.0, 1.0, 1.0))
    }
    outline(0.0, Color.rgb(0.0, 0.0, 0.0))

    // 一道弧形的光带和一群光点。
    var arc: [f32] = []
    for i in 0..25 {
        let along = fix(i) / 24.0
        let turn = 0.05 + along * 0.4
        for side in 0..2 {
            let radius = 1.6 + 0.6 * fix(side)
            for v in [4.0 + radius * cos_turns(turn), 2.2 + radius * sin_turns(turn), 3.5, 0.5, 0.9, 1.6, 0.9, along, fix(side)] { arc.push(f32(v)) }
        }
    }
    draw_strip(arc, 64)
    var sparks: [f32] = []
    for i in 0..60 {
        let turn = fract(fix(i) * 0.6180339 + seconds * 0.02)
        let radius = 2.0 + 4.0 * fract(fix(i) * 0.37)
        for v in [radius * cos_turns(turn), 1.6 + 3.0 * fract(fix(i) * 0.713), radius * sin_turns(turn), 0.22, 2.2, 1.5, 0.7, 0.9] { sparks.push(f32(v)) }
    }
    draw_sparks(sparks)
    draw_label_3d(4.0, 4.9, 3.5, "光", 20.0, Color.rgb(1.0, 0.95, 0.85))
}

system caption in hud {
    draw_round_2d(24.0, 24.0, 250.0, 58.0, 18.0, Color.rgba(0.05, 0.04, 0.12, 0.55))
    draw_round_2d(38.0, 41.0, 24.0, 24.0, 12.0, Color.rgba(1.0, 0.8, 0.5, 0.8), soft: 16.0)
    draw_label_2d(76.0, 38.0, "水中之塔 Tower", 22.0, Color.rgb(1.0, 0.95, 0.88), font: 1)
}
