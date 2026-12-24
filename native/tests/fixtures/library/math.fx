// 数学：逐条对照定义检查，不拿写死的结果。
module math_test : any
use std.bits.*
use std.math.*
use std.hash.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

/// `root` 是不是 `x` 的平方根向下取到最后一格：它的平方不超过 `x`，再加一格就超过了。
/// 用整数的 64 位拆成高低两半相乘，得到精确的平方。
fn is_exact_root(x: fix, root: fix) -> bool {
    let r = fix_to_bits(root)
    let limit = fix_to_bits(x)
    square_at_most(r, limit) and not square_at_most(r + 1, limit)
}

/// `r * r <= limit * 2^32`，`r` 小于 2^48。
fn square_at_most(r: i64, limit: i64) -> bool {
    let high = r >> 24
    let low = bit_and(r, 16777215)
    // r * r = high * high * 2^48 + 2 * high * low * 2^24 + low * low
    let small = low * low + bit_and(2 * high * low, 16777215) * 16777216
    let big = high * high + ((2 * high * low) >> 24) + (small >> 48)
    let rest = bit_and(small, 281474976710655)
    let target_big = limit >> 16
    let target_rest = bit_and(limit, 65535) << 32
    big < target_big or big == target_big and rest <= target_rest
}

fn main() {
    var failed = 0
    for a in -9..10 {
        for b in -4..5 {
            if b == 0 { continue }
            let q = div_floor(a, b)
            let rest = a - q * b
            check("向下取整的除法", rest == 0 or (rest > 0) == (b > 0) and abs(rest) < abs(b), &failed)
            check("向上取整的除法", div_ceil(a, b) == -div_floor(-a, b), &failed)
            if b > 0 { check("环绕", wrap(a, b) == rest, &failed) }
        }
    }
    check("公约数", gcd(12, -18) == 6 and gcd(0, 5) == 5 and gcd(0, 0) == 0 and gcd(17, 5) == 1, &failed)
    check("整数次方", power(3, 13) == 1594323 and power(-2, 63) < 0 and power(7, 0) == 1, &failed)
    for i in 0..200 {
        let n = hash(1, i) >> (i % 32)
        let r = root(n)
        check("整数平方根", r * r <= n and (r + 1) * (r + 1) > n, &failed)
        let x = fix_from_bits((((hash(2, i) >> 1) << 32) + hash(3, i)) >> (i % 60))
        check("定点平方根 " + format(x, 10), is_exact_root(x, sqrt(x)), &failed)
    }
    check("最大的平方根", root(9223372036854775807) == 3037000499 and is_exact_root(2147483647.99, sqrt(2147483647.99)), &failed)
    check("没有平方根", sqrt(0.0) == 0.0 and sqrt(-4.0) == 0.0 and sqrt(4.0) == 2.0 and root(-1) == 0 and root(1) == 1, &failed)

    check("取整", ceil(1.25) == 2.0 and ceil(-1.25) == -1.0 and ceil(3.0) == 3.0, &failed)
    check("四舍五入", round(2.5) == 3.0 and round(-2.5) == -3.0 and round(2.49) == 2.0 and round(-0.2) == 0.0, &failed)
    check("小数部分", fract(-0.25) == 0.75 and fract(3.5) == 0.5 and cell_of(-0.5) == -1, &failed)
    check("插值", lerp(2.0, 6.0, 0.25) == 3.0 and unlerp(2.0, 6.0, 3.0) == 0.25 and unlerp(1.0, 1.0, 5.0) == 0.0, &failed)
    check("平滑", smoothstep(0.0, 2.0, 1.0) == 0.5 and smoothstep(0.0, 2.0, -1.0) == 0.0 and smoothstep(0.0, 2.0, 9.0) == 1.0, &failed)
    check("走近", approach(0.0, 1.0, 0.75) == 0.75 and approach(0.75, 1.0, 0.75) == 1.0 and approach(5.0, 1.0, 1.5) == 3.5, &failed)
    check("来回", ping_pong(1.25, 1.0) == 0.75 and ping_pong(-0.25, 1.0) == 0.25 and ping_pong(2.25, 1.0) == 0.25, &failed)

    for i in -20..31 { check("二的整数次方", exp2(fix(i)) == (if i >= 0 { fix(power(2, i)) } else { fix_from_bits(4294967296 >> -i) }), &failed) }
    for i in 1..100 {
        let x = fraction(hash(4, i)) * 30.0 - 10.0
        let y = exp2(x)
        check("对数与指数相反 " + format(x, 9), abs(log2(y) - x) < 0.0000003, &failed)
        check("指数加法", abs(exp2(x * 0.5) * exp2(x * 0.5) - y) <= y * 0.00000003 + 0.000000002, &failed)
    }
    check("对数", log2(8.0) == 3.0 and log2(0.25) == -2.0 and log2(0.0) == -2147483648.0, &failed)
    check("整数次方", pow(1.5, 3) == 3.375 and pow(2.0, -2) == 0.25 and pow(-2.0, 3) == -8.0 and pow(9.0, 0) == 1.0, &failed)

    for i in 0..64 {
        let turn = fix(i) / 64.0 - 0.5
        for size in [0.01, 1.0, 1000000.0] {
            let found = angle_of(cos_turns(turn) * size, sin_turns(turn) * size)
            check("角度 " + format(turn, 6), abs(turn_between(found, turn)) < 0.000001 or size < 1.0 and abs(turn_between(found, turn)) < 0.00001, &failed)
        }
    }
    check("四个方向", angle_of(1.0, 0.0) == 0.0 and angle_of(0.0, 1.0) == 0.25 and angle_of(-1.0, 0.0) == 0.5 and angle_of(0.0, -1.0) == -0.25 and angle_of(0.0, 0.0) == 0.0, &failed)
    check("最近的转法", turn_between(0.9, 0.1) == turn_between(0.4, 0.6) and turn_between(0.1, 0.9) < 0.0, &failed)
    if failed == 0 { print("全部通过") }
}
