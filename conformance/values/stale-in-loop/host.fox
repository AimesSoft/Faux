module t : sim
use std.game.*
struct Box { m: Map<Text, i32>, s: Set<i32>, o: OrderedMap<i32, i32>, a: [i32], f: [i32; 2], q: i32? }
struct World { list: [Box] }
struct Out { n: i32 }
var w: World = default
var out: Out = default
phase logic
fn fill() {
    w.list.clear()
    w.list.push(Box { m: Map(), s: Set(), o: OrderedMap(), a: [1], f: [1, 2], q: 3 })
}
fn drop() -> i32 {
    w.list.clear()
    return 0
}
system s in logic {
    fill()
    alias b = w.list[0].s
    for i in 0..3 {
        if b.has(1) { out.n = 1 }
        if i == 1 { drop() }
    }
}
