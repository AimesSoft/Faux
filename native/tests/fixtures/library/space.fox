// 格子、寻路、视野、数据结构、造地方。
module space_test : any
use std.collections.*
use std.grid.*
use std.hash.*
use std.list.*
use std.math.*
use std.path.*
use std.random.*
use std.vec.*
use std.worldgen.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

/// 路是连着的，全都能走，花费和 `flood` 算的步数一样，也就是最短。
fn check_paths(failed: inout i32) {
    let area = Area { w: 17, h: 11 }
    for seed in 0..6 {
        var open: [bool] = []
        for i in 0..area.count() { open.push(hash(seed, i) % 10 < 7) }
        open[0] = true
        let steps = flood(area, &open, 0)
        let labels = regions(area, &open)
        let cost = open.map(fn(free: bool) { if free { 1 } else { 0 } })
        for goal in [5, 60, 100, 186] {
            let way = find_path(area, &cost, 0, goal)
            check("连通的说法一致", (steps[goal] >= 0) == (way.len() > 0) and (steps[goal] >= 0) == (open[goal] and labels[goal] == labels[0]), &failed)
            check("最短", way.len() == 0 or way.len() - 1 == steps[goal] and way[0] == 0 and (way.last() ?? -1) == goal, &failed)
            for i in 1..way.len() { check("一步一格", open[way[i]] and area.at(way[i]).steps(area.at(way[i - 1])) == 1, &failed) }
            if steps[goal] > 0 { check("往回走", steps[downhill(area, &steps, goal)] == steps[goal] - 1, &failed) }
        }
    }
    // 沼泽要花五倍的力气，绕开更省。
    let field = Area { w: 5, h: 3 }
    let swamp = [1, 1, 1, 1, 1, 1, 5, 5, 5, 1, 1, 1, 1, 1, 1]
    let around = find_path(field, &swamp, 5, 9)
    check("绕开沼泽", around.len() == 7 and not around.contains(6), &failed)
}

/// 看得到是相互的，墙后面看不到，空旷处看得到半径以内的全部。
fn check_sight(failed: inout i32) {
    let area = Area { w: 21, h: 15 }
    var clear: [bool] = []
    for i in 0..area.count() { clear.push(hash(77, i) % 5 != 0) }
    for from in [40, 157, 250] {
        clear[from] = true
        let seen = sight(area, &clear, from, 9)
        for to in 0..area.count() {
            if to % 3 == 0 and clear[to] and seen[to] { check("相互看见", sight(area, &clear, to, 9)[from], &failed) }
        }
    }
    let plain = filled(area.count(), true)
    let all = sight(area, &plain, area.index(10, 7), 6)
    for i in 0..area.count() {
        let off = area.at(i).minus(int2(10, 7))
        check("空旷处", all[i] == (off.x * off.x + off.y * off.y <= 42), &failed)
    }
    var walled = plain.clone()
    walled[area.index(12, 7)] = false
    let behind = sight(area, &walled, area.index(10, 7), 6)
    check("墙", behind[area.index(12, 7)] and not behind[area.index(13, 7)] and not behind[area.index(16, 7)], &failed)
}

fn check_structures(failed: inout i32) {
    var heap: [(i32, i32)] = []
    var plain: [i32] = []
    for i in 0..200 {
        let value = i32(hash(3, i) % 50)
        heap.heap_push(value, i)
        plain.push(value)
        if i % 3 == 0 {
            if let (least, _) = heap.heap_pop() {
                plain.sort()
                check("堆", plain.remove_at(0) == least, &failed)
            }
        }
    }
    plain.sort()
    for wanted in plain { if let (least, _) = heap.heap_pop() { check("堆排空", least == wanted, &failed) } }
    check("空堆", heap.len() == 0 and heap.heap_pop() == none, &failed)

    // 和普通数组比：随便推拉几百次，内容总是一样。
    var ring_at = ring(4)
    var slots = filled(4, 0)
    var model: [i32] = []
    for i in 0..400 {
        let action = hash(8, i) % 5
        if action < 2 {
            slots[ring_at.push_back()] = i
            model.push(i)
            if model.len() > 4 { model.remove_at(0) }
        } else if action == 2 {
            slots[ring_at.push_front()] = i
            model.insert_at(0, i)
            if model.len() > 4 { model.pop() }
        } else if action == 3 {
            let slot = ring_at.pop_front()
            check("空环", (slot != none) == (model.len() > 0), &failed)
            if let at = slot { check("环头", model.remove_at(0) == slots[at], &failed) }
        } else if let at = ring_at.pop_back() {
            check("环尾", (model.pop() ?? -1) == slots[at], &failed)
        }
        check("环", ring_at.count == model.len() and ring_at.is_full() == (model.len() == 4), &failed)
        for j in 0..model.len() { check("环里的次序", slots[ring_at.slot(j)] == model[j], &failed) }
    }

    var sets = groups(10)
    check("合并", sets.join(1, 2) and sets.join(3, 4) and sets.join(2, 3) and not sets.join(1, 4), &failed)
    check("分组", sets.same(1, 4) and not sets.same(0, 1) and sets.count == 7 and sets.size_of(3) == 4, &failed)
}

fn check_places(failed: inout i32) {
    let area = Area { w: 31, h: 21 }
    let walls = maze(4, area)
    let labels = regions(area, &walls)
    // 没有圈的连通图：边数正好比格子少一。
    var rooms = 0
    var doors = 0
    for i in 0..area.count() {
        if not walls[i] { continue }
        check("迷宫连通", labels[i] == 0, &failed)
        let at = area.at(i)
        if at.x % 2 == 1 and at.y % 2 == 1 { rooms += 1 } else { doors += 1 }
    }
    check("迷宫没有圈", rooms == 150 and doors == rooms - 1, &failed)

    let rough = cave(3, area, 0.45)
    let open = keep_largest(area, &rough)
    let pieces = regions(area, &open)
    check("洞穴", open.any(fn(free: bool) { free }) and pieces.all(fn(label: i32) { label <= 0 }), &failed)
    for i in 0..area.count() {
        let at = area.at(i)
        if at.x == 0 or at.y == 0 or at.x == 30 or at.y == 20 { check("洞穴的边", not open[i], &failed) }
    }

    let trees = scatter(6, 20.0, 12.0, 1.5)
    check("撒得够密", trees.len() > 70 and trees.len() < 140, &failed)
    for i in 0..trees.len() {
        for j in 0..i { check("隔得够开", trees[i].distance(trees[j]) >= 1.5, &failed) }
        check("没出界", trees[i].x >= 0.0 and trees[i].x < 20.0 and trees[i].y >= 0.0 and trees[i].y < 12.0, &failed)
    }
    let heights = island(1, area)
    check("岛的四角是海", heights[0] < 0.0 and heights[area.count() - 1] < 0.0 and heights[area.index(15, 10)] > 0.0, &failed)
}

fn main() {
    var failed = 0
    let area = Area { w: 7, h: 5 }
    for i in 0..area.count() {
        let at = area.at(i)
        check("下标往返", area.has(at.x, at.y) and area.index(at.x, at.y) == i, &failed)
    }
    let around = eight_ways()
    check("邻居", area.near(0, &around) == [1, 8, 7] and area.near(8, &around).len() == 8 and not area.has(7, 0) and not area.has(0, -1), &failed)
    for to in [int2(5, 2), int2(-3, 7), int2(0, -4), int2(-6, -6), int2(0, 0)] {
        let cells = line(int2(0, 0), to)
        check("直线", cells.len() == int2(0, 0).king_steps(to) + 1 and cells[0] == int2(0, 0) and cells[cells.len() - 1] == to, &failed)
        for i in 1..cells.len() { check("直线不断", cells[i].king_steps(cells[i - 1]) == 1, &failed) }
    }
    check_paths(&failed)
    check_sight(&failed)
    check_structures(&failed)
    check_places(&failed)
    if failed == 0 { print("全部通过") }
}
