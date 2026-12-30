module kernel : sim
use std.game.*
use bench.*
fn hot(value:i32) -> i32 { (value * 17 + 3) % 1009 }
system tick in update {
    var state = seed()
    for index in 0..512 { state = hot(state) }
    finish(state)
}
