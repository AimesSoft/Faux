// 一只在沙丘上散步的长脚兽。没有一帧动画是画好的：脚踩在哪、膝盖怎么弯、身子怎么歪，
// 都由 `std.rig` 算出来；尾巴上的飘带归 `std.cloth` 管。
module strider.world : sim
use std.cloth.*
use std.game.*
use std.math.*
use std.rig.*
use std.vec.*
use wgpu.input.*

// ---- 绑定姿势：原点在两胁之间的地面上，面朝 -z，单位米 ----

/// 骨头的编号：身子、头，然后每条腿两节。
const BODY: i32 = 0
const HEAD: i32 = 1
const LEGS: i32 = 2

fn heart() -> Vec3 { vec3(0.0, 1.5, 0.0) }
fn neck() -> Vec3 { vec3(0.0, 1.62, -0.52) }

/// 一条腿的三个关节。
struct Leg { hip: Vec3, knee: Vec3, foot: Vec3 }

/// 左前、右前、左后、右后。
fn legs() -> [Leg] {
    var out: [Leg] = []
    for (side, end) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let side = fix(side)
        let end = fix(end)
        out.push(Leg { hip: vec3(0.24 * side, 1.5, 0.34 * end), knee: vec3(0.66 * side, 2.02, 0.62 * end), foot: vec3(0.86 * side, 0.0, 0.86 * end) })
    }
    move out
}

/// 尾巴上三条飘带，头上两根触须。
fn strands() -> [Strand] {
    var out: [Strand] = []
    for i in -1..2 {
        var points: [Vec3] = []
        for k in 0..7 { points.push(vec3(fix(i) * (0.10 + 0.03 * fix(k)), 1.62 - 0.05 * fix(k * k) * 0.3, 0.52 + 0.26 * fix(k))) }
        out.push(Strand { bone: BODY, points: move points, stiff: 0.05, drag: 2.6 })
    }
    for side in [-1, 1] {
        var points: [Vec3] = []
        for k in 0..5 { points.push(vec3(fix(side) * (0.08 + 0.07 * fix(k)), 1.82 + 0.15 * fix(k), -0.78 - 0.03 * fix(k))) }
        out.push(Strand { bone: HEAD, points: move points, stiff: 0.35, drag: 5.0, collides: false })
    }
    move out
}

// ---- 走路 ----

/// 沙丘的高度。画面层也用它来铺地。
fn ground(x: fix, z: fix) -> fix {
    0.55 * sin_turns(x * 0.045 + 0.1) + 0.45 * sin_turns(z * 0.052 - x * 0.02) + 0.13 * sin_turns(x * 0.13 + z * 0.09)
}
fn on_ground(p: Vec3) -> Vec3 { vec3(p.x, ground(p.x, p.z), p.z) }

/// 一只脚。`stride` 从 0 走到 1 是在迈步，等于 1 是踩着。
struct Foot { at: Vec3, from: Vec3, to: Vec3, stride: fix = 1.0 }

struct Strider {
    /// 身子下方的地面上那一点，和朝向。
    at: Vec3 = Vec3 { x: 6.0, y: 0.0, z: 0.0 }
    yaw: fix = 0.0
    seconds: fix = 0.0
    feet: [Foot] = []
    cloth: Cloth = Cloth {}
}
var strider: Strider = default

phase input

system stroll in input {
    for event in inputs::<InputEvent>() {
        if let InputEvent.Tick(dt) = event { walk(min(dt, 0.05)) }
    }
}

fn walk(dt: fix) {
    strider.seconds += dt
    let speed = 1.15 + 0.35 * sin_turns(strider.seconds * 0.07)
    strider.yaw = fract(strider.yaw + dt * (0.028 + 0.02 * sin_turns(strider.seconds * 0.05)))
    let ahead = turned(strider.yaw).turn(vec3(0.0, 0.0, -1.0))
    strider.at = on_ground(strider.at.plus(ahead.times(speed * dt)))
    let stand = turned(strider.yaw).pinned(vec3(0.0, 0.0, 0.0), strider.at)
    let rest = legs()
    if strider.feet.len() == 0 {
        for leg in rest {
            let at = on_ground(stand.put(leg.foot))
            strider.feet.push(Foot { at: at, from: at, to: at })
        }
        strider.cloth = cloth([Capsule { bone: BODY, a: vec3(0.0, 1.55, -0.3), b: vec3(0.0, 1.55, 0.3), ra: 0.3, rb: 0.28 }])
        for strand in strands() { strider.cloth.hang(strand) }
    }
    for i in 0..4 {
        var foot = strider.feet[i]
        // 离该在的地方太远就迈一步，落点往前多探一点。对角的两只脚一起动，另外两只得踩着。
        let home = on_ground(stand.put(rest[i].foot).plus(ahead.times(speed * 0.22)))
        let steady = strider.feet[(i + 1) % 2 + i / 2 * 2].stride >= 1.0 and strider.feet[(i + 2) % 4].stride >= 1.0
        if foot.stride >= 1.0 and steady and foot.at.distance(home) > 0.34 {
            foot.from = foot.at
            foot.stride = 0.0
        }
        if foot.stride < 1.0 {
            foot.to = home
            foot.stride = min(foot.stride + dt / 0.30, 1.0)
            foot.at = foot.from.lerp(foot.to, smoothstep(0.0, 1.0, foot.stride))
            foot.at.y += 0.34 * sin_turns(foot.stride * 0.5)
        }
        strider.feet[i] = foot
    }
    let seconds = strider.seconds
    let bones = skeleton()
    strider.cloth.floor = strider.at.y + 0.05
    // 风一阵一阵的，各处先后不同。
    strider.cloth.step(&bones, dt, 3.2, fn(at: Vec3) {
        vec3(1.6 + 1.4 * sin_turns(seconds * 0.23 + at.z * 0.1), 0.5 * sin_turns(seconds * 0.9 + at.x * 0.4), 0.8 * sin_turns(seconds * 0.31))
    })
}

/// 身子、头和腿，世界坐标。
fn skeleton() -> [Place] {
    let feet = strider.feet
    let low = feet[0].at.plus(feet[1].at).plus(feet[2].at).plus(feet[3].at).times(0.25)
    // 身子跟着四只脚的高低歪一点。
    let front = feet[0].at.plus(feet[1].at).minus(feet[2].at).minus(feet[3].at)
    let right = feet[1].at.plus(feet[3].at).minus(feet[0].at).minus(feet[2].at)
    let up = right.cross(front).normalized().lerp(vec3(0.0, 1.0, 0.0), 0.35)
    let bob = 0.03 * sin_turns(strider.seconds * 1.4)
    let level = turned(strider.yaw)
    let center = vec3(strider.at.x, strider.at.y * 0.4 + low.y * 0.6 + heart().y + bob, strider.at.z)
    let body = facing_along(up, level.x).pinned(heart(), center)
    var bones = [body]
    // 头大致保持水平，东张西望。
    let look = turned(strider.yaw + 0.06 * sin_turns(strider.seconds * 0.17), 0.02 * sin_turns(strider.seconds * 0.4))
    bones.push(body.blend(look, 0.75).pinned(neck(), body.put(neck())))
    let rest = legs()
    for i in 0..4 {
        let leg = rest[i]
        let hip = body.put(leg.hip)
        let out = body.turn(vec3(leg.knee.x, 1.0, leg.knee.z * 0.6))
        let bent = reach(hip, feet[i].at, leg.knee.distance(leg.hip), leg.foot.distance(leg.knee), out)
        let rest_out = vec3(leg.knee.x, 1.0, leg.knee.z * 0.6)
        bones.push(limb(leg.hip, leg.knee, rest_out, hip, bent.middle, out))
        bones.push(limb(leg.knee, leg.foot, rest_out, bent.middle, bent.tip, out))
    }
    move bones
}

/// 全部骨头：上面那些，再加飘带和触须每节一块。
fn all_bones() -> [Place] {
    var bones = skeleton()
    for place in strider.cloth.places(&bones) { bones.push(place) }
    move bones
}
