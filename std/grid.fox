// 平面格子。地图的内容是普通的数组，一行接一行存；`Area` 只管宽和高，负责在下标和坐标之间换算。
//
//     let area = Area { w: 80, h: 25 }
//     var walls = filled(area.count(), false)
//     walls[area.index(3, 4)] = true
module std.grid : any
use std.vec.*

struct Area { w: i32, h: i32 }

/// 共有几格。
fn Area.count(self: Area) -> i32 { self.w * self.h }

fn Area.has(self: Area, x: i32, y: i32) -> bool { x >= 0 and y >= 0 and x < self.w and y < self.h }

/// `(x, y)` 的下标。不检查有没有出界，出界的坐标会算到别的行去。
fn Area.index(self: Area, x: i32, y: i32) -> i32 { y * self.w + x }

/// 下标对应的坐标。
fn Area.at(self: Area, index: i32) -> Int2 { int2(index % self.w, index / self.w) }

/// 上下左右四个方向，顺时针。
fn four_ways() -> [Int2] { [int2(0, -1), int2(1, 0), int2(0, 1), int2(-1, 0)] }

/// 加上斜的共八个方向，从正上方开始顺时针。
fn eight_ways() -> [Int2] {
    [int2(0, -1), int2(1, -1), int2(1, 0), int2(1, 1), int2(0, 1), int2(-1, 1), int2(-1, 0), int2(-1, -1)]
}

/// `index` 往 `ways` 各走一步能到的格子的下标，走出界的不算。
fn Area.near(self: Area, index: i32, ways: ref [Int2]) -> [i32] {
    let x = index % self.w
    let y = index / self.w
    var out: [i32] = []
    for way in ways { if self.has(x + way.x, y + way.y) { out.push(self.index(x + way.x, y + way.y)) } }
    move out
}

/// 从 `from` 到 `to` 的一条直线经过的格子，两端都算。相邻两格可能是斜着挨着的。
fn line(from: Int2, to: Int2) -> [Int2] {
    let wide = abs(to.x - from.x)
    let tall = abs(to.y - from.y)
    let step_x = if to.x > from.x { 1 } else { -1 }
    let step_y = if to.y > from.y { 1 } else { -1 }
    let steps = max(wide, tall)
    var x = from.x
    var y = from.y
    // 走一步长边，短边攒够半格才动。
    var saved = steps / 2
    var out = [from]
    for _ in 0..steps {
        if wide >= tall {
            x += step_x
            saved -= tall
            if saved < 0 {
                saved += wide
                y += step_y
            }
        } else {
            y += step_y
            saved -= wide
            if saved < 0 {
                saved += tall
                x += step_x
            }
        }
        out.push(int2(x, y))
    }
    move out
}
