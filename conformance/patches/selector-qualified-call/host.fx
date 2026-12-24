module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn max(a: i32, b: i32) -> i32 { if a > b { a } else { b } }
fn damage() -> i32 {
    if true {
        max(1, 2)
        t.max(1, 3)
    } else { 0 }
}
system s in p { out.n = damage() }
