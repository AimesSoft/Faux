module t : sim; use std.game.*
phase p
struct Out { n: i32 }
var out: Out = default
system s in p {
    var tables: Map<i32, [i32]> = Map()
    tables[1] = [1, 2]
    for v in tables[1] {
        out.n += 1
        tables.remove(1)
    }
}
