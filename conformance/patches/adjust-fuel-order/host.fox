module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn amount() -> i32 { 2 }
system s in p {
    for _ in 0..1666667 { out.n = amount() }
}
