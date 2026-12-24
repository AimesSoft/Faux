// 数组、可选值和统计。
module list_test : any
use std.hash.*
use std.list.*
use std.math.*
use std.stats.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

struct Card { rank: i32, order: i32 }

fn main() {
    var failed = 0
    // 各种长度都排一遍，和插入排序比较，再看相同的有没有乱。
    for count in 0..40 {
        var cards: [Card] = []
        for i in 0..count { cards.push(Card { rank: i32(hash(count, i) % 7), order: i }) }
        var slow: [Card] = []
        for card in cards {
            var at = slow.len()
            while at > 0 and slow[at - 1].rank > card.rank { at -= 1 }
            slow.insert_at(at, card)
        }
        cards.sort_by(fn(a: Card, b: Card) { a.rank < b.rank })
        check("稳定排序 " + format(count), cards == slow, &failed)
        let ranks = cards.map(fn(card: Card) { card.rank })
        for wanted in -1..8 {
            let at = ranks.lower_bound(wanted)
            check("二分", (at == 0 or ranks[at - 1] < wanted) and (at == count or ranks[at] >= wanted), &failed)
        }
    }
    var numbers_down: [fix] = [3.5, -1.0, 2.0]
    numbers_down.sort()
    let numbers_up: [fix] = [-1.0, 2.0, 3.5]
    check("排定点数", numbers_down == numbers_up, &failed)

    let xs = [5, 3, 5, 1]
    check("找", (xs.index_of(5) ?? -1) == 0 and xs.index_of(9) == none and (xs.find(fn(x: i32) { x < 4 }) ?? -1) == 1, &failed)
    check("最好的", (xs.best(fn(x: i32) { x }) ?? -1) == 0 and (xs.best(fn(x: i32) { -x }) ?? -1) == 3, &failed)
    check("计数", xs.count(fn(x: i32) { x == 5 }) == 2 and xs.any(fn(x: i32) { x == 1 }) and not xs.all(fn(x: i32) { x > 1 }), &failed)
    check("变换", xs.map(fn(x: i32) { x * 2 }) == [10, 6, 10, 2] and xs.filter(fn(x: i32) { x > 3 }) == [5, 5], &failed)
    check("累加", xs.fold("", fn(text: Text, x: i32) { text + format(x) }) == "5351", &failed)
    check("切", xs.slice(1, 3) == [3, 5] and xs.slice(-5, 1) == [5] and xs.slice(3, 99) == [1] and xs.slice(3, 1).len() == 0, &failed)
    check("去重", xs.unique() == [5, 3, 1] and (xs.last() ?? 0) == 1, &failed)
    let pairs_up: [(i32, fix)] = [(5, -1.0), (3, 2.0), (5, 3.5)]
    check("配对", xs.zip(&numbers_down) == pairs_up, &failed)
    var ys = numbers(0, 5)
    ys.reverse()
    check("倒", ys == [4, 3, 2, 1, 0], &failed)
    ys.insert_at(2, 9)
    ys.insert_at(6, 8)
    check("插", ys == [4, 3, 9, 2, 1, 0, 8] and ys.remove_at(0) == 4 and ys.swap_remove(1) == 9 and ys == [3, 8, 2, 1, 0], &failed)
    ys.append(&xs)
    check("接", ys.len() == 9 and ys[8] == 1 and filled(3, true) == [true, true, true] and filled(-1, 0).len() == 0, &failed)

    let data: [fix] = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]
    let empty: [fix] = []
    check("统计", mean(&data) == 5.0 and variance(&data) == 4.0 and deviation(&data) == 2.0, &failed)
    check("空的统计", mean(&empty) == 0.0 and deviation(&empty) == 0.0 and quantile(&empty, 0.5) == 0.0, &failed)
    check("分位", quantile(&data, 0.5) == 4.5 and quantile(&data, 0.0) == 2.0 and quantile(&data, 1.0) == 9.0, &failed)
    check("分布", histogram(&data, 0.0, 8.0, 4) == [0, 1, 5, 2], &failed)
    var seen = tally()
    for x in data { seen.add(x) }
    check("边来边算", abs(seen.mean - 5.0) < 0.00001 and abs(seen.deviation() - 2.0) < 0.00001 and seen.low == 2.0 and seen.high == 9.0, &failed)
    if failed == 0 { print("全部通过") }
}
