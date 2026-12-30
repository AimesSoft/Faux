// 噪声：处处连续、看不出重复的起伏，造地形、云、木纹都从它开始。
//
// 每个函数都直接由种子和坐标算出结果，先问哪里、问几次都不影响答案。坐标每走 1 大约起伏一次，
// 所以要先把世界坐标乘上一个小数：`gradient2(seed, x * 0.02, z * 0.02)` 约五十格一座山。
module std.noise : any
use std.hash.*
use std.math.*
use std.bits.*

/// 0 到 1 的过渡，两端的斜率和弯曲都是 0，所以格子的接缝看不出来。
fn fade(t: fix) -> fix { t * t * t * (t * (t * 6.0 - 15.0) + 10.0) }

/// 散列换成 `[-1, 1)` 里的小数。
fn signed(hashed: i64) -> fix { fix_from_bits(hashed * 2 - 4294967296) }

// ---- 值噪声：每个格点一个随机的高度，中间平滑过渡。看起来一团一团的，便宜。 ----

/// 在 `[-1, 1)` 里。
fn value2(seed: i32, x: fix, y: fix) -> fix {
    let column = i64(cell_of(x))
    let row = i64(cell_of(y))
    let across = fade(fract(x))
    let origin = seeded(seed)
    let near = mix(origin, column)
    let far = mix(origin, column + 1)
    let low = lerp(signed(finish(mix(near, row))), signed(finish(mix(far, row))), across)
    let high = lerp(signed(finish(mix(near, row + 1))), signed(finish(mix(far, row + 1))), across)
    lerp(low, high, fade(fract(y)))
}

/// 三维的值噪声。
fn value3(seed: i32, x: fix, y: fix, z: fix) -> fix {
    let layer = cell_of(z)
    // 上下两层各是一张平面的值噪声，种子不同。
    let low = value2(i32(hash(seed, layer) >> 1), x, y)
    let high = value2(i32(hash(seed, layer + 1) >> 1), x, y)
    lerp(low, high, fade(fract(z)))
}

// ---- 梯度噪声：每个格点一个随机的坡向，格点上的高度是 0。起伏的宽窄更匀称，造地形首选。 ----

/// 从格点出发走 `(x, y)`，沿这个格点的坡向升高了多少。坡向有八种，长度都一样。
fn slope2(hashed: i64, x: fix, y: fix) -> fix {
    let a = if bit_and(hashed, 1) == 0 { x } else { -x }
    let b = if bit_and(hashed, 2) == 0 { y } else { -y }
    if bit_and(hashed, 4) == 0 { a + b * 0.5 } else { a * 0.5 + b }
}

/// 在 `[-1, 1]` 里，大多数时候在 -0.6 到 0.6 之间。
fn gradient2(seed: i32, x: fix, y: fix) -> fix {
    let column = i64(cell_of(x))
    let row = i64(cell_of(y))
    let dx = fract(x)
    let dy = fract(y)
    let across = fade(dx)
    let origin = seeded(seed)
    let near = mix(origin, column)
    let far = mix(origin, column + 1)
    let low = lerp(slope2(finish(mix(near, row)), dx, dy), slope2(finish(mix(far, row)), dx - 1.0, dy), across)
    let high = lerp(slope2(finish(mix(near, row + 1)), dx, dy - 1.0), slope2(finish(mix(far, row + 1)), dx - 1.0, dy - 1.0), across)
    clamp(lerp(low, high, fade(dy)) * 1.33333333, -1.0, 1.0)
}

/// 三维的坡向指向立方体十二条棱的中点。
fn slope3(hashed: i64, x: fix, y: fix, z: fix) -> fix {
    let axis = (bit_and(hashed >> 2, 1023) * 3) >> 10
    let a = if axis == 0 { y } else { x }
    let b = if axis == 2 { y } else { z }
    (if bit_and(hashed, 1) == 0 { a } else { -a }) + (if bit_and(hashed, 2) == 0 { b } else { -b })
}

/// 在 `[-1, 1]` 里。洞穴、悬崖、浮空的石头都从它来。
fn gradient3(seed: i32, x: fix, y: fix, z: fix) -> fix {
    let column = i64(cell_of(x))
    let row = i64(cell_of(y))
    let layer = i64(cell_of(z))
    let dx = fract(x)
    let dy = fract(y)
    let dz = fract(z)
    let u = fade(dx)
    let v = fade(dy)
    // 八个角共用前两步散列。
    let origin = seeded(seed)
    let near = mix(origin, column)
    let far = mix(origin, column + 1)
    let a = mix(near, row)
    let b = mix(far, row)
    let c = mix(near, row + 1)
    let d = mix(far, row + 1)
    let front = lerp(
        lerp(slope3(finish(mix(a, layer)), dx, dy, dz), slope3(finish(mix(b, layer)), dx - 1.0, dy, dz), u),
        lerp(slope3(finish(mix(c, layer)), dx, dy - 1.0, dz), slope3(finish(mix(d, layer)), dx - 1.0, dy - 1.0, dz), u),
        v)
    let back = lerp(
        lerp(slope3(finish(mix(a, layer + 1)), dx, dy, dz - 1.0), slope3(finish(mix(b, layer + 1)), dx - 1.0, dy, dz - 1.0), u),
        lerp(slope3(finish(mix(c, layer + 1)), dx, dy - 1.0, dz - 1.0), slope3(finish(mix(d, layer + 1)), dx - 1.0, dy - 1.0, dz - 1.0), u),
        v)
    clamp(lerp(front, back, fade(dz)), -1.0, 1.0)
}

// ---- 分形叠加：一层比一层细一倍、轻一半，大山上有小丘，小丘上有石头。 ----

/// 每一层各用一个种子，层与层之间才不会对齐。
fn octave_seed(seed: i32, octave: i32) -> i32 { i32(hash(seed, octave) >> 1) }

/// 叠 `octaves` 层梯度噪声，结果仍在 `[-1, 1]` 里。
fn fractal2(seed: i32, x: fix, y: fix, octaves: i32) -> fix {
    var total: fix = 0.0
    var whole: fix = 0.0
    var weight: fix = 1.0
    var scale: fix = 1.0
    for i in 0..octaves {
        total += gradient2(octave_seed(seed, i), x * scale, y * scale) * weight
        whole += weight
        weight = weight * 0.5
        scale = scale * 2.0
    }
    if whole == 0.0 { 0.0 } else { total / whole }
}

fn fractal3(seed: i32, x: fix, y: fix, z: fix, octaves: i32) -> fix {
    var total: fix = 0.0
    var whole: fix = 0.0
    var weight: fix = 1.0
    var scale: fix = 1.0
    for i in 0..octaves {
        total += gradient3(octave_seed(seed, i), x * scale, y * scale, z * scale) * weight
        whole += weight
        weight = weight * 0.5
        scale = scale * 2.0
    }
    if whole == 0.0 { 0.0 } else { total / whole }
}

/// 山脊：噪声穿过 0 的地方折成尖的，连成一道道山梁。在 `[0, 1]` 里，1 是山脊。
fn ridged2(seed: i32, x: fix, y: fix, octaves: i32) -> fix {
    var total: fix = 0.0
    var whole: fix = 0.0
    var weight: fix = 1.0
    var scale: fix = 1.0
    for i in 0..octaves {
        let ridge = 1.0 - abs(gradient2(octave_seed(seed, i), x * scale, y * scale))
        total += ridge * ridge * weight
        whole += weight
        weight = weight * 0.5
        scale = scale * 2.0
    }
    if whole == 0.0 { 0.0 } else { total / whole }
}

// ---- 细胞噪声：每格里随机放一个点，看离谁最近。石板路、干裂的地、国界、生物群系都像这样。 ----

/// `near`、`next` 是到最近和次近的点的距离；`id` 是最近那个点的散列，同一片里都相同。
/// `next - near` 接近 0 的地方是两片的交界。
struct Cellular { near: fix, next: fix, id: i64 }

fn cellular2(seed: i32, x: fix, y: fix) -> Cellular {
    let column = cell_of(x)
    let row = cell_of(y)
    let dx = fract(x)
    let dy = fract(y)
    var near: fix = 16.0
    var next: fix = 16.0
    var id: i64 = 0
    for i in -1..2 {
        for j in -1..2 {
            let hashed = hash2(seed, column + i, row + j)
            // 一个散列拆成两半，各定一个坐标。点不贴着格子的边，这样最近的点一定在周围九格里。
            let to_x = fix(i) + 0.1875 + fraction(bit_and(hashed, 65535) * 65536) * 0.625 - dx
            let to_y = fix(j) + 0.1875 + fraction((hashed >> 16) * 65536) * 0.625 - dy
            let far = to_x * to_x + to_y * to_y
            if far < near {
                next = near
                near = far
                id = hashed
            } else if far < next {
                next = far
            }
        }
    }
    Cellular { near: sqrt(near), next: sqrt(next), id: id }
}
