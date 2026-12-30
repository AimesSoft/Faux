module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
system s in p {
    var items = [1, 2]
    alias prefix = items[0]
    alias old = items[1]
    items.pop()
    items.push(3)
    out.n = prefix + old
}
