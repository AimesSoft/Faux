// 随机，但完全由种子决定。`Rng` 是普通的值，放在世界里就跟着存档，跟着回滚，重放时得到同样的结果。
//
//     var r = rng(7)
//     r.between(1, 6)                     // 掷一个骰子
//     r.roll(dice("3d6+2")!)              // 掷三个，加二
//     ["剑", "盾", "烤鱼"].pick(&r)        // 挑一样
//
// 不同用途各用各的 `Rng`（见 `fork`），这样多掷一次战利品不会改变明天的天气。
module std.random : any
use std.hash.*
use std.math.*
use std.text.*

/// `seed` 定下是哪一串数，`drawn` 是已经取走了几个。
struct Rng { seed: i32, drawn: i64 = 0 }

fn rng(seed: i32) -> Rng { Rng { seed: seed } }

/// 下一个 32 位的数。其余的都从它来，给它打补丁就能改变所有的随机。
fn Rng.next(self: inout Rng) -> i64 {
    self.drawn += 1
    finish(mix(mix(seeded(self.seed), self.drawn), i64(self.seed)))
}

/// 分出一个互不相干的 `Rng`，不影响自己接下来的数。同一个 `label` 总是分出同一个。
fn Rng.fork(self: ref Rng, label: Text) -> Rng { rng(i32(hash_text(self.seed, label) >> 1)) }

/// `0..n` 里的一个整数；`n` 不是正数时得 0。
fn Rng.below(self: inout Rng, n: i32) -> i32 { i32((self.next() * i64(max(n, 0))) >> 32) }

/// `low` 到 `high` 之间的一个整数，两头都可能取到；`high` 比 `low` 小时得 `low`。
fn Rng.between(self: inout Rng, low: i32, high: i32) -> i32 {
    let span = max(i64(high) - i64(low) + 1, 1)
    i32(i64(low) + (((self.next() >> 1) * span) >> 31))
}

/// `[0, 1)` 里的一个小数。
fn Rng.unit(self: inout Rng) -> fix { fraction(self.next()) }

/// `[low, high)` 里的一个小数。
fn Rng.within(self: inout Rng, low: fix, high: fix) -> fix { low + (high - low) * self.unit() }

/// 有 `share`（0 到 1）的可能是 `true`。
fn Rng.chance(self: inout Rng, share: fix) -> bool { self.unit() < share }

/// 正态分布：大多数离 `middle` 不远，约三分之二在 `spread` 以内，偶尔有很远的。身高、伤害、误差都像这样。
fn Rng.normal(self: inout Rng, middle: fix, spread: fix) -> fix {
    let far = sqrt(-1.38629436112 * log2(1.0 - self.unit()))
    middle + spread * far * cos_turns(self.unit())
}

// ---- 从一堆东西里挑 ----

/// 随便挑一个；空数组没有可挑的。
fn Array.pick<T>(self: ref [T], r: inout Rng) -> T? {
    if self.len() == 0 { none } else { self[r.below(self.len())] }
}

/// 把数组里的数当作份量挑一个，返回下标：`[70, 25, 5].weighted(&r)` 有七成是 0。份量不是正数的挑不到；全都挑不到时是 `none`。
fn Array.weighted(self: ref [i32], r: inout Rng) -> i32? {
    var whole = 0
    for weight in self { whole += max(weight, 0) }
    var at = r.below(whole)
    for i in 0..self.len() {
        at -= max(self[i], 0)
        if at < 0 { return i }
    }
    none
}

/// 洗牌。每一种次序的可能都一样。
fn Array.shuffle<T>(self: inout [T], r: inout Rng) {
    var left = self.len()
    while left > 1 {
        let other = r.below(left)
        left -= 1
        let kept = self[left]
        self[left] = self[other]
        self[other] = kept
    }
}

/// 不重复地挑 `count` 个，不够就全要。挑出来的次序也是随机的。
fn Array.sample<T>(self: ref [T], r: inout Rng, count: i32) -> [T] {
    var pool = self.clone()
    var out: [T] = []
    for _ in 0..min(count, self.len()) {
        let at = r.below(pool.len())
        out.push(pool[at])
        pool[at] = pool[pool.len() - 1]
        pool.pop()
    }
    move out
}

// ---- 不放回的袋子 ----

/// 袋子：每种东西按数量放进去，抽一个少一个，抽空了再装满。长远看比例和 `weighted` 一样，
/// 但不会连着倒霉，方块游戏发方块就用这个办法。
struct Bag { counts: [i32], rest: [i32] }

/// `counts[i]` 是第 `i` 种放几个：`bag([4, 2, 1])`。
fn bag(counts: [i32]) -> Bag { Bag { counts: counts.clone(), rest: [] } }

/// 抽一个，返回是第几种；袋子里什么也没放过时是 `none`。
fn Bag.draw(self: inout Bag, r: inout Rng) -> i32? {
    if self.rest.len() == 0 {
        for i in 0..self.counts.len() { for _ in 0..self.counts[i] { self.rest.push(i) } }
        if self.rest.len() == 0 { return none }
    }
    let at = r.below(self.rest.len())
    let kind = self.rest[at]
    self.rest[at] = self.rest[self.rest.len() - 1]
    self.rest.pop()
    kind
}

// ---- 骰子 ----

/// 掷 `count` 个 `sides` 面的骰子，留下最大的 `keep` 个，加起来再加 `bonus`。
struct Dice { count: i32, sides: i32, keep: i32, bonus: i32 = 0 }

/// 读骰子的写法：`"d20"`、`"3d6+2"`、`"4d6k3"`（掷四个留三个大的）、`"2d8-1"`。写得不对就是 `none`。
fn dice(text: Text) -> Dice? {
    let plus = text.replace("-", "+-").split("+")
    if plus.len() > 2 { return none }
    let kept = plus[0].split("k")
    let parts = kept[0].split("d")
    if parts.len() != 2 or kept.len() > 2 { return none }
    guard let count = if parts[0] == "" { 1 } else { parts[0].to_int() } else { return none }
    guard let sides = parts[1].to_int() else { return none }
    guard let keep = if kept.len() == 2 { kept[1].to_int() } else { count } else { return none }
    guard let bonus = if plus.len() == 2 { plus[1].to_int() } else { 0 } else { return none }
    if count < 1 or count > 1000 or sides < 1 or sides > 1000000 or keep < 1 or keep > count { return none }
    Dice { count: count, sides: sides, keep: keep, bonus: bonus }
}

fn Rng.roll(self: inout Rng, dice: Dice) -> i32 {
    var faces: [i32] = []
    for _ in 0..dice.count { faces.push(self.between(1, dice.sides)) }
    // 一次拿掉一个最小的，直到剩下要留的那么多。
    while faces.len() > dice.keep {
        var least = 0
        for i in 1..faces.len() { if faces[i] < faces[least] { least = i } }
        faces[least] = faces[faces.len() - 1]
        faces.pop()
    }
    var total = dice.bonus
    for face in faces { total += face }
    total
}

/// 最少和最多能掷出多少。
fn Dice.lowest(self: Dice) -> i32 { self.keep + self.bonus }
fn Dice.highest(self: Dice) -> i32 { self.keep * self.sides + self.bonus }
