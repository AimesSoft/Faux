// 用噪声造一座岛，再在陆地上匀称地种树。
//
//     fauxc run examples/island.fx --call island.main --frames 0
module island : any
use std.canvas.*
use std.grid.*
use std.vec.*
use std.worldgen.*

fn main() {
    let area = Area { w: 72, h: 24 }
    let heights = island(8, area)
    var picture = canvas(area.w, area.h)
    for i in 0..area.count() {
        let at = area.at(i)
        picture.dot(at.x, at.y, look(heights[i]))
    }
    var trees = 0
    let spots = scatter(8, 72.0, 24.0, 3.0)
    for spot in spots {
        let at = spot.cell()
        let height = heights[area.index(at.x, at.y)]
        if height > 0.12 and height < 0.45 {
            picture.dot(at.x, at.y, "♣")
            trees += 1
        }
    }
    picture.show()
    print("种了 " + format(trees) + " 棵树")
}

fn look(height: fix) -> Text {
    if height < -0.25 { " " } else if height < 0.0 { "~" } else if height < 0.08 { "." }
    else { one_of(",,;;nnn^^A", height) }
}
