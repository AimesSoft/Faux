// 把乐谱变成声音，并画出每个音亮起又熄灭的光点。
module tune.view : view
use std.game.*
use std.math.*
use tune.score.*
use wgpu.gfx.*
use wgpu.sound.*

system perform in render {
    let now = score.time
    let bar = clamp(score.step - 1, 0, bars * 8 - 1) / 8
    let chord = harmony(bar)
    let end = fix(bars * 8) * step_seconds

    for p in events::<Play>() {
        note(f32(hertz(fix(p.note))), f32(p.loud), f32(p.seconds), p.voice, pan: f32(p.pan), delay: f32(p.delay))
    }

    // 环境声：低处的海浪和高处的风，各自慢慢涨落。
    let tide = 0.5 - 0.5 * cos_turns(now * 0.071)
    drone(0, 320.0, f32(0.26 + 0.16 * tide), 7, bright: f32(0.25 + 0.4 * tide))
    drone(1, f32(900.0 + 260.0 * sin_turns(now * 0.043)), 0.12, 7, bright: 0.2)

    // 和声：弦垫铺满，换和弦时每个声部滑到最近的音上；中段加入人声。
    let swell = smoothstep(1.0, 9.0, now) * (1.0 - smoothstep(end - 5.0, end, now))
    let sunk = smoothstep(27.5, 29.5, now) * (1.0 - smoothstep(38.5, 41.0, now))
    drone(2, f32(hertz(fix(chord[0]))), f32(0.30 * swell), 4, bright: 0.22)
    for i in 1..5 {
        drone(2 + i, f32(hertz(fix(chord[i]))), f32(0.175 * swell), 4, bright: f32(0.34 + 0.2 * tide))
    }
    if in_f(bar) {
        for i in 1..4 { drone(6 + i, f32(hertz(fix(chord[i]))), 0.25, 6, bright: 0.45) }
    }
    drone(10, f32(hertz(74.0)), f32(0.13 * swell), 1, bright: 0.5)

    // 中段沉到水下，声音发闷、混响变大；回到水面时一起放开。
    room(f32(0.66 + 0.2 * sunk), echo: 0.35, damp: f32(0.5 * sunk))
    master(f32(0.9 * smoothstep(0.0, 1.5, now) * (1.0 - smoothstep(end + 0.5, end + 4.0, now))))

    clear(Color.mix(Color.rgb(0.035, 0.045, 0.11), Color.rgb(0.02, 0.09, 0.14), f32(sunk)))
    for (_, spark) in query1::<Spark>() {
        if spark.age >= 0.0 {
            let glow = unit(1.0 - spark.age / 3.0) * (0.4 + spark.loud)
            let size = 10.0 + 34.0 * spark.loud + 8.0 * spark.age
            let x = 480.0 + 380.0 * spark.pan - size / 2.0
            let y = 640.0 - 6.4 * fix(spark.note - 30) - size / 2.0
            draw_rect_2d(f32(x), f32(y), f32(size), f32(size), tint(spark.voice, f32(glow * glow)))
        }
    }
}

fn tint(voice: i32, alpha: f32) -> Color {
    match voice {
        0 => Color.rgba(1.0, 0.82, 0.55, alpha)
        1 => Color.rgba(0.75, 0.95, 1.0, alpha)
        2 => Color.rgba(0.95, 0.75, 0.85, alpha)
        3 => Color.rgba(0.70, 1.0, 0.80, alpha)
        5 => Color.rgba(0.80, 0.65, 0.45, alpha)
        _ => Color.rgba(0.80, 0.78, 1.0, alpha)
    }
}
