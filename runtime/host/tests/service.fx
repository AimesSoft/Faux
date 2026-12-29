module service : sim
var total: i32 = 0
extern fn bonus(n: i32) -> i32
fn step(n: i32) -> i32 { total += n; total }
fn external() -> i32 { total += 1; total += bonus(total); total }
fn delivered(bytes: [i32], error: Text) -> i32 {
    if error != "" { return -1 }
    for value in bytes { total += value }
    total
}
