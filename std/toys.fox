// 玩具箱：规则很简单，结果很热闹。
module std.toys : any
use std.grid.*
use std.vec.*
use std.text.*
use std.math.*

// ---- 生命游戏 ----

/// 下一代。活的周围有两三个活的就继续活，死的周围正好三个就活过来。地图的左右、上下是接起来的。
fn life(area: Area, cells: ref [bool]) -> [bool] {
    var out: [bool] = []
    for y in 0..area.h {
        for x in 0..area.w {
            var around = 0
            for dy in -1..2 {
                for dx in -1..2 {
                    if (dx != 0 or dy != 0) and cells[area.index(wrap(x + dx, area.w), wrap(y + dy, area.h))] { around += 1 }
                }
            }
            out.push(lives_on(cells[area.index(x, y)], around))
        }
    }
    move out
}

/// 生死的规矩。给它打补丁就是另一种宇宙。
fn lives_on(alive: bool, around: i32) -> bool { around == 3 or alive and around == 2 }

/// 一维的细胞自动机。`rule` 是 0 到 255 的编号：30 号像随机，90 号画出三角形套三角形，110 号能算任何东西。
fn rule_step(rule: i32, cells: ref [bool]) -> [bool] {
    var out: [bool] = []
    let count = cells.len()
    for i in 0..count {
        let left = if cells[wrap(i - 1, count)] { 4 } else { 0 }
        let middle = if cells[i] { 2 } else { 0 }
        let right = if cells[wrap(i + 1, count)] { 1 } else { 0 }
        out.push((rule >> (left + middle + right)) % 2 == 1)
    }
    move out
}

// ---- 会长的文字 ----

/// 每一轮把每个字符按规则换掉，没有规则的不变。`grow("A", [("A", "AB"), ("B", "A")], 5)` 长出斐波那契数列的长度。
/// 长得很快，轮数别太多。
fn grow(seed: Text, rules: [(Text, Text)], rounds: i32) -> Text {
    var now = seed.codes()
    for _ in 0..rounds {
        var next: [i32] = []
        for code in now {
            let grown = grow_one(code, rules)
            for piece in grown { next.push(piece) }
        }
        now = move next
    }
    text_from_codes(now)
}

fn grow_one(code: i32, rules: [(Text, Text)]) -> [i32] {
    for rule in rules {
        let (from, to) = rule
        if let first = from.codes().first(), first == code { return to.codes() }
    }
    [code]
}

/// 一只听话的海龟照着文字走，返回画过的每条线段。`F` 往前走 1 并画线，`f` 只走不画，
/// `+` 和 `-` 左转右转 `turn` 圈，`[` 记住现在的位置，`]` 回到上次记住的地方。别的字符不理会。
fn turtle(program: Text, turn: fix) -> [(Vec2, Vec2)] {
    var at = vec2(0.0, 0.0)
    var heading: fix = 0.25
    var saved: [(Vec2, fix)] = []
    var lines: [(Vec2, Vec2)] = []
    let codes = program.codes()
    for code in codes {
        if code == 70 or code == 102 {
            let to = at.plus(vec2(1.0, 0.0).rotated(heading))
            if code == 70 { lines.push((at, to)) }
            at = to
        } else if code == 43 {
            heading += turn
        } else if code == 45 {
            heading -= turn
        } else if code == 91 {
            saved.push((at, heading))
        } else if code == 93 {
            if let (place, way) = saved.pop() {
                at = place
                heading = way
            }
        }
    }
    move lines
}
