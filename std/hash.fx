// 把数和文本打散成看不出规律的数。同样的输入永远得到同样的结果，所以可以直接拿坐标当随机数的来源：
// 不用存整张地图，也不管按什么次序去问。
//
// 结果都是 `0..4294967296` 里的整数，也就是 32 位；中间算到 63 位，不会越界。
module std.hash : any
use std.bits.*
use std.text.*

/// 把一个数揉进 `state`，得到新的 `state`。要散列一串数，就从 `seeded` 开始依次揉进去，最后 `finish`。
fn mix(state: i64, value: i64) -> i64 {
    let sum = bit_and(state + bit_and(value, 4294967295), 4294967295)
    let spread = bit_and(sum * 1540483477, 4294967295)
    bit_xor(spread, spread >> 15)
}

/// 从种子得到最初的 `state`。相邻的种子得到毫不相干的结果。
fn seeded(seed: i32) -> i64 { mix(715094163, i64(seed)) }

/// 最后再打散一次。每一位输入都会影响结果的每一位。
fn finish(state: i64) -> i64 {
    let a = bit_and(bit_xor(state, state >> 15) * 739982445, 4294967295)
    let b = bit_and(bit_xor(a, a >> 12) * 695872825, 4294967295)
    bit_xor(b, b >> 15)
}

/// 一个、两个、三个整数的散列，各带一个种子。
fn hash(seed: i32, x: i32) -> i64 { finish(mix(seeded(seed), i64(x))) }
fn hash2(seed: i32, x: i32, y: i32) -> i64 { finish(mix(mix(seeded(seed), i64(x)), i64(y))) }
fn hash3(seed: i32, x: i32, y: i32, z: i32) -> i64 { finish(mix(mix(mix(seeded(seed), i64(x)), i64(y)), i64(z))) }

/// 文本的散列，适合拿名字当种子：`rng(seed_from("小岛"))`。
fn hash_text(seed: i32, text: Text) -> i64 {
    var state = seeded(seed)
    for code in text.codes() { state = mix(state, i64(code)) }
    finish(state)
}

/// 用文本得到一个种子。
fn seed_from(text: Text) -> i32 { i32(hash_text(0, text) >> 1) }

/// 把 32 位的散列当成 `[0, 1)` 里的小数。
fn fraction(hashed: i64) -> fix { fix_from_bits(hashed) }
