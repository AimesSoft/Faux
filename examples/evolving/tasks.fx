module batches : sim
use std.tasks.*
use std.program.*

var total: i32 = 0
var update: i64 = 0

fn weight(n: i32) -> i32 { n }
fn add(n: i32) -> i32 { total += weight(n); total }
fn value() -> i32 { total }

fn start_batch() -> Child { start_child("batches::submit", "[]") }
fn submit() -> Child { start_child("batches::add", "[3]") }
fn launch(entry: Text, arguments: Text) -> Child { start_child(entry, arguments) }
fn result(id: i64) -> ChildResult { poll_child(id) }
fn cancel(id: i64) -> bool { cancel_child(id) }
fn forget(id: i64) -> bool { forget_child(id) }

// 只关心累计值。任务仍跟随父项，调用方不必保存每次提交的编号。
fn submit_untracked_result() -> bool {
    match submit() {
        Child.Ok(id) => forget_child(id),
        Child.Error(_) => false
    }
}

fn revise() -> Child {
    let submitted = start_batch()
    let change = patch_integer("policy::new_weight", "batches::weight", "$entry", "add", 4)
    update = request_adoption(change)
    submitted
}
fn status() -> Text { read_property(adoption_result(update), "/status") }

// 每段单独提交。取消后保留已经记入的 1，恢复时才使用保存的参数。
fn paused(n: i32) -> i32 {
    var held = n
    add(1)
    yield
    held += 2
    yield
    add(held)
}
fn relay(n: i32) -> i32 { paused(n) + 10 }
fn submit_slow() -> Child { start_child("batches::relay", "[3]") }
