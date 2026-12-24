module kernel : sim
use std.game.*
use bench.*
fn mix(value:i32) -> i32 { (value * 17 + 3) % 1009 }
fn pair(value:i32) -> i32 { mix(mix(value)) }
system tick in update {
    var state = seed()
    for index in 0..256 { state = pair(state) }
    finish(state)
}
