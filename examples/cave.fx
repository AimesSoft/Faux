// 挖一个洞穴，找出离入口最远的角落，把去那里的路标出来。
//
//     fauxc run examples/cave.fx --call cave.main --frames 0
module cave : any
use std.canvas.*
use std.grid.*
use std.list.*
use std.path.*
use std.worldgen.*

fn main() {
    let area = Area { w: 72, h: 22 }
    let rough = cave(2026, area, 0.45)
    let open = keep_largest(area, &rough)
    guard let door = open.find(fn(free: bool) { free }) else { return }

    let steps = flood(area, &open, door)
    guard let treasure = steps.best(fn(count: i32) { count }) else { return }
    let cost = open.map(fn(free: bool) { if free { 1 } else { 0 } })
    let way = find_path(area, &cost, door, treasure)

    var picture = canvas(area.w, area.h)
    for i in 0..area.count() {
        let at = area.at(i)
        if not open[i] { picture.dot(at.x, at.y, "#") }
    }
    for i in way {
        let at = area.at(i)
        picture.dot(at.x, at.y, "·")
    }
    let entrance = area.at(door)
    let goal = area.at(treasure)
    picture.dot(entrance.x, entrance.y, "@")
    picture.dot(goal.x, goal.y, "$")
    picture.show()
    print("空地 " + format(open.count(fn(free: bool) { free })) + " 格，从 @ 到 $ 走 " + format(way.len() - 1) + " 步")
}
