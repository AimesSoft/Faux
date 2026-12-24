// 在平面格子上找路、灌水和看东西。`open[i]` 表示第 `i` 格能不能走。
module std.path : any
use std.grid.*
use std.vec.*
use std.list.*
use std.collections.*

/// 从 `from` 出发走到每一格最少要几步，走不到的是 -1。只能横竖走。
///
/// 一次算出来，能回答很多问题：哪里连得通，最远的角落在哪，整群敌人各自往哪边追（见 `downhill`）。
fn flood(area: Area, open: ref [bool], from: i32) -> [i32] {
    var steps = filled(area.count(), -1)
    if not open[from] { return move steps }
    var queue = [from]
    steps[from] = 0
    var head = 0
    while head < queue.len() {
        let here = queue[head]
        head += 1
        let x = here % area.w
        if x > 0 { reach(&steps, &queue, &open, here - 1, steps[here] + 1) }
        if x < area.w - 1 { reach(&steps, &queue, &open, here + 1, steps[here] + 1) }
        if here >= area.w { reach(&steps, &queue, &open, here - area.w, steps[here] + 1) }
        if here < area.count() - area.w { reach(&steps, &queue, &open, here + area.w, steps[here] + 1) }
    }
    move steps
}

fn reach(steps: inout [i32], queue: inout [i32], open: ref [bool], to: i32, count: i32) {
    if open[to] and steps[to] < 0 {
        steps[to] = count
        queue.push(to)
    }
}

/// 顺着 `flood` 的结果往回走一步，离出发点更近；已经到了或者走不到时原地不动。
fn downhill(area: Area, steps: ref [i32], from: i32) -> i32 {
    var best = from
    let ways = four_ways()
    for next in area.near(from, &ways) {
        if steps[next] >= 0 and steps[next] < steps[best] { best = next }
    }
    best
}

/// 给连成一片的格子编号，从 0 开始，不能走的是 -1。编号按每片最靠前的格子排。
fn regions(area: Area, open: ref [bool]) -> [i32] {
    var labels = filled(area.count(), -1)
    let ways = four_ways()
    var count = 0
    for first in 0..area.count() {
        if not open[first] or labels[first] >= 0 { continue }
        var stack = [first]
        labels[first] = count
        while let here = stack.pop() {
            for next in area.near(here, &ways) {
                if open[next] and labels[next] < 0 {
                    labels[next] = count
                    stack.push(next)
                }
            }
        }
        count += 1
    }
    move labels
}

/// 总花费最小的路，从 `from` 到 `to`，两头都在里面；没有路时是空的。只能横竖走。
/// `cost[i]` 是走进第 `i` 格的花费，至少是 1；0 或负数表示不能走。
fn find_path(area: Area, cost: ref [i32], from: i32, to: i32) -> [i32] {
    let ways = four_ways()
    let goal = area.at(to)
    var spent = filled(area.count(), -1)
    var came = filled(area.count(), -1)
    var done = filled(area.count(), false)
    var queue: [(i32, i32)] = []
    spent[from] = 0
    queue.heap_push(0, from)
    while let (_, here) = queue.heap_pop() {
        if here == to { return trail(&came, to) }
        if done[here] { continue }
        done[here] = true
        for next in area.near(here, &ways) {
            if cost[next] <= 0 or done[next] { continue }
            let total = spent[here] + cost[next]
            if spent[next] < 0 or total < spent[next] {
                spent[next] = total
                came[next] = here
                // 剩下的路至少还要这么多步，先看离终点近的。
                queue.heap_push(total + area.at(next).steps(goal), next)
            }
        }
    }
    []
}

fn trail(came: ref [i32], to: i32) -> [i32] {
    var out = [to]
    var at = to
    while came[at] >= 0 {
        at = came[at]
        out.push(at)
    }
    out.reverse()
    move out
}

// ---- 视野 ----

/// 站在 `from` 能看到哪些格子，最远看 `radius` 格。挡住视线的格子自己看得到，它后面的看不到。
///
/// 看得到是相互的：空地上的甲看得到空地上的乙，乙就看得到甲。
fn sight(area: Area, clear: ref [bool], from: i32, radius: i32) -> [bool] {
    var seen = filled(area.count(), false)
    seen[from] = true
    let eye = area.at(from)
    for side in 0..4 { scan(area, &clear, &seen, eye, side, radius, 1, int2(-1, 1), int2(1, 1)) }
    move seen
}

/// 在一个方向的四分之一圆里一行行往外看。`low`、`high` 是还没被挡住的斜率范围，写成分数 `x / y`。
fn scan(area: Area, clear: ref [bool], seen: inout [bool], eye: Int2, side: i32, radius: i32,
    first: i32, low: Int2, high: Int2) {
    var left = low
    var depth = first
    while depth <= radius {
        // 四舍五入到格子，恰好在中间时只算范围以内的那一格。
        let begin = round_up(depth, left)
        let finish = round_down(depth, high)
        var was_wall = false
        var was_open = false
        for column in begin..finish + 1 {
            let x = eye.x + (if side == 0 { column } else if side == 1 { depth } else if side == 2 { column } else { -depth })
            let y = eye.y + (if side == 0 { -depth } else if side == 1 { column } else if side == 2 { depth } else { column })
            let wall = not area.has(x, y) or not clear[area.index(x, y)]
            // 空地要连它的中心也在范围里才算看到，这样看得到才是相互的。
            let inside = column * left.y >= depth * left.x and column * high.y <= depth * high.x
            let near_enough = column * column + depth * depth <= radius * (radius + 1)
            if area.has(x, y) and near_enough and (wall or inside) { seen[area.index(x, y)] = true }
            if was_wall and not wall { left = int2(2 * column - 1, 2 * depth) }
            if was_open and wall {
                scan(area, &clear, &seen, eye, side, radius, depth + 1, left, int2(2 * column - 1, 2 * depth))
            }
            was_wall = wall
            was_open = not wall
        }
        if not was_open { return }
        depth += 1
    }
}

/// `depth * slope` 取最近的整数，恰好一半时分别往上和往下取。
fn round_up(depth: i32, slope: Int2) -> i32 { half_floor(2 * depth * slope.x + slope.y, 2 * slope.y) }
fn round_down(depth: i32, slope: Int2) -> i32 { -half_floor(-(2 * depth * slope.x) + slope.y, 2 * slope.y) }
fn half_floor(above: i32, below: i32) -> i32 {
    let quotient = above / below
    if above % below < 0 { quotient - 1 } else { quotient }
}
