// 站在方块世界里往外看：每个字符朝外射出一条视线，看它先碰到哪个方块。
//
//     fauxc run examples/lookout.fx --call lookout.main --frames 0
module lookout : any
use std.canvas.*
use std.text.*
use std.math.*
use std.grid.*
use std.noise.*
use std.vec.*
use std.voxel.*

const far: fix = 45.0

/// 前方地面的高度，每根柱子算一次。人站在角上，视线走不出这一片。
fn ground(area: Area) -> [fix] {
    var heights: [fix] = []
    for i in 0..area.count() {
        let at = area.at(i)
        heights.push(fractal2(5, fix(at.x) * 0.07, fix(at.y) * 0.07, 3) * 14.0 + 6.0)
    }
    move heights
}

/// 山丘上有洞，也有悬空的石头，都在地面上下六格以内。
fn is_solid(area: Area, heights: ref [fix], at: Int3) -> bool {
    let above = fix(at.y) - heights[area.index(at.x, at.z)]
    if abs(above) > 6.0 { return above < 0.0 }
    above < gradient3(6, fix(at.x) * 0.14, fix(at.y) * 0.14, fix(at.z) * 0.14) * 6.0
}

fn main() {
    let area = Area { w: 48, h: 48 }
    let heights = ground(area)
    let eye = vec3(0.5, 17.5, 0.5)
    for row in 0..15 {
        var line: [i32] = []
        for column in 0..72 {
            let look = facing((fix(column) - 36.0) * 0.0028 + 0.12, (1.0 - fix(row)) * 0.0056)
            line.push(ink(seen_from(area, &heights, eye, look)))
        }
        print(text_from_codes(line))
    }
}

fn seen_from(area: Area, heights: ref [fix], eye: Vec3, look: Vec3) -> Text {
    var r = ray(eye, look)
    while r.distance < far {
        if is_solid(area, &heights, r.block) {
            // 顶面最亮，两种侧面深浅不同，越远越淡。
            let light: fix = if r.face.y != 0 { 0.35 } else if r.face.x != 0 { 0.95 } else { 0.7 }
            return shade(light * (1.0 - r.distance / 60.0) + 0.05)
        }
        r.advance()
    }
    " "
}
