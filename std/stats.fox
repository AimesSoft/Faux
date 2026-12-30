// 一串定点数的统计。空数组的各项都是 0。
module std.stats : any
use std.math.*
use std.list.*

/// 加起来。
fn total(xs: ref [fix]) -> fix { xs.fold(0.0, fn(sum: fix, x: fix) { sum + x }) }

/// 平均数。
fn mean(xs: ref [fix]) -> fix { if xs.len() == 0 { 0.0 } else { total(&xs) / fix(xs.len()) } }

/// 方差：离平均数的距离平方的平均。
fn variance(xs: ref [fix]) -> fix {
    let middle = mean(&xs)
    let squares = xs.map(fn(x: fix) { (x - middle) * (x - middle) })
    mean(&squares)
}

/// 标准差，和数据同一个单位。
fn deviation(xs: ref [fix]) -> fix { sqrt(variance(&xs)) }

/// 排好序后走到 `share`（0 到 1）那里的数，落在两个数之间时按比例取。`quantile(&xs, 0.5)` 是中位数。
fn quantile(xs: ref [fix], share: fix) -> fix {
    if xs.len() == 0 { return 0.0 }
    var sorted = xs.clone()
    sorted.sort()
    let at = unit(share) * fix(xs.len() - 1)
    let low = cell_of(at)
    lerp(sorted[low], sorted[min(low + 1, xs.len() - 1)], fract(at))
}

/// 把 `low` 到 `high` 平分成 `bins` 份，数每份里落了几个。范围外的算进两头的那一份。
fn histogram(xs: ref [fix], low: fix, high: fix, bins: i32) -> [i32] {
    var counts = filled(bins, 0)
    for x in xs {
        counts[clamp(cell_of(unlerp(low, high, x) * fix(bins)), 0, bins - 1)] += 1
    }
    move counts
}

/// 一边来数据一边统计，不用把数据都留着：帧时间、伤害、得分。
struct Tally { count: i32 = 0, mean: fix = 0.0, spread: fix = 0.0, low: fix = 0.0, high: fix = 0.0 }

fn tally() -> Tally { Tally {} }

fn Tally.add(self: inout Tally, x: fix) {
    self.low = if self.count == 0 { x } else { min(self.low, x) }
    self.high = if self.count == 0 { x } else { max(self.high, x) }
    self.count += 1
    let off = x - self.mean
    self.mean += off / fix(self.count)
    // 方差也这样一点点往新的数靠，不累加平方和，数据再多也不会越界。
    self.spread += (off * (x - self.mean) - self.spread) / fix(self.count)
}

fn Tally.deviation(self: ref Tally) -> fix { sqrt(self.spread) }
