// 整数和定点数的常用计算。除了标明的几个，结果都精确到定点数的最后一格，在所有平台上逐位相同。
//
// 角度一律以圈为单位：0.25 是直角，1.0 转回原处。
module std.math : any
use std.bits.*

// ---- 整数 ----

/// 向下取整的除法：`div_floor(-7, 2)` 是 -4。普通的 `/` 向零取整，在 0 两边会各占一格，格子坐标要用这个。
fn div_floor(a: i32, b: i32) -> i32 {
    let quotient = a / b
    if a % b != 0 and (a < 0) != (b < 0) { quotient - 1 } else { quotient }
}

/// 向上取整的除法：`div_ceil(7, 2)` 是 4。
fn div_ceil(a: i32, b: i32) -> i32 {
    let quotient = a / b
    if a % b != 0 and (a < 0) == (b < 0) { quotient + 1 } else { quotient }
}

/// 总落在 `0..n` 里的余数：`wrap(-1, 8)` 是 7。环形的地图和轮流的下标用它。`n` 应当是正数。
fn wrap(a: i32, n: i32) -> i32 {
    let rest = a % n
    if rest < 0 { rest + n } else { rest }
}

/// -1、0 或 1。
fn sign(x: i32) -> i32 { if x > 0 { 1 } else if x < 0 { -1 } else { 0 } }

/// 最大公约数，不为负；`gcd(0, 0)` 是 0。
fn gcd(a: i32, b: i32) -> i32 {
    var x = a
    var y = b
    while y != 0 {
        let rest = x % y
        x = y
        y = rest
    }
    abs(x)
}

/// 整数的非负整数次方，放不下时报越界。
fn power(base: i64, times: i32) -> i64 {
    var result: i64 = 1
    var square = base
    var left = times
    while left > 0 {
        if left % 2 == 1 { result *= square }
        left = left / 2
        if left > 0 { square *= square }
    }
    result
}

/// 平方根的整数部分；负数得 0。
fn root(n: i64) -> i64 {
    if n < 2 { return max(n, 0) }
    var guess: i64 = 1
    while guess < n / guess { guess *= 2 }
    loop {
        let next = (guess + n / guess) / 2
        if next >= guess { return guess }
        guess = next
    }
}

// ---- 取整 ----

/// 向上取整。
fn ceil(x: fix) -> fix { -floor(-x) }

/// 取最近的整数，恰好一半时远离零：2.5 得 3，-2.5 得 -3。
fn round(x: fix) -> fix { if x < 0.0 { -floor(0.5 - x) } else { floor(x + 0.5) } }

/// 小数部分，总在 `[0, 1)` 里：`fract(-0.25)` 是 0.75。
fn fract(x: fix) -> fix { x - floor(x) }

/// 所在的整数格，也就是向下取整后的整数。`i32(x)` 是向零取整，在 0 两边不对称。
fn cell_of(x: fix) -> i32 { i32(floor(x)) }

// ---- 插值与范围 ----

/// 从 `a` 到 `b` 走 `t` 的比例，`t` 可以超出 0 到 1。
fn lerp(a: fix, b: fix, t: fix) -> fix { a + (b - a) * t }

/// `lerp` 的反面：`x` 在 `a` 到 `b` 的什么比例上。两端相同时得 0。
fn unlerp(a: fix, b: fix, x: fix) -> fix { if a == b { 0.0 } else { (x - a) / (b - a) } }

/// 夹到 0 与 1 之间。
fn unit(x: fix) -> fix { clamp(x, 0.0, 1.0) }

/// 0 到 1 之间平滑的过渡，两端的斜率是 0；`x` 不到 `low` 得 0，过了 `high` 得 1。
fn smoothstep(low: fix, high: fix, x: fix) -> fix {
    let t = unit(unlerp(low, high, x))
    t * t * (3.0 - 2.0 * t)
}

/// 朝 `target` 走一步，最多走 `step`，不会走过头。
fn approach(x: fix, target: fix, step: fix) -> fix {
    if x < target { min(x + step, target) } else { max(x - step, target) }
}

/// 在 0 与 `length` 之间来回：巡逻、呼吸灯。
fn ping_pong(x: fix, length: fix) -> fix {
    if length <= 0.0 { return 0.0 }
    let round_trip = length * 2.0
    let rest = x % round_trip
    let at = if rest < 0.0 { rest + round_trip } else { rest }
    if at > length { round_trip - at } else { at }
}

// ---- 根、指数和对数 ----

/// 平方根，向下取到定点数的最后一格；负数得 0。
fn sqrt(x: fix) -> fix {
    if x <= 0.0 { return 0.0 }
    // 先找一个不小于根的 2 的幂，再用牛顿法从上面逼近。
    var guess: fix = 1.0
    if x > 1.0 {
        while guess < x / guess { guess = guess * 2.0 }
    } else {
        while guess * 0.25 * guess >= x { guess = guess * 0.5 }
    }
    loop {
        let next = (guess + x / guess) * 0.5
        if next >= guess { return guess }
        guess = next
    }
}

/// 整数次方，次数可以是负的。中途放不下时报越界。
fn pow(x: fix, times: i32) -> fix {
    if times < 0 { return 1.0 / pow(x, -times) }
    var result: fix = 1.0
    var square = x
    var left = times
    while left > 0 {
        if left % 2 == 1 { result = result * square }
        left = left / 2
        if left > 0 { square = square * square }
    }
    result
}

/// 2 的 `x` 次方，相对误差不超过一亿分之一；`x` 达到 31 时报越界，很小时得 0。
fn exp2(x: fix) -> fix {
    let whole = cell_of(x)
    if whole < -33 { return 0.0 }
    // 先求 2 的 f/8 次方，那里幂级数收得很快，再平方三次。
    let t = fract(x) * 0.08664339757
    let small = 1.0 + t * (1.0 + t * (0.5 + t * (0.16666666667 + t * (0.04166666667 + t * 0.00833333333))))
    let quarter = small * small
    let half = quarter * quarter
    let result = half * half
    if whole >= 0 { result * fix(power(2, whole)) } else { fix_from_bits(fix_to_bits(result) >> -whole) }
}

/// 以 2 为底的对数，误差不超过几格；`x` 不是正数时没有对数，返回最小的定点数。
fn log2(x: fix) -> fix {
    if x <= 0.0 { return -2147483648.0 }
    var whole = 0
    var rest = x
    while rest >= 2.0 {
        rest = rest * 0.5
        whole += 1
    }
    while rest < 1.0 {
        rest = rest * 2.0
        whole -= 1
    }
    // 每平方一次，对数翻倍，溢出 2 的那一位就是下一位小数。
    var result = fix(whole)
    var digit: fix = 0.5
    while digit > 0.0 {
        rest = rest * rest
        if rest >= 2.0 {
            rest = rest * 0.5
            result += digit
        }
        digit = digit * 0.5
    }
    result
}

// ---- 角度 ----

/// 从 x 轴正向转到方向 `(x, y)` 的角度，在 `(-0.5, 0.5]` 圈里；原点得 0。误差在百万分之一圈以内。
fn angle_of(x: fix, y: fix) -> fix {
    let size = max(abs(x), abs(y))
    if size == 0.0 { return 0.0 }
    let along = x / size
    let across = y / size
    // 在八分之一圈里先粗估一个角，再按它的正弦和余弦量出还差多少。
    let steep = abs(across) > abs(along)
    let slope = if steep { abs(along) } else { abs(across) }
    let rough = slope * (0.125 + 0.0434 * (1.0 - slope))
    var angle = if steep { 0.25 - rough } else { rough }
    if along < 0.0 { angle = 0.5 - angle }
    if across < 0.0 { angle = -angle }
    for _ in 0..2 {
        let c = cos_turns(angle)
        let s = sin_turns(angle)
        angle += (across * c - along * s) / (along * c + across * s) * 0.15915494309
    }
    if angle <= -0.5 { angle + 1.0 } else { angle }
}

/// 从角 `from` 转到角 `to` 最近的转法，正的是逆时针，在 `[-0.5, 0.5)` 圈里。
fn turn_between(from: fix, to: fix) -> fix { fract(to - from + 0.5) - 0.5 }
