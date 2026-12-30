module t : sim; use std.game.*
phase p
struct Out { keys: [Text], n: i32 }
var out: Out = default
fn fill(m: inout OrderedMap<Text, i32>) { m["a"] = 1; m["b"] = 2; m["c"] = 3 }
system s in p {
    var m: OrderedMap<Text, i32> = OrderedMap()
    fill(&m)
    for (k, v) in m {
        out.keys.push(k)
        if k == "a" { m.remove("b") }
        if k == "b" { m["b"] = 9; v += 1 }
    }
}
