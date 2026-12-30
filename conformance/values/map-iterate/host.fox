module t : sim; use std.game.*
phase p

struct Out { order: [Text], numbers: OrderedMap<i32, i32>, names: OrderedMap<Text, [i32]>, count: i32, tail: [i32] }
var out: Out = default
system s in p {
    for n in 0..5 { out.numbers[10 - n * 3] = n }
    for (k, v) in out.numbers {
        v += k * 100
        if k == 1 { out.numbers[2] = 7; out.numbers[-90] = 8 }
        out.count += 1
    }
    out.names["pear"] = [1]; out.names["fig"] = [2, 3]; out.names["apple"] = []
    for (name, items) in out.names {
        if name == "apple" { continue }
        items.push(9)
        out.order.push(name)
    }
    for (_, items) in out.names { for x in items { out.tail.push(x) } }
    for (name, _) in out.names { if name == "fig" { break }; out.order.push(name) }
}
