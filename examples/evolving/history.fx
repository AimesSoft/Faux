// 第二版从明确的统计起点开始保留输入，累计值则跨版本继续。
module stream : sim
use std.list.*

struct History {
    total: i64,
    samples: [i32]
}
var history: History = default

fn start_window(previous: i64) -> History {
    History { total: previous, samples: [] }
}

fn ingest(n: i32) -> i64 {
    history.total += i64(n)
    history.samples.push(n)
    history.total
}

// 整数样本的中位数可能带半个单位，返回其精确的两倍。
fn twice_median() -> i64? {
    let count = history.samples.len()
    if count == 0 { return none }
    var ordered = history.samples.clone()
    ordered.sort()
    i64(ordered[(count - 1) / 2]) + i64(ordered[count / 2])
}
