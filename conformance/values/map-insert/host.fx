module t : sim; use std.game.*
phase p
struct OutState { items: Map<i32, i32>, ordered: OrderedMap<i32, i32>, n: i32, hit: bool, duplicate: bool }; var out: OutState = default
system s in p {
    out.hit = out.items.insert(1, 6)
    alias item = out.items[1]
    out.duplicate = out.items.insert(1, 9)
    let first = out.ordered.insert(1, 4)
    let second = out.ordered.insert(1, 9)
    out.n = if first and not second { item + out.ordered[1] } else { 0 }
}
