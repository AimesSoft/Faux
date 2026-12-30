module meter : sim
use std.program.*

var ticket:i64 = 0
var total:i32 = 0

fn record(delta:i32) { total += delta }
fn status()->Text { read_property(adoption_result(ticket), "/status") }

fn revise(edits:Text, migration:Text, last:i32)->i32 {
    let change = build_change(edits)
    ticket = request_migration(change, migration)
    // 本次工作仍用旧单位。提交时，迁移要包括最后一笔增量。
    record(last)
    total
}
