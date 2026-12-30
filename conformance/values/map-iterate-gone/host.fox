module t : sim; use std.game.*
phase p

struct Out { keys: [Text] }
var out: Out = default
system s in p {
    var tables: Map<i32, OrderedMap<Text, i32>> = Map()
    tables[1] = OrderedMap()
    tables[1]["a"] = 1
    for (k, v) in tables[1] {
        out.keys.push(k)
        tables.remove(1)
    }
}
