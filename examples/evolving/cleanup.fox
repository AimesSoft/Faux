module sampling : sim
use std.io.*
use std.tasks.*
use std.program.*

var released: i32 = 0
var ticket: i64 = 0

fn cost() -> i32 { 1 }
fn spent() -> i32 { released }
fn pending() -> [i64] { pending_io() }
fn close(id: i64) {
    cancel_io(id)
    released += cost()
}

task sample() {
    let op = match unix_millis() {
        Submission.Ok(id) => id,
        Submission.Error(_) => 0
    }
    if op > 0 {
        if on_cancel("sampling::close", "[" + format(op) + "]") {
            yield
        }
        close(op)
    }
}

fn launch() -> Child { start_child("sampling::sample", "[]") }
fn stop(id: i64) -> bool { cancel_child(id) }
fn result(id: i64) -> ChildResult { poll_child(id) }
fn revise() -> Child {
    let child = launch()
    let change = patch_integer("policy::extra", "sampling::cost", "$entry", "add", 4)
    ticket = request_adoption(change)
    child
}
fn status() -> Text { read_property(adoption_result(ticket), "/status") }
