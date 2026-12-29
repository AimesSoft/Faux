module controller : sim
use std.program.*

var saved: Text = ""
var ticket: i64 = 0

fn disable(n: i32) -> i32 {
    let package = inspect_definition("more::*")
    saved = read_property(package, "/moduleEdits")
    let remove = build_change("[{\"remove\":\"more\"}]")
    ticket = request_adoption(remove)
    actions.dispatch(n)
}

fn enable(n: i32) -> i32 {
    ticket = request_adoption(build_change(saved))
    actions.dispatch(n)
}

fn status() -> Text { read_property(adoption_result(ticket), "/status") }
