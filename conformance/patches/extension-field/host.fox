module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
struct Item { n:i32 }
fn value(x:Item) -> i32 { x.n }
system s in p {
let item = Item { n:2 }; out.n = value(item)
}
