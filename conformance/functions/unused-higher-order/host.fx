module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
// 没有人调用它，程序里也没有这种签名的函数值；它后面的代码不影响装载。
fn fold(from: i32, step: fn(i32, i32) -> i32) -> i32 {
    var total = from
    for i in 0..4 {
        if i > 1 { total = step(total, i) }
        total += 1
    }
    if total > 9 { return step(total, 0) }
    let last = if total > 5 { step(total, 1) } else { 3 }
    last + 1
}
system s in p { out.n += 2 }
