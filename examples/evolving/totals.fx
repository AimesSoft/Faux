// 第一版只记累计值。输入流可以分批送达，原始序列不在持久根里。
module stream : sim
use std.list.*

var total: i64 = 0

fn ingest(n: i32) -> i64 {
    total += i64(n)
    total
}
