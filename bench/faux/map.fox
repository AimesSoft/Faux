module kernel : sim
use std.game.*
use bench.*
struct StoreState { blank:Map<i32,i32> }
var store: StoreState = default
system tick in update {
    var entries = store.blank.clone()
    let start_value = seed()
    for index in 0..128 { entries[index * 37 + 1000] = index + start_value }
    var total = 0
    for index in 0..512 { total += entries[(index * 13 % 128) * 37 + 1000] }
    finish(total)
}
