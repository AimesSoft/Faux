// 造地方：洞穴、迷宫、岛屿，以及把东西匀称地撒开。都由种子决定，同一个种子造出同一个地方。
module std.worldgen : any
use std.grid.*
use std.list.*
use std.math.*
use std.noise.*
use std.path.*
use std.random.*
use std.vec.*

/// 细胞自动机的洞穴，`true` 是空地。先随机撒石头，再让每一格随大流几遍，碎石就聚成了洞壁。
/// `rock` 是一开始石头的比例，0.45 左右最像洞穴；边界总是石头。
fn cave(seed: i32, area: Area, rock: fix) -> [bool] {
    var r = rng(seed)
    var open: [bool] = []
    for i in 0..area.count() {
        let at = area.at(i)
        let edge = at.x == 0 or at.y == 0 or at.x == area.w - 1 or at.y == area.h - 1
        open.push(not r.chance(rock) and not edge)
    }
    for _ in 0..5 { open = smooth_cave(area, &open) }
    move open
}

/// 周围八格连同自己，石头占到五格以上的变成石头，否则变成空地。给它打补丁就能换一种洞穴。
fn smooth_cave(area: Area, open: ref [bool]) -> [bool] {
    var out: [bool] = []
    for i in 0..area.count() {
        var space = 0
        let x = i % area.w
        let y = i / area.w
        for dy in -1..2 {
            for dx in -1..2 {
                if area.has(x + dx, y + dy) and open[area.index(x + dx, y + dy)] { space += 1 }
            }
        }
        out.push(space >= 5)
    }
    move out
}

/// 只留下最大的一片空地，别的填死，保证哪里都走得到。
fn keep_largest(area: Area, open: ref [bool]) -> [bool] {
    let labels = regions(area, &open)
    var sizes: [i32] = []
    for label in labels {
        while sizes.len() <= label { sizes.push(0) }
        if label >= 0 { sizes[label] += 1 }
    }
    guard let best = sizes.best(fn(size: i32) { size }) else { return open.clone() }
    labels.map(fn(label: i32) { label == best })
}

/// 迷宫，`true` 是路。任意两处之间恰好有一条路。`area` 的宽和高应当是奇数，路在奇数行列上。
fn maze(seed: i32, area: Area) -> [bool] {
    var r = rng(seed)
    var open = filled(area.count(), false)
    if area.w < 3 or area.h < 3 { return move open }
    var stack = [int2(1, 1)]
    open[area.index(1, 1)] = true
    // 从一处挖起，随便挑一个没去过的方向挖两格，走到死路就退回来。
    while let here = stack.last() {
        var ways = four_ways()
        ways.shuffle(&r)
        var dug = false
        for way in ways {
            let to = here.plus(way.times(2))
            if dug or not area.has(to.x, to.y) or to.x == area.w - 1 or to.y == area.h - 1 { continue }
            if open[area.index(to.x, to.y)] { continue }
            open[area.index(here.x + way.x, here.y + way.y)] = true
            open[area.index(to.x, to.y)] = true
            stack.push(to)
            dug = true
        }
        if not dug { stack.pop() }
    }
    move open
}

/// 把点匀称地撒在 `width` 乘 `height` 的地上，两两至少隔 `gap`，又几乎没有还能再放的空当。
/// 种树、放石头、摆村庄用它，比纯随机自然得多。
fn scatter(seed: i32, width: fix, height: fix, gap: fix) -> [Vec2] {
    var r = rng(seed)
    // 格子的边长取到每格最多放得下一个点，检查远近时只看附近几格。
    let cell = gap * 0.70710678
    let area = Area { w: cell_of(width / cell) + 1, h: cell_of(height / cell) + 1 }
    var taken = filled(area.count(), -1)
    var points: [Vec2] = []
    var active: [i32] = []
    place_point(area, &taken, &points, &active, cell, vec2(r.within(0.0, width), r.within(0.0, height)))
    while active.len() > 0 {
        let pick = r.below(active.len())
        let from = points[active[pick]]
        var placed = false
        for _ in 0..24 {
            let reach = gap * (1.0 + r.unit())
            let to = from.plus(vec2(reach, 0.0).rotated(r.unit()))
            if to.x < 0.0 or to.y < 0.0 or to.x >= width or to.y >= height { continue }
            if has_room(area, &taken, &points, cell, gap, to) {
                place_point(area, &taken, &points, &active, cell, to)
                placed = true
                break
            }
        }
        if not placed { active.swap_remove(pick) }
    }
    move points
}

fn place_point(area: Area, taken: inout [i32], points: inout [Vec2], active: inout [i32], cell: fix, at: Vec2) {
    let slot = at.times(1.0 / cell).cell()
    taken[area.index(min(slot.x, area.w - 1), min(slot.y, area.h - 1))] = points.len()
    active.push(points.len())
    points.push(at)
}

fn has_room(area: Area, taken: ref [i32], points: ref [Vec2], cell: fix, gap: fix, at: Vec2) -> bool {
    let slot = at.times(1.0 / cell).cell()
    for y in max(slot.y - 2, 0)..min(slot.y + 3, area.h) {
        for x in max(slot.x - 2, 0)..min(slot.x + 3, area.w) {
            let other = taken[area.index(x, y)]
            if other >= 0 and points[other].distance(at) < gap { return false }
        }
    }
    true
}

/// 岛屿的高度，在 `[-1, 1]` 里，0 是海面：中间高，四周慢慢沉进海里，海岸由噪声弄得弯弯曲曲。
fn island(seed: i32, area: Area) -> [fix] {
    var heights: [fix] = []
    let size = fix(min(area.w, area.h))
    for i in 0..area.count() {
        let at = area.at(i).center()
        // 离中心多远，从 0 到四边的 1。
        let far = max(abs(at.x / fix(area.w) - 0.5), abs(at.y / fix(area.h) - 0.5)) * 2.0
        let bumps = fractal2(seed, at.x / size * 4.0, at.y / size * 4.0, 5)
        heights.push(clamp(0.45 + bumps * 1.2 - far * far * 1.25, -1.0, 1.0))
    }
    move heights
}
