module kernel : sim
use std.game.*
use bench.*
system tick in update {
    var state = seed()
    var amount:fix = 0.0
    for index in 0..512 {
        state = (state * 17 + 3) % 1009
        amount += fix(state) * 0.25
    }
    finish(i32(amount) + state)
}
