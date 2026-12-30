// 逐位运算和定点数的位。
module bits : any
use std.bits.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

/// 用除法和余数按定义逐位求异或，和内建的比较。
fn slow_xor(a: u64, b: u64) -> u64 {
    var left = a
    var right = b
    var result: u64 = 0
    var place: u64 = 1
    for i in 0..64 {
        if left % 2 != right % 2 { result += place }
        left = left / 2
        right = right / 2
        if i < 63 { place = place * 2 }
    }
    result
}

fn main() {
    var failed = 0
    let words: [u64] = [0, 1, 255, 4294967296, 9223372036854775807, 9223372036854775808, 18446744073709551615]
    for a in words {
        for b in words {
            check("u64 异或", bit_xor(a, b) == slow_xor(a, b), &failed)
            check("与加或", bit_and(a, b) == a - (bit_or(a, b) - b), &failed)
        }
    }
    let small: [i8] = [-128, -127, -1, 0, 1, 127]
    for a in small {
        for b in small {
            check("i8 异或", bit_xor(bit_xor(a, b), b) == a, &failed)
            check("i8 与", i32(bit_and(a, b)) == bit_and(i32(a), i32(b)), &failed)
            check("i8 或", i64(bit_or(a, b)) == bit_or(i64(a), i64(b)), &failed)
        }
    }
    let narrow: u8 = 200
    check("u8", bit_xor(narrow, 255) == 55, &failed)
    check("负数", bit_and(-6, -3) == -8 and bit_or(-6, 3) == -5, &failed)
    let whole: [fix] = [0.0, 1.0, -1.0, 0.5, -2147483648.0]
    for x in whole { check("定点往返", fix_from_bits(fix_to_bits(x)) == x, &failed) }
    check("定点的位", fix_to_bits(1.5) == 6442450944 and fix_to_bits(-1.0) == -4294967296, &failed)
    check("最小的一格", fix_from_bits(1) > 0.0 and fix_from_bits(1) / 2.0 == 0.0, &failed)
    if failed == 0 { print("全部通过") }
}
