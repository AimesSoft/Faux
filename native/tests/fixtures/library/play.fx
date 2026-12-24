// 动作、颜色、画布、名字、状态机和玩具。
module play_test : any
use std.canvas.*
use std.color.*
use std.grid.*
use std.list.*
use std.machine.*
use std.math.*
use std.motion.*
use std.names.*
use std.random.*
use std.text.*
use std.toys.*
use std.vec.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

enum Door { Open, Closed, Locked, Broken }
enum Act { Push, Pull, Lock }

fn check_motion(failed: inout i32) {
    for kind in [Ease.Linear, Ease.Quad, Ease.Cubic, Ease.Sine, Ease.Expo, Ease.Back, Ease.Elastic, Ease.Bounce] {
        check("缓动的两端", ease_in(kind, 0.0) == 0.0 and ease_in(kind, 1.0) == 1.0 and ease_out(kind, 0.0) == 0.0 and ease_out(kind, 1.0) == 1.0, &failed)
        check("缓动出界", ease_in(kind, -3.0) == 0.0 and ease_out(kind, 7.0) == 1.0 and ease_in_out(kind, 9.0) == 1.0, &failed)
        var last = ease_in_out(kind, 0.0)
        for i in 1..101 {
            let now = ease_in_out(kind, fix(i) / 100.0)
            check("缓动不跳", abs(now - last) < 0.2, &failed)
            last = now
        }
        check("缓动的中点", abs(ease_in_out(kind, 0.5) - 0.5) < 0.0001, &failed)
    }
    var slide = tween(10.0, 20.0, 4.0, Ease.Quad)
    check("补间", slide.value() == 10.0 and slide.step(2.0) == 17.5 and not slide.is_done() and slide.step(9.0) == 20.0 and slide.is_done(), &failed)
    check("瞬间的补间", tween(1.0, 2.0, 0.0, Ease.Sine).value() == 2.0, &failed)

    var smooth = spring(0.0, 2.0, 1.0)
    var wobbly = spring(0.0, 2.0, 0.2)
    smooth.target = 1.0
    wobbly.target = 1.0
    var top: fix = 0.0
    var peak: fix = 0.0
    for _ in 0..300 {
        top = max(top, smooth.step(0.016666667))
        peak = max(peak, wobbly.step(0.016666667))
    }
    check("弹簧", top <= 1.0 and peak > 1.2 and abs(smooth.value - 1.0) < 0.001 and abs(wobbly.value - 1.0) < 0.05, &failed)
    var wild = spring(5.0, 50.0, 0.0)
    wild.target = 0.0
    for _ in 0..100 { wild.step(1.0) }
    check("步子再大也稳", abs(wild.value) <= 5.0, &failed)
    let two = chase(chase(8.0, 0.0, 1.0, 0.5), 0.0, 1.0, 0.5)
    check("追赶", chase(8.0, 0.0, 1.0, 1.0) == 4.0 and abs(two - 4.0) < 0.000001 and chase(8.0, 1.0, 0.0, 1.0) == 1.0, &failed)

    var dash = cooldown(3)
    var used = 0
    for _ in 0..10 {
        dash.tick()
        if dash.use_up() { used += 1 }
    }
    check("冷却", used == 4 and not dash.is_ready(), &failed)
    var drum = beat(4)
    var hits = 0
    for _ in 0..12 { if drum.tick() { hits += 1 } }
    check("节拍", hits == 3, &failed)
}

fn check_colors(failed: inout i32) {
    check("色相", hsv(0.0, 1.0, 1.0) == rgb(1.0, 0.0, 0.0) and hsv(1.0 / 3.0, 1.0, 1.0).to_hex() == "#00ff00" and hsv(-1.0 / 3.0, 1.0, 1.0).to_hex() == "#0000ff", &failed)
    for i in 0..30 {
        let color = distinct(i)
        let parts = color.to_hsv()
        check("颜色往返", hsv(parts.h, parts.s, parts.v).to_hex() == color.to_hex(), &failed)
        if let read = hex(color.to_hex()) { check("读写往返", read.pack() == color.pack(), &failed) } else { check("读不回来", false, &failed) }
    }
    check("读颜色", (hex("FF8800") != none) and hex("#ff880") == none and hex("#gg0000") == none, &failed)
    let ramp = [rgb(0.0, 0.0, 0.0), rgb(1.0, 0.0, 0.0), rgb(1.0, 1.0, 1.0)]
    check("渐变", ramp.gradient(0.0) == ramp[0] and ramp.gradient(0.5) == ramp[1] and ramp.gradient(2.0) == ramp[2] and ramp.gradient(0.75) == rgb(1.0, 0.5, 0.5), &failed)
    check("灰", rgb(0.5, 0.5, 0.5).to_hsv().s == 0.0 and rgb(1.0, 1.0, 1.0).brightness() > 0.999, &failed)
}

fn check_drawing(failed: inout i32) {
    var picture = canvas(8, 4)
    picture.frame(0, 0, 6, 4)
    picture.write(2, 1, "hi you")
    picture.dot(-1, 9, "x")
    picture.fill(6, 3, 9, 9, "潮汐")
    check("画布", picture.lines() == ["┌────┐", "│ hi you", "│    │", "└────┘潮潮"], &failed)
    let rising: [fix] = [0.0, 1.0, 2.0, 7.0]
    let flat: [fix] = [3.0, 3.0]
    let empty: [fix] = []
    check("折线", sparkline(&rising) == "▁▂▃█" and sparkline(&flat) == "▁▁" and sparkline(&empty) == "", &failed)
    check("进度", bar(0.4, 5) == "██░░░" and bar(9.0, 3) == "███" and bar(-1.0, 3) == "░░░", &failed)
    check("深浅", shade(0.0) == " " and shade(1.0) == "@" and one_of("", 0.5) == "", &failed)
    let rows = [["名字", "hp"], ["a", "潮汐"]]
    check("表格", table(&rows) == ["名字 │ hp  ", "─────┼─────", "a    │ 潮汐"], &failed)
}

fn check_toys(failed: inout i32) {
    let area = Area { w: 6, h: 6 }
    var cells = filled(36, false)
    // 滑翔机走四步，形状不变，往右下挪一格；地图首尾相接，所以走二十四步回到原处。
    for i in [1, 8, 12, 13, 14] { cells[i] = true }
    let first = cells.clone()
    for i in 0..24 {
        if i == 4 { check("滑翔机", cells[8] and cells[15] and cells.count(fn(alive: bool) { alive }) == 5, &failed) }
        cells = life(area, &cells)
    }
    check("滑翔机绕一圈", cells == first, &failed)
    let row = [false, false, false, true, false, false, false]
    check("九十号", rule_step(90, &row) == [false, false, true, false, true, false, false], &failed)

    check("生长", grow("A", [("A", "AB"), ("B", "A")], 5) == "ABAABABAABAAB" and grow("x", [], 9) == "x", &failed)
    let square = turtle("F-F-F-F", 0.25)
    if square.len() == 4 {
        let (_, end_at) = square[3]
        check("海龟回到原处", end_at.length() < 0.000001, &failed)
    } else { check("海龟的线", false, &failed) }
    check("海龟分叉", turtle("F[+F]f-F]]", 0.25).len() == 3, &failed)

    var r = rng(5)
    let style = dwarven()
    let many = style.many(&r, 12)
    check("名字", many.len() == 12 and many.unique().len() == 12, &failed)
    let lonely = NameStyle { starts: ["A"], middles: [], ends: ["b"] }
    check("凑不够的名字", lonely.many(&r, 5) == ["Ab"], &failed)
    let voice = learn(["aba", "abc"])
    for _ in 0..20 {
        let word = voice.make(&r, 5)
        check("学来的名字 " + word, word.starts_with("ab") and word.len() <= 5, &failed)
    }

    let rules = [(Door.Closed, Act.Push, Door.Open), (Door.Open, Act.Pull, Door.Closed), (Door.Closed, Act.Lock, Door.Locked)]
    check("状态机", rules.after(Door.Closed, Act.Push) == Door.Open and rules.after(Door.Locked, Act.Push) == Door.Locked, &failed)
    let places = rules.reachable(Door.Open)
    check("到得了的状态", places == [Door.Open, Door.Closed, Door.Locked] and not places.contains(Door.Broken), &failed)
}

fn main() {
    var failed = 0
    check_motion(&failed)
    check_colors(&failed)
    check_drawing(&failed)
    check_toys(&failed)
    if failed == 0 { print("全部通过") }
}
