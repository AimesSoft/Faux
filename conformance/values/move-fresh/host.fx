module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn three() -> [i32] { [1, 2, 3] }
fn total(xs: own [i32]) -> i32 { var sum = 0; for x in xs { sum += x }; sum }
system s in p { out.n = total(move three()) }
