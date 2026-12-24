// 一段由种子写出来的小曲，约一分钟：和声固定，旋律、分解和弦的疏密和力度由随机数决定。
// 模拟域只决定什么时候奏什么音，声音本身在表现域里发出。
module tune.score : sim
use std.game.*
use std.math.*
use std.random.*
use wgpu.input.*

/// 一拍的一半有多长（秒），每小节八个。
const step_seconds: fix = 0.36
const bars: i32 = 22

struct Score {
    rng: Rng
    time: fix
    /// 已经写到第几个半拍。
    step: i32
    /// 旋律在音阶上的位置，以及还要等几个半拍才换音。
    degree: i32
    rest: i32
}
var score: Score = default

/// 这一帧要奏的一个音；note 是半音编号，69 对应 440 Hz。
struct Play { note: i32, loud: fix, seconds: fix, voice: i32, pan: fix, delay: fix }
impl Event for Play {}

/// 画面上的一点光，随音符亮起再熄灭。
struct Spark { note: i32, voice: i32, pan: fix, loud: fix, age: fix }
impl Component for Spark {}

phase write

/// 换一个种子就是另一首。
fn setup() {
    score.rng = rng(20)
    score.degree = 4
}

fn hertz(note: fix) -> fix { 440.0 * exp2((note - 69.0) / 12.0) }

/// 每小节的低音和四个和弦音。中段从 D 大调转到 F 大调，再转回来。
fn harmony(bar: i32) -> [i32] {
    let all = [
        [38, 57, 62, 64, 66], [38, 57, 62, 64, 66],
        [38, 57, 61, 64, 66], [35, 57, 62, 64, 66], [43, 59, 62, 66, 69], [45, 59, 62, 64, 69],
        [42, 57, 61, 64, 69], [43, 59, 62, 66, 69], [40, 55, 59, 62, 66], [45, 57, 62, 64, 67],
        [46, 57, 62, 65, 69], [48, 57, 62, 64, 67], [41, 57, 60, 64, 67], [45, 55, 60, 64, 67],
        [38, 57, 61, 64, 66], [35, 57, 62, 64, 66], [43, 59, 62, 66, 69], [42, 57, 61, 64, 69],
        [40, 55, 59, 62, 66], [45, 55, 59, 62, 64], [38, 57, 62, 64, 66], [38, 57, 62, 64, 66],
    ]
    all[clamp(bar, 0, bars - 1)].clone()
}

fn in_f(bar: i32) -> bool { bar >= 10 and bar < 14 }

/// 旋律用五声音阶，和哪个和弦放在一起都不打架。
fn melody_note(degree: i32, bar: i32) -> i32 {
    let steps = [0, 2, 4, 7, 9]
    let home = if in_f(bar) { 65 } else { 62 }
    home + 12 * div_floor(degree, 5) + steps[wrap(degree, 5)]
}

fn in_chord(note: i32, chord: ref [i32]) -> bool {
    for i in 1..chord.len() { if wrap(note - chord[i], 12) == 0 { return true } }
    false
}

fn play(note: i32, loud: fix, seconds: fix, voice: i32, pan: fix, delay: fix) {
    emit(Play { note: note, loud: loud, seconds: seconds, voice: voice, pan: pan, delay: delay })
    spawn(Spark { note: note, voice: voice, pan: pan, loud: loud, age: -delay })
}

/// 写出第 `step` 个半拍上的全部音符。
fn write_step(step: i32, delay: fix) {
    alias r = score.rng
    let bar = step / 8
    let beat = step % 8
    let chord = harmony(bar)
    let ending = bar >= bars - 2

    if beat == 0 and bar % 2 == 0 { play(chord[0] + 36, 0.56, 1.0, 0, -0.3, delay) }
    if beat == 4 and bar % 4 == 3 { play(chord[4] + 24, 0.38, 1.0, 0, 0.45, delay) }

    // 拨弦走低音：根音、五度、八度。
    if bar >= 2 and not ending {
        if beat == 0 { play(chord[0] + 12, 0.55, 1.2, 5, -0.1, delay) }
        if beat == 3 { play(chord[0] + 19, 0.36, 0.7, 5, 0.1, delay) }
        if beat == 6 { play(chord[1], 0.34, 0.6, 5, 0.2, delay) }
    }

    // 八音盒的分解和弦，偶尔空一拍，时间上略有先后。
    let order = [1, 3, 2, 4, 3, 2, 4, 3]
    if bar >= 1 and bar < bars - 1 and r.chance(if beat == 0 { 0.95 } else { 0.78 }) {
        let lift = if r.chance(0.25) { 24 } else { 12 }
        let loud = r.within(0.30, 0.46) + (if beat % 4 == 0 { 0.08 } else { 0.0 })
        play(chord[order[beat]] + lift, loud, 0.5, 2, r.within(-0.6, 0.6), delay + r.within(0.0, 0.018))
    }

    // 笛子在音阶上一步两步地走，落在每小节开头时靠向和弦音。
    let singing = (bar >= 4 and bar < 10) or (bar >= 14 and bar < 20)
    if singing {
        score.rest -= 1
        if score.rest <= 0 {
            score.degree = clamp(score.degree + r.between(-2, 2), 2, 10)
            if beat == 0 {
                while not in_chord(melody_note(score.degree, bar), &chord) {
                    score.degree += if score.degree > 6 { -1 } else { 1 }
                }
            }
            score.rest = min([2, 3, 4, 6].pick(&score.rng) ?? 2, 8 - beat)
            if not r.chance(0.14) {
                play(melody_note(score.degree, bar), r.within(0.40, 0.52), fix(score.rest) * step_seconds * 0.92, 3, 0.15, delay)
            }
        }
    }

    // 中段由人声接过旋律，长音为主。
    if in_f(bar) and beat % 4 == 0 {
        play(chord[if beat == 0 { 4 } else { 3 }] + 12, 0.42, step_seconds * 3.6, 6, -0.15, delay)
    }

    // 再现时玻璃在高处应和。
    if bar >= 14 and beat == 2 { play(chord[3] + 24, 0.32, step_seconds * 5.0, 1, 0.5, delay) }
}

system compose in write {
    for event in inputs::<InputEvent>() {
        match event {
            InputEvent.Tick(dt) => {
                // 帧长不必整除节拍：落在这一帧里的音符带着各自的延迟送出去。
                while score.step < bars * 8 and fix(score.step) * step_seconds < score.time + dt {
                    write_step(score.step, max(fix(score.step) * step_seconds - score.time, 0.0))
                    score.step += 1
                }
                score.time += dt
                for (id, spark) in query1::<&Spark>() {
                    spark.age += dt
                    if spark.age > 3.0 { destroy(id) }
                }
            }
            _ => {}
        }
    }
}
