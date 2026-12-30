module example : sim; use std.game.*
phase p
struct ResultState { n: i32 }; var result: ResultState = default
fn add(a: i32
       b: i32) -> i32 { a + b }
system tick in p { result.n = add(2, 3) }
