module source_project : sim
use std.program.*

var ticket: i64 = 0
var report: Text = ""

fn status() -> Text { read_property(adoption_result(ticket), "/status") }
fn target() -> Text { read_property(report, "/target") }

// 对只有一个乘法表达式的函数，保留左侧和其余语法，只改右侧整数字面量。
fn edit(id: Text, factor: Text) -> Text {
    let body = read_property(inspect_definition(id), "/editableBody")
    let product = read_property(body, "/block/stmts/0/kind/Expr/kind/Binary")
    if read_property(product, "/op") != "Mul" { return "ExpectedProduct" }
    let path = "/block/stmts/0/kind/Expr/kind/Binary/right/kind/Int"
    let revised = replace_property(body, path, quote_text(factor))
    let change = revise_definition(id, revised)
    if read_property(change, "/base") != current_program() { return change }
    report = analyze_change(change)
    ticket = request_adoption(change)
    status()
}

// 用于试验工作失败时的回滚。只有申请已经提交到当前工作才继续。
fn try_edit(id: Text, factor: Text, divisor: i32) -> i32 {
    if edit(id, factor) != "Pending" { return 0 }
    1 / divisor
}
