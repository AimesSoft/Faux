module reprice : sim
use std.program.*

private var ticket: i64 = 0
private const unit: i32 = 100
private fn draft(n: i32) -> i32 { n + 2 * unit }

fn visibility() -> Text {
    read_property(inspect_definition("quote::adjust"), "/definition/private")
}

fn update() -> i32 {
    // 移入 adjust 后，unit 按 quote 模块的定义绑定。
    let body = read_property(inspect_definition("reprice::draft"), "/editableBody")
    let change = revise_definition("quote::adjust", body)
    ticket = request_adoption(change)
    quote.total(1)
}

fn bonus() -> i32 {
    let delta = patch_integer("discount::bonus", "quote::adjust", "$entry", "add", 4)
    ticket = request_adoption(delta)
    quote.total(1)
}

fn status() -> Text { read_property(adoption_result(ticket), "/status") }

// 私有名字不在此模块可见，库仍可显式交出一个函数值。
fn indirect(n: i32) -> i32 {
    let f = quote.rule()
    f(n)
}
