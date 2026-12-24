module bench : sim
use std.game.*
phase update
struct OutState { turn:i32, total:i32, partial:i32, pending:bool }
var out: OutState = default
fn seed() -> i32 { out.turn % 17 + 1 }
fn finish(value:i32) {
    out.total = (out.total + value) % 1000003
    out.turn += 1
}
