// 从当前发布物中取出草案，检查原来的附加值可以移到哪一次调用。
module editor : sim
use rule.*
use std.program.*

patch draft when false on service.decode {
    around(message) {
        if message == "two" { #two weight(1) }
        else if message == "four" { #four weight(2) }
        else { next(message) }
    }
}

fn body() -> Text {
    read_property(inspect_definition("editor::draft"), "/editableBody")
}

fn review() -> Text { revise_definition("rule::double", body()) }

var ticket: i64 = 0
fn status() -> Text { read_property(adoption_result(ticket), "/status") }

// 位置由查看报告的人选取。报告对应的版本已变就要求重新查看。
fn choose(version: Text, pointer: Text) -> Text {
    if version != current_program() { return "Stale" }
    let candidate = read_property(review(), pointer)
    if read_property(candidate, "/valid") != "true" { return "Conflict" }
    let targets = read_property(candidate, "/targets")
    let edits = "[{\"revise\":\"rule::double\",\"body\":" + body() + ",\"targets\":" + targets + "}]"
    ticket = request_adoption(build_change(edits))
    status()
}
