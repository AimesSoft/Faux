// 散列、随机和噪声：看统计上的样子，也看边角情形。
module chance_test : any
use std.bits.*
use std.hash.*
use std.list.*
use std.math.*
use std.noise.*
use std.random.*
use std.stats.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

/// 每一位输出改变的次数应当都在一半上下。
fn avalanche(failed: inout i32) {
    var flips = filled(32, 0)
    for i in 0..300 {
        let before = hash3(5, i, i * 7, -i)
        let changed = bit_xor(before, hash3(5, i, i * 7 + 1, -i))
        for place in 0..32 { flips[place] += i32(bit_and(changed >> place, 1)) }
    }
    for count in flips { check("雪崩 " + format(count), count > 100 and count < 200, &failed) }
}

fn main() {
    var failed = 0
    avalanche(&failed)
    check("次序有别", hash2(1, 2, 3) != hash2(1, 3, 2) and hash2(1, 2, 3) != hash2(2, 1, 3) and hash_text(0, "ab") != hash_text(0, "ba"), &failed)
    check("负数", hash(-1, -2147483647) >= 0 and hash(-1, 5) < 4294967296, &failed)

    var r = rng(9)
    var again = rng(9)
    var counts = filled(6, 0)
    var whole = tally()
    var bell = tally()
    for _ in 0..900 {
        let face = r.between(1, 6)
        counts[face - 1] += 1
        check("同样的种子", face == again.between(1, 6), &failed)
        var other = again.fork("别处")
        whole.add(other.unit())
        bell.add(r.normal(10.0, 2.0))
        again.normal(10.0, 2.0)
    }
    check("骰子匀称", counts.all(fn(count: i32) { count > 105 and count < 195 }), &failed)
    check("分出来的不动自己", whole.low == whole.high, &failed)
    check("正态", abs(bell.mean - 10.0) < 0.15 and abs(bell.deviation() - 2.0) < 0.15, &failed)
    check("范围的边", r.below(0) == 0 and r.below(-3) == 0 and r.between(4, 4) == 4 and r.between(5, 2) == 5, &failed)
    let widest = r.between(-2147483647 - 1, 2147483647)
    check("最宽的范围", widest != r.between(-2147483647 - 1, 2147483647), &failed)

    var cards = numbers(0, 30)
    cards.shuffle(&r)
    var sorted = cards.clone()
    sorted.sort()
    check("洗牌", sorted == numbers(0, 30) and cards != sorted, &failed)
    let some = cards.sample(&r, 10)
    check("抽样", some.len() == 10 and some.unique().len() == 10 and cards.sample(&r, 99).len() == 30, &failed)
    let nobody: [i32] = []
    check("挑", nobody.pick(&r) == none and (cards.pick(&r) != none), &failed)
    var heavy = filled(3, 0)
    for _ in 0..1000 { heavy[([1, 0, 9].weighted(&r) ?? 1)] += 1 }
    check("份量", heavy[1] == 0 and heavy[0] > 60 and heavy[0] < 140 and [0, -1].weighted(&r) == none, &failed)
    var pieces = bag([2, 1])
    for _ in 0..5 {
        var round = [0, 0]
        for _ in 0..3 { round[(pieces.draw(&r) ?? 0)] += 1 }
        check("袋子", round == [2, 1], &failed)
    }
    var hollow = bag([0])
    check("空袋子", hollow.draw(&r) == none, &failed)

    if let kind = dice("4d6k3-1") { check("骰子的写法", kind == Dice { count: 4, sides: 6, keep: 3, bonus: -1 }, &failed) }
    else { check("骰子的写法", false, &failed) }
    for bad in ["", "d", "3", "3d", "0d6", "3d6+", "3d6k4", "3d6+1+1", "xd6", "3d-6"] { check("不是骰子 " + bad, dice(bad) == none, &failed) }
    if let kind = dice("4d6k3") {
        for _ in 0..200 {
            let total = r.roll(kind)
            check("掷", total >= kind.lowest() and total <= kind.highest(), &failed)
        }
    }

    // 噪声：不超出范围，相邻的地方差得很小，格点上的梯度噪声是 0，过了接缝也连续。
    var low: fix = 0.0
    var high: fix = 0.0
    for i in 0..400 {
        let x = fraction(hash(20, i)) * 40.0 - 20.0
        let y = fraction(hash(21, i)) * 40.0 - 20.0
        let z = fraction(hash(22, i)) * 40.0 - 20.0
        let step: fix = 0.0001
        let here = gradient3(3, x, y, z)
        low = min(low, here)
        high = max(high, here)
        check("三维连续", abs(gradient3(3, x + step, y, z) - here) < 0.001 and abs(gradient3(3, x, y, z - step) - here) < 0.001, &failed)
        check("二维连续", abs(gradient2(3, x, y + step) - gradient2(3, x, y)) < 0.001 and abs(value3(3, x, y, z + step) - value3(3, x, y, z)) < 0.001, &failed)
        let edge = floor(x)
        check("接缝", abs(gradient2(4, edge - step, y) - gradient2(4, edge, y)) < 0.001 and abs(value2(4, edge - step, y) - value2(4, edge, y)) < 0.001, &failed)
        check("格点", gradient3(3, edge, floor(y), floor(z)) == 0.0 and gradient2(3, edge, floor(y)) == 0.0, &failed)
        check("分形的范围", abs(fractal2(3, x, y, 5)) <= 1.0 and abs(fractal3(3, x, y, z, 3)) <= 1.0, &failed)
        let ridge = ridged2(3, x, y, 3)
        check("山脊的范围", ridge >= 0.0 and ridge <= 1.0, &failed)
        let cells = cellular2(3, x, y)
        check("细胞", cells.near <= cells.next and cells.near < 1.2 and abs(cellular2(3, x + step, y).near - cells.near) < 0.001, &failed)
    }
    check("噪声够高也够低", low < -0.45 and high > 0.45, &failed)
    check("远处", abs(gradient3(3, 2147483000.5, -2147483000.5, 0.25)) <= 1.0 and fractal2(3, 1.5, 1.5, 0) == 0.0, &failed)
    if failed == 0 { print("全部通过") }
}
