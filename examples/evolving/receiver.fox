// 宿主只登记 receive，长期保留的是配置数据。每条新消息显式重建一次闭包。
module receiver : sim
use std.program.*

struct Calibration { offset:i32 }
var calibration:Calibration = default
var ticket:i64 = 0

fn configure(offset:i32) { calibration.offset = offset }

fn rebuild(c:Calibration) -> escaping fn(i32) -> i32 {
    fn(input:i32) { input + c.offset }
}

fn amplified(c:Calibration) -> escaping fn(i32) -> i32 {
    fn(input:i32) { input * 2 + c.offset }
}

fn receive(input:i32) -> i32 {
    let apply = rebuild(calibration)
    apply(input)
}

fn update() {
    let body = read_property(inspect_definition("receiver::amplified"), "/editableBody")
    ticket = request_adoption(revise_definition("receiver::rebuild", body))
}

fn status() -> Text { read_property(adoption_result(ticket), "/status") }
