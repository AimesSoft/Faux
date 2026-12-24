// 三株从几个字母长出来的植物，和一片三角形。
//
//     fauxc run examples/garden.fx --call garden.main --frames 0
module garden : any
use std.canvas.*
use std.text.*
use std.grid.*
use std.math.*
use std.toys.*
use std.vec.*

fn main() {
    var picture = canvas(76, 26)
    plant(&picture, 14, "X", [("X", "F[+X][-X]FX"), ("F", "FF")], 4, 0.07, 0.68)
    plant(&picture, 38, "X", [("X", "F[-X]F[+X]-X"), ("F", "FF")], 4, 0.056, 0.55)
    plant(&picture, 62, "F", [("F", "F[+F]F[-F]F")], 3, 0.07, 0.85)
    picture.fill(0, 25, 76, 1, "▔")
    picture.show()

    var row: [bool] = []
    for i in 0..63 { row.push(i == 31) }
    for _ in 0..16 {
        var cells: [i32] = []
        for alive in row { cells.push(if alive { 9650 } else { 32 }) }
        print("       " + text_from_codes(cells))
        row = rule_step(90, &row)
    }
}

/// 在底边的 `x` 处种一株，`size` 是一步画多长。
fn plant(picture: inout Canvas, x: i32, seed: Text, rules: [(Text, Text)], rounds: i32, turn: fix, size: fix) {
    let strokes = turtle(grow(seed, rules, rounds), turn)
    for stroke in strokes {
        let (from, to) = stroke
        picture.line(spot(x, from, size), spot(x, to, size), if to.x > from.x + 0.2 { "/" } else if to.x < from.x - 0.2 { "\\" } else { "|" })
    }
}

fn spot(x: i32, at: Vec2, size: fix) -> Int2 {
    int2(x + cell_of(round(at.x * size * 1.6)), 24 - cell_of(round(at.y * size)))
}
