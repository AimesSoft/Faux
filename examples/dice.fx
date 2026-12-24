// 掷很多次骰子，看看每种点数有多常见。
//
//     fauxc run examples/dice.fx --call dice.main --frames 0
module dice : any
use std.canvas.*
use std.list.*
use std.random.*
use std.stats.*
use std.text.*

fn main() {
    var r = rng(20)
    for text in ["1d20", "3d6", "4d6k3", "2d8+4"] {
        guard let kind = dice(text) else { continue }
        var counts = filled(kind.highest() - kind.lowest() + 1, 0)
        var seen = tally()
        for _ in 0..2000 {
            let total = r.roll(kind)
            counts[total - kind.lowest()] += 1
            seen.add(fix(total))
        }
        let shape = counts.map(fn(count: i32) { fix(count) })
        print(text.pad_right(6) + format(kind.lowest()).pad_left(3) + " " + sparkline(&shape) + " " + format(kind.highest())
            + "   平均 " + format(seen.mean, 2) + "，标准差 " + format(seen.deviation(), 2))
    }

    var colors = bag([4, 2, 1])
    var drawn: [Text] = []
    for _ in 0..21 { if let kind = colors.draw(&r) { drawn.push(["红", "绿", "金"][kind]) } }
    print("袋子里四红两绿一金，抽三轮：" + drawn.join(""))
}
